import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { noteKey } from "@/hooks/useNotebook";
import { detail, json, stubNotebookServer, type Call } from "@/test/notebookServer";
import type { NoteDetail } from "@/types/generated/NoteDetail";
import { NotePane } from "../NoteEditor";

/*
 * Saving a note without losing what was typed: a save on its way when the
 * note is left, the page closing, a failed save, a conflict, a cleaned save,
 * a newer version the formatted editor cannot hold, and Delete.
 */

beforeAll(() => {
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => new DOMRect();
  Element.prototype.getClientRects = () => [] as unknown as DOMRectList;
});

const toasts = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn(), info: vi.fn() }));
vi.mock("sonner", () => ({ toast: toasts }));
vi.mock("@/lib/mermaid", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/mermaid")>()),
  renderMermaid: vi.fn(async () => "<svg></svg>"),
}));

beforeEach(() => {
  toasts.success.mockClear();
  toasts.error.mockClear();
  toasts.info.mockClear();
});

/** A note the formatted editor cannot hold (a picture from elsewhere): it opens as Markdown text. */
const LOSSY = "![x](https://example.com/a.png)";

/** A promise to answer later, by hand. */
function later<T>() {
  let resolve!: (v: T) => void;
  const promise = new Promise<T>((r) => (resolve = r));
  return { promise, resolve };
}

type Patch = (c: Call, n: number) => Response | Promise<Response>;

/** One note; PATCH answers by `patch` (default: saved, a new etag each time). */
function server(note: NoteDetail, patch?: Patch) {
  let n = 0;
  let current = note;
  const ok: Patch = (c) => {
    current = { ...current, ...(c.body as object), etag: `e${n + 1}` };
    return json(200, current);
  };
  return stubNotebookServer([
    (c: Call) => (c.method === "GET" && c.path === "/notebook/notes/n1" ? json(200, current) : undefined),
    (c: Call) => (c.method === "GET" && c.path.startsWith("/notebook/tree") ? json(200, { children: [] }) : undefined),
    (c: Call) => {
      if (c.method !== "PATCH") return undefined;
      n += 1;
      return (patch ?? ok)(c, n);
    },
    (c: Call) => (c.method === "DELETE" ? json(200, { trashed: ["n1"] }) : undefined),
  ]);
}

function renderPane() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const view = render(
    <QueryClientProvider client={client}>
      <NotePane id="n1" onOpenNote={() => {}} infoOpen={false} onToggleInfo={() => {}} />
    </QueryClientProvider>,
  );
  return { client, unmount: view.unmount };
}

const patches = (calls: Call[]) => calls.filter((c) => c.method === "PATCH");

async function typeTitle(value: string) {
  const title = (await screen.findByTestId("note-title")) as HTMLInputElement;
  fireEvent.change(title, { target: { value } });
}

describe("Notes → a newer version the formatted editor cannot hold", () => {
  it("switches to Markdown text when it arrives from elsewhere", async () => {
    server(detail({ id: "n1", title: "Plans", body: "Text" }));
    const { client } = renderPane();
    await waitFor(() => expect(document.querySelector(".ProseMirror")).not.toBeNull());
    act(() => {
      client.setQueryData(noteKey("n1"), detail({ id: "n1", title: "Plans", body: `${LOSSY}\n\n- [ ] a\n- b`, etag: "e2" }));
    });
    const text = (await screen.findByTestId("note-markdown-text")) as HTMLTextAreaElement;
    expect(text.value).toBe(`${LOSSY}\n\n- [ ] a\n- b`);
    expect(document.querySelector(".ProseMirror")).toBeNull();
  });

  it("switches to Markdown text when the newer version is taken after a conflict", async () => {
    let version = detail({ id: "n1", title: "Plans", body: "Text", etag: "e1" });
    stubNotebookServer([
      (c: Call) => (c.method === "GET" && c.path === "/notebook/notes/n1" ? json(200, version) : undefined),
      (c: Call) => {
        if (c.method !== "PATCH") return undefined;
        version = detail({ id: "n1", title: "Plans", body: LOSSY, etag: "e2" });
        return json(409, { error: { code: "NOTEBOOK_CONFLICT", message: "changed", detail: "rev9" } });
      },
    ]);
    renderPane();
    await typeTitle("My plans");
    await screen.findByTestId("note-conflict", {}, { timeout: 3000 });
    fireEvent.click(screen.getByTestId("note-conflict-reload"));
    expect(((await screen.findByTestId("note-markdown-text")) as HTMLTextAreaElement).value).toBe(LOSSY);
  });
});

describe("Notes → a save on its way", () => {
  it("is followed by a save of what was typed meanwhile, also when the note is left", async () => {
    const first = later<Response>();
    const calls = server(detail({ id: "n1", title: "Plans", body: LOSSY }), (c, n) =>
      n === 1 ? first.promise : json(200, detail({ id: "n1", title: String((c.body as { title?: string }).title), body: LOSSY, etag: "e3" })),
    );
    const { unmount } = renderPane();
    await typeTitle("Plans A");
    await waitFor(() => expect(patches(calls)).toHaveLength(1), { timeout: 3000 });
    await typeTitle("Plans AB");
    unmount();
    first.resolve(json(200, detail({ id: "n1", title: "Plans A", body: LOSSY, etag: "e2" })));
    await waitFor(() => expect(patches(calls)).toHaveLength(2));
    expect(patches(calls)[1].body).toEqual({ title: "Plans AB" });
    expect(patches(calls)[1].headers["if-match"]).toBe('"e2"');
  });
});

describe("Notes → the page closing", () => {
  it("saves at once on pagehide, sent to outlive the page", async () => {
    const calls = server(detail({ id: "n1", title: "Plans", body: LOSSY }));
    renderPane();
    await typeTitle("Plans now");
    act(() => {
      window.dispatchEvent(new Event("pagehide"));
    });
    await waitFor(() => expect(patches(calls)).toHaveLength(1), { timeout: 300 });
    expect(patches(calls)[0].keepalive).toBe(true);
  });

  it("asks before closing when the unsaved text is too big to send as the page goes", async () => {
    server(detail({ id: "n1", title: "Plans", body: LOSSY }));
    renderPane();
    const text = await screen.findByTestId("note-markdown-text");
    const small = new Event("beforeunload", { cancelable: true });
    fireEvent.change(text, { target: { value: `${LOSSY} more` } });
    window.dispatchEvent(small);
    expect(small.defaultPrevented).toBe(false);
    fireEvent.change(text, { target: { value: `${LOSSY}\n\n${"x".repeat(70 * 1024)}` } });
    const big = new Event("beforeunload", { cancelable: true });
    window.dispatchEvent(big);
    expect(big.defaultPrevented).toBe(true);
  });
});

describe("Notes → a failed save", () => {
  it("is tried again when the device is back online", async () => {
    const calls = server(detail({ id: "n1", title: "Plans", body: LOSSY }), (c, n) => {
      if (n === 1) throw new TypeError("Failed to fetch");
      return json(200, detail({ id: "n1", title: "Plans again", body: LOSSY, etag: "e2" }));
    });
    renderPane();
    await typeTitle("Plans again");
    await waitFor(() => expect(screen.getByTestId("note-status").textContent).toMatch(/could not save/i), { timeout: 3000 });
    expect(toasts.error).toHaveBeenCalledTimes(1);
    act(() => {
      window.dispatchEvent(new Event("online"));
    });
    await waitFor(() => expect(patches(calls)).toHaveLength(2), { timeout: 500 });
    await waitFor(() => expect(screen.getByTestId("note-status").textContent).toMatch(/^saved$/i));
  });

  it("is tried again after a moment when the server is busy", async () => {
    const calls = server(detail({ id: "n1", title: "Plans", body: LOSSY }), (c, n) =>
      n === 1 ? json(503, { error: { code: "UNAVAILABLE", message: "busy" } }) : json(200, detail({ id: "n1", title: "Plans later", body: LOSSY, etag: "e2" })),
    );
    renderPane();
    await typeTitle("Plans later");
    await waitFor(() => expect(patches(calls)).toHaveLength(1), { timeout: 3000 });
    await waitFor(() => expect(patches(calls)).toHaveLength(2), { timeout: 4000 });
    expect(patches(calls)[1].body).toEqual({ title: "Plans later" });
  }, 10000);
});

describe("Notes → typing after a conflict was found", () => {
  function conflicting() {
    let version = detail({ id: "n1", title: "Plans", body: LOSSY, etag: "e1" });
    return stubNotebookServer([
      (c: Call) => (c.method === "GET" && c.path === "/notebook/notes/n1" ? json(200, version) : undefined),
      (c: Call) => {
        if (c.method !== "PATCH") return undefined;
        version = detail({ id: "n1", title: "Elsewhere", body: "Newer", etag: "e2" });
        return json(409, { error: { code: "NOTEBOOK_CONFLICT", message: "changed", detail: "rev9" } });
      },
    ]);
  }

  it("is kept as a revision before the newer version is shown", async () => {
    const calls = conflicting();
    renderPane();
    await typeTitle("My plans");
    await screen.findByTestId("note-conflict", {}, { timeout: 3000 });
    fireEvent.change(screen.getByTestId("note-markdown-text"), { target: { value: `${LOSSY}\n\nTyped after` } });
    fireEvent.click(screen.getByTestId("note-conflict-reload"));
    await waitFor(() => expect(screen.queryByTestId("note-conflict")).toBeNull());
    expect(patches(calls)).toHaveLength(2);
    expect(patches(calls)[1].body).toEqual({ title: "My plans", body: `${LOSSY}\n\nTyped after` });
    expect(patches(calls)[1].headers["if-match"]).toBe('"e1"');
  });

  it("is kept as a revision when the note is left", async () => {
    const calls = conflicting();
    const { unmount } = renderPane();
    await typeTitle("My plans");
    await screen.findByTestId("note-conflict", {}, { timeout: 3000 });
    await typeTitle("My plans, more");
    unmount();
    await waitFor(() => expect(patches(calls)).toHaveLength(2));
    expect(patches(calls)[1].body).toMatchObject({ title: "My plans, more" });
  });
});

describe("Notes → a cleaned save", () => {
  it("keeps what was typed while it was on its way", async () => {
    const first = later<Response>();
    const calls = server(detail({ id: "n1", title: "Plans", body: LOSSY }), (c, n) =>
      n === 1 ? first.promise : json(200, detail({ id: "n1", title: "Plans", body: String((c.body as { body?: string }).body), etag: "e3" })),
    );
    renderPane();
    const text = await screen.findByTestId("note-markdown-text");
    fireEvent.change(text, { target: { value: `${LOSSY} <b>one</b>` } });
    await waitFor(() => expect(patches(calls)).toHaveLength(1), { timeout: 3000 });
    fireEvent.change(text, { target: { value: `${LOSSY} <b>one</b> and two` } });
    await act(async () => {
      first.resolve(json(200, detail({ id: "n1", title: "Plans", body: `${LOSSY} &lt;b&gt;one`, etag: "e2", sanitized: true })));
    });
    await waitFor(() => expect(toasts.info).toHaveBeenCalled());
    expect((screen.getByTestId("note-markdown-text") as HTMLTextAreaElement).value).toBe(`${LOSSY} <b>one</b> and two`);
    await waitFor(() => expect(patches(calls)).toHaveLength(2), { timeout: 3000 });
    expect(patches(calls)[1].body).toEqual({ body: `${LOSSY} <b>one</b> and two` });
  });
});

describe("Notes → Delete", () => {
  it("saves the last change before the note goes to the trash", async () => {
    const first = later<Response>();
    const calls = server(detail({ id: "n1", title: "Plans", body: LOSSY }), () => first.promise);
    renderPane();
    await typeTitle("Last words");
    fireEvent.pointerDown(screen.getByTestId("note-more"), { button: 0, ctrlKey: false });
    fireEvent.click(await screen.findByTestId("note-delete"));
    await waitFor(() => expect(patches(calls)).toHaveLength(1));
    expect(calls.some((c) => c.method === "DELETE")).toBe(false);
    first.resolve(json(200, detail({ id: "n1", title: "Last words", body: LOSSY, etag: "e2" })));
    await waitFor(() => expect(calls.some((c) => c.method === "DELETE")).toBe(true));
    const order = calls.map((c) => c.method).filter((m) => m === "PATCH" || m === "DELETE");
    expect(order).toEqual(["PATCH", "DELETE"]);
  });
});

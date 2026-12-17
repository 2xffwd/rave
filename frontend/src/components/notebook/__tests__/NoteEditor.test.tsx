import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeAll, describe, expect, it, vi } from "vitest";
import { detail, json, stubNotebookServer, type Call } from "@/test/notebookServer";
import { NotePane } from "../NoteEditor";

// jsdom has no layout; ProseMirror asks for rects when scrolling the cursor into view.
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

/** The server: the note as first read, a 409 on the first save, a newer version after it. */
function conflictServer() {
  let version = detail({ id: "n1", title: "Plans", body: "First line", etag: "e1" });
  const newer = detail({ id: "n1", title: "Plans (edited elsewhere)", body: "Changed on another device", etag: "e2" });
  const calls = stubNotebookServer([
    (c: Call) => (c.method === "GET" && c.path === "/notebook/notes/n1" ? json(200, version) : undefined),
    (c: Call) => {
      if (c.method !== "PATCH" || c.path !== "/notebook/notes/n1") return undefined;
      version = newer;
      return json(409, { error: { code: "NOTEBOOK_CONFLICT", message: "changed", detail: "rev9" } });
    },
    (c: Call) => (c.method === "POST" && c.path === "/notebook/notes" ? json(200, detail({ id: "n2", title: String((c.body as { title: string }).title) })) : undefined),
  ]);
  return calls;
}

function renderPane() {
  const onOpenNote = vi.fn();
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <NotePane id="n1" onOpenNote={onOpenNote} infoOpen={false} onToggleInfo={() => {}} />
    </QueryClientProvider>,
  );
  return onOpenNote;
}

async function typeTitleAndHitConflict(calls: Call[]) {
  const title = (await screen.findByTestId("note-title")) as HTMLInputElement;
  expect(title.value).toBe("Plans");
  fireEvent.change(title, { target: { value: "My plans" } });
  await screen.findByTestId("note-conflict", {}, { timeout: 3000 });
  const patch = calls.find((c) => c.method === "PATCH");
  expect(patch?.headers["if-match"]).toBe('"e1"');
  expect(patch?.body).toEqual({ title: "My plans" });
}

describe("Notes → editing a note changed elsewhere", () => {
  it("saves with the etag, shows the conflict on 409 and loads the newer version", async () => {
    const calls = conflictServer();
    renderPane();
    await typeTitleAndHitConflict(calls);
    expect(screen.getByRole("alert").textContent).toMatch(/changed somewhere else/i);
    // No more saves while the conflict is shown.
    const patches = calls.filter((c) => c.method === "PATCH").length;
    fireEvent.click(screen.getByTestId("note-conflict-reload"));
    await waitFor(() => expect(screen.queryByTestId("note-conflict")).toBeNull());
    expect((screen.getByTestId("note-title") as HTMLInputElement).value).toBe("Plans (edited elsewhere)");
    await waitFor(() => expect(screen.getByTestId("note-editor").textContent).toContain("Changed on another device"));
    expect(calls.filter((c) => c.method === "PATCH").length).toBe(patches);
  });

  it("keeps the typed text as a new note beside it", async () => {
    const calls = conflictServer();
    const onOpenNote = renderPane();
    await typeTitleAndHitConflict(calls);
    fireEvent.click(screen.getByTestId("note-conflict-copy"));
    await waitFor(() => expect(onOpenNote).toHaveBeenCalledWith("n2"));
    const create = calls.find((c) => c.method === "POST" && c.path === "/notebook/notes");
    expect(create?.body).toMatchObject({ title: "My plans (copy)", body: "First line", kind: "text" });
    await waitFor(() => expect(screen.queryByTestId("note-conflict")).toBeNull());
  });
});

/** A server with one note; records the calls. */
function oneNote(p: Partial<Parameters<typeof detail>[0]>) {
  const note = detail({ id: "n1", title: "Plans", ...p });
  return stubNotebookServer([
    (c: Call) => (c.method === "GET" && c.path === "/notebook/notes/n1" ? json(200, note) : undefined),
    (c: Call) => (c.method === "GET" && c.path.startsWith("/notebook/tree") ? json(200, { children: [] }) : undefined),
    (c: Call) => (c.method === "PATCH" ? json(200, { ...note, ...(c.body as object), etag: "e2" }) : undefined),
    (c: Call) => (c.method === "DELETE" ? json(200, { trashed: ["n1"] }) : undefined),
    (c: Call) => (c.method === "POST" && c.path.endsWith("/restore") ? json(200, note) : undefined),
  ]);
}

describe("Notes → a note opens ready to edit", () => {
  it("opens in the formatted editor, coloured text and tables too, and never saves on opening", async () => {
    const calls = oneNote({ body: 'Some <span style="color:#e03131">red</span> text\n\n| a | b |\n| --- | --- |\n| 1 | 2 |' });
    renderPane();
    await waitFor(() => expect(document.querySelector(".ProseMirror")).not.toBeNull());
    expect(screen.queryByTestId("note-markdown-text")).toBeNull();
    expect(document.querySelector(".ProseMirror table")).not.toBeNull();
    expect(screen.getByTestId("note-title-block")).toBeTruthy();
    expect(screen.getByTestId("note-path-bar")).toBeTruthy();
    await new Promise((r) => setTimeout(r, 1500));
    expect(calls.filter((c) => c.method === "PATCH")).toHaveLength(0);
    expect(screen.getByTestId("note-status").textContent).toMatch(/saved/i);
  });

  it("opens what the editor cannot hold as Markdown text", async () => {
    oneNote({ body: "![x](https://example.com/a.png)" });
    renderPane();
    expect(((await screen.findByTestId("note-markdown-text")) as HTMLTextAreaElement).value).toBe("![x](https://example.com/a.png)");
  });

  it("shows a type Rave cannot edit read-only", async () => {
    oneNote({ body: "A canvas", source_type: "canvas" });
    renderPane();
    await screen.findByTestId("note-unrendered");
    expect(screen.getByTestId("note-body").textContent).toContain("A canvas");
    expect(document.querySelector(".ProseMirror")).toBeNull();
  });

  it("deletes from the ⋯ menu with Undo, which restores it", async () => {
    const calls = oneNote({ body: "Text" });
    toasts.success.mockClear();
    renderPane();
    await screen.findByTestId("note-title");
    const more = screen.getByTestId("note-more");
    fireEvent.pointerDown(more, { button: 0, ctrlKey: false });
    fireEvent.click(await screen.findByTestId("note-delete"));
    await waitFor(() => expect(calls.some((c) => c.method === "DELETE")).toBe(true));
    await waitFor(() => expect(toasts.success).toHaveBeenCalled());
    const opts = toasts.success.mock.calls[0][1] as { action: { onClick: () => void } };
    opts.action.onClick();
    await waitFor(() => expect(calls.some((c) => c.method === "POST" && c.path.endsWith("/restore"))).toBe(true));
  });

  it("finds in the note with Ctrl+F", async () => {
    oneNote({ body: "alpha beta alpha" });
    renderPane();
    await waitFor(() => expect(document.querySelector(".ProseMirror")).not.toBeNull());
    fireEvent.keyDown(screen.getByTestId("note-editor"), { key: "f", ctrlKey: true });
    const input = await screen.findByTestId("note-find-input");
    fireEvent.change(input, { target: { value: "alpha" } });
    await waitFor(() => expect(screen.getByTestId("note-find-count").textContent).toMatch(/1.*2/));
    expect(document.querySelectorAll(".note-find-hit")).toHaveLength(2);
  });
});

describe("Notes → a code block's language", () => {
  it("is picked from a dropdown, which changes the block once and saves the fence", async () => {
    const calls = oneNote({ body: "```js\nlet x = 1;\n```" });
    renderPane();
    await waitFor(() => expect(document.querySelector(".ProseMirror pre")).not.toBeNull());
    const editor = (document.querySelector(".ProseMirror") as unknown as { editor: import("@tiptap/react").Editor }).editor;
    editor.commands.setTextSelection(2);
    const trigger = await screen.findByTestId("note-code-language");
    expect(trigger.textContent).toBe("JavaScript");
    fireEvent.pointerDown(trigger, { button: 0, ctrlKey: false, pointerType: "mouse" });
    fireEvent.click(await screen.findByTestId("note-code-language-python"));
    await waitFor(() => expect(calls.some((c) => c.method === "PATCH")).toBe(true), { timeout: 3000 });
    const patch = calls.find((c) => c.method === "PATCH");
    expect(String((patch?.body as { body?: string }).body)).toContain("```python");
  });
});

describe("Notes → text above a diagram, code block or table at the top", () => {
  async function editorWith(body: string) {
    oneNote({ body });
    renderPane();
    await waitFor(() => expect(document.querySelector(".ProseMirror")).not.toBeNull());
    return (document.querySelector(".ProseMirror") as unknown as { editor: import("@tiptap/react").Editor }).editor;
  }

  it("↑ from the text below a Mermaid diagram at the top adds a paragraph above it", async () => {
    const editor = await editorWith("```mermaid\ngraph TD; A-->B\n```\n\nBelow");
    const below = editor.state.doc.firstChild!.nodeSize + 1;
    editor.commands.setTextSelection(below);
    fireEvent.keyDown(editor.view.dom, { key: "ArrowUp" });
    expect(editor.state.doc.firstChild?.type.name).toBe("paragraph");
    expect(editor.state.doc.firstChild?.textContent).toBe("");
    expect(editor.state.selection.from).toBe(1);
    expect(editor.state.doc.child(1).attrs.language).toBe("mermaid");
  });

  it("↑ at the start of a code block at the top adds a paragraph above it, and nowhere else", async () => {
    const editor = await editorWith("```js\nlet x = 1;\n```\n\nBelow");
    editor.commands.setTextSelection(3);
    fireEvent.keyDown(editor.view.dom, { key: "ArrowUp" });
    expect(editor.state.doc.firstChild?.type.name).toBe("codeBlock");
    editor.commands.setTextSelection(1);
    fireEvent.keyDown(editor.view.dom, { key: "ArrowUp" });
    expect(editor.state.doc.firstChild?.type.name).toBe("paragraph");
    expect(editor.state.doc.child(1).type.name).toBe("codeBlock");
  });
});

describe("Notes → the title and the path bar", () => {
  it("shows the title alone at the top and the dates in the path bar, the full date as a tooltip", async () => {
    const created = Date.UTC(2025, 2, 4, 9, 30) / 1000;
    const modified = Date.UTC(2026, 11, 16, 14, 5) / 1000;
    oneNote({ body: "Text", created_at: created, modified_at: modified });
    renderPane();
    await screen.findByTestId("note-title");
    const block = screen.getByTestId("note-title-block");
    // No icon beside the title, and no dates under it.
    expect(block.querySelector("svg")).toBeNull();
    expect(block.textContent).toBe("");
    const bar = screen.getByTestId("note-path-bar");
    const dates = screen.getByTestId("note-dates");
    expect(bar.contains(dates)).toBe(true);
    // In the bar, to the left of the tag count.
    expect(dates.compareDocumentPosition(screen.getByTestId("note-tag-count")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    const createdEl = screen.getByTestId("note-created");
    const modifiedEl = screen.getByTestId("note-modified");
    expect(createdEl.textContent).toMatch(/^Created /);
    expect(createdEl.textContent).toContain("2025");
    expect(modifiedEl.textContent).toMatch(/^Modified /);
    expect(createdEl.getAttribute("title")).toMatch(/2025/);
    expect(modifiedEl.getAttribute("title")).toMatch(/2026/);
    // Hidden where the note is narrow (a phone, or beside the side panel), the created date until it is wide.
    expect(dates.className).toContain("hidden");
    expect(dates.className).toContain("@lg/note:flex");
    expect(createdEl.className).toContain("@3xl/note:inline");
  });
});

describe("shortDate", () => {
  it("leaves out this year", async () => {
    const { shortDate } = await import("../NoteEditor");
    const now = new Date(2026, 11, 16);
    expect(shortDate(new Date(2026, 4, 2).getTime() / 1000, now)).not.toContain("2026");
    expect(shortDate(new Date(2025, 4, 2).getTime() / 1000, now)).toContain("2025");
  });
});

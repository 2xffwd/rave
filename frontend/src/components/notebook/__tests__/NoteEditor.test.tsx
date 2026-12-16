import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";
import { detail, json, stubNotebookServer, type Call } from "@/test/notebookServer";
import { NotePane } from "../NoteEditor";

const toasts = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn(), info: vi.fn() }));
vi.mock("sonner", () => ({ toast: toasts }));
vi.mock("@/lib/mermaid", () => ({ renderMermaid: vi.fn(async () => "<svg></svg>") }));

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
    expect(screen.getByTestId("note-body").textContent).toContain("Changed on another device");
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

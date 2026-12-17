import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";
import { detail, json, stubNotebookServer, type Call } from "@/test/notebookServer";
import type { NoteRevisionEntry } from "@/types/generated/NoteRevisionEntry";
import { NoteInfo } from "../NoteInfo";

const toasts = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn(), info: vi.fn() }));
vi.mock("sonner", () => ({ toast: toasts }));

const rev = (p: Partial<NoteRevisionEntry> & { id: number }): NoteRevisionEntry => ({
  title: "Plans",
  format: "markdown",
  created_at: 1765000000,
  created_by: "web",
  reason: "interval",
  pinned: false,
  size: 0,
  ...p,
});

function renderInfo(revisions: NoteRevisionEntry[], bodies: Record<number, { title: string; body: string }>) {
  const note = detail({ id: "n1", title: "Plans", body: "Now" });
  stubNotebookServer([
    (c: Call) => (c.method === "GET" && c.path === "/notebook/notes/n1" ? json(200, note) : undefined),
    (c: Call) => (c.method === "GET" && c.path.endsWith("/backlinks") ? json(200, { items: [], total: 0 }) : undefined),
    (c: Call) => (c.method === "GET" && c.path.endsWith("/revisions") ? json(200, revisions) : undefined),
    (c: Call) => {
      const m = /\/revisions\/(\d+)$/.exec(c.path);
      if (c.method !== "GET" || !m) return undefined;
      const r = revisions.find((x) => x.id === Number(m[1]))!;
      return json(200, { ...r, ...bodies[r.id] });
    },
  ]);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <NoteInfo id="n1" onOpenNote={() => {}} />
    </QueryClientProvider>,
  );
}

async function open(index: number) {
  await waitFor(() => expect(screen.getAllByTestId("note-revision")).toHaveLength(3));
  fireEvent.click(screen.getAllByRole("button", { name: /show revision/i })[index]);
  return screen.findByTestId("note-revision-view");
}

describe("Notes → revisions", () => {
  const revisions = [rev({ id: 3, size: 0 }), rev({ id: 2, size: 215 }), rev({ id: 1, size: 3 })];
  const bodies = { 3: { title: "Plans", body: "" }, 2: { title: "Plans", body: "x".repeat(215) }, 1: { title: "Plans", body: "Now" } };

  it("shows each revision's size in the list, an empty one as empty", async () => {
    renderInfo(revisions, bodies);
    await waitFor(() => expect(screen.getAllByTestId("note-revision-size")).toHaveLength(3));
    const sizes = screen.getAllByTestId("note-revision-size").map((s) => s.textContent);
    expect(sizes[0]).toBe("· empty");
    expect(sizes[1]).toMatch(/215/);
  });

  it("says an empty revision was empty, with Restore as the secondary action", async () => {
    renderInfo(revisions, bodies);
    await open(0);
    await screen.findByTestId("note-revision-empty");
    const restore = screen.getByTestId("note-revision-restore");
    expect(restore.className).toContain("bg-secondary");
    expect((restore as HTMLButtonElement).disabled).toBe(false);
  });

  it("shows no empty line for a revision with text", async () => {
    renderInfo(revisions, bodies);
    await open(1);
    await waitFor(() => expect(screen.getByTestId("note-revision-view").textContent).toContain("xxxx"));
    expect(screen.queryByTestId("note-revision-empty")).toBeNull();
  });

  it("opens in the panel in place of the details, not as a dialog, and goes back", async () => {
    renderInfo(revisions, bodies);
    await open(1);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(screen.queryByTestId("note-revisions")).toBeNull();
    fireEvent.click(screen.getByTestId("note-revision-back"));
    await screen.findByTestId("note-revisions");
    expect(screen.queryByTestId("note-revision-view")).toBeNull();
  });

  it("copies the revision's Markdown with Copy all", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    renderInfo(revisions, bodies);
    await open(1);
    await waitFor(() => expect((screen.getByTestId("note-revision-copy") as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(screen.getByTestId("note-revision-copy"));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith("x".repeat(215)));
    expect(toasts.success).toHaveBeenCalled();
  });

  it("cannot restore a revision that is the note as it is now", async () => {
    renderInfo(revisions, bodies);
    await open(2);
    await waitFor(() => expect((screen.getByTestId("note-revision-restore") as HTMLButtonElement).disabled).toBe(true));
    expect(screen.getByTestId("note-revision-restore").getAttribute("title")).toMatch(/as it is now/);
  });
});

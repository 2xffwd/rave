import { createEvent, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { child, json, stubNotebookServer, type Call } from "@/test/notebookServer";
import { NoteTree } from "../NoteTree";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));
vi.mock("@/lib/mermaid", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/mermaid")>()),
  renderMermaid: vi.fn(async () => "<svg></svg>"),
}));

const TOP = [
  child({ entry_id: 1, note_id: "nA", title: "Alpha", position: 0 }),
  child({ entry_id: 2, note_id: "nB", title: "Beta", position: 1 }),
  child({ entry_id: 3, note_id: "nC", title: "Gamma", position: 2 }),
];

function renderTree() {
  const calls = stubNotebookServer([
    (c: Call) => (c.method === "GET" && c.path === "/notebook/tree?parent=root" ? json(200, { parent_id: null, children: TOP }) : undefined),
    (c: Call) => (c.method === "GET" && c.path.startsWith("/notebook/tree?parent=") ? json(200, { parent_id: null, children: [] }) : undefined),
    (c: Call) => {
      const m = c.method === "POST" && c.path.match(/^\/notebook\/entries\/(\d+)\/move$/);
      return m ? json(200, { entry: TOP.find((t) => t.entry_id === Number(m[1])) }) : undefined;
    },
    (c: Call) => (c.method === "PATCH" && c.path.startsWith("/notebook/entries/") ? json(200, {}) : undefined),
  ]);
  const onOpen = vi.fn();
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <NoteTree selectedId={null} onOpen={onOpen} onNewNote={() => {}} />
    </QueryClientProvider>,
  );
  return { calls, onOpen };
}

function dataTransfer() {
  const data = new Map<string, string>();
  const dt = {
    types: [] as string[],
    dropEffect: "none",
    effectAllowed: "all",
    setData: (k: string, v: string) => (data.set(k, v), dt.types.push(k)),
    getData: (k: string) => data.get(k) ?? "",
    setDragImage: vi.fn(),
  };
  return dt;
}

const row = (title: string) => screen.getByText(title).closest("[data-testid=note-tree-row]") as HTMLElement;
/** A drag event at a height on the row (jsdom has no DragEvent to carry clientY). */
function dragAt(kind: "dragOver" | "drop", el: HTMLElement, dt: unknown, clientY: number) {
  const ev = createEvent[kind](el, { dataTransfer: dt });
  Object.defineProperty(ev, "clientY", { value: clientY });
  return fireEvent(el, ev);
}

const moves = (calls: Call[]) => calls.filter((c) => c.method === "POST" && c.path.endsWith("/move"));

/** Rows 40 px high: the top and bottom 10 px drop beside a row, the middle into it. */
function rowsOf40px() {
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(
    () => ({ top: 0, left: 0, bottom: 40, right: 200, width: 200, height: 40, x: 0, y: 0, toJSON: () => ({}) }) as DOMRect,
  );
}

describe("Notes → the tree", () => {
  afterEach(() => vi.restoreAllMocks());

  it("moves a note into another by dropping it on the row", async () => {
    rowsOf40px();
    const { calls } = renderTree();
    await screen.findByText("Gamma");
    const dt = dataTransfer();
    fireEvent.dragStart(row("Gamma"), { dataTransfer: dt });
    expect(dragAt("dragOver", row("Beta"), dt, 20)).toBe(false);
    dragAt("drop", row("Beta"), dt, 20);
    await waitFor(() => expect(moves(calls)).toHaveLength(1));
    expect(moves(calls)[0]).toMatchObject({ path: "/notebook/entries/3/move", body: { parent_id: "nB" } });
  });

  it("moves a note between others, counting its place among the other notes", async () => {
    rowsOf40px();
    const { calls } = renderTree();
    await screen.findByText("Gamma");
    const dt = dataTransfer();
    // Alpha after Gamma: among Beta and Gamma, the third place (index 2).
    fireEvent.dragStart(row("Alpha"), { dataTransfer: dt });
    dragAt("dragOver", row("Gamma"), dt, 38);
    dragAt("drop", row("Gamma"), dt, 38);
    await waitFor(() => expect(moves(calls)).toHaveLength(1));
    expect(moves(calls)[0]).toMatchObject({ path: "/notebook/entries/1/move", body: { parent_id: null, position: 2 } });

    // Gamma before Alpha: the first place.
    const dt2 = dataTransfer();
    fireEvent.dragStart(row("Gamma"), { dataTransfer: dt2 });
    dragAt("drop", row("Alpha"), dt2, 2);
    await waitFor(() => expect(moves(calls)).toHaveLength(2));
    expect(moves(calls)[1]).toMatchObject({ path: "/notebook/entries/3/move", body: { parent_id: null, position: 0 } });
  });

  it("does nothing when a note is dropped on itself or something else is dropped", async () => {
    rowsOf40px();
    const { calls } = renderTree();
    await screen.findByText("Gamma");
    const dt = dataTransfer();
    fireEvent.dragStart(row("Beta"), { dataTransfer: dt });
    dragAt("drop", row("Beta"), dt, 20);
    const other = dataTransfer();
    other.setData("text/plain", "hello");
    expect(dragAt("dragOver", row("Alpha"), other, 20)).toBe(true);
    dragAt("drop", row("Alpha"), other, 20);
    await new Promise((r) => setTimeout(r, 20));
    expect(moves(calls)).toHaveLength(0);
  });

  it("opens a note from its row", async () => {
    const { onOpen } = renderTree();
    fireEvent.click(await screen.findByText("Beta"));
    expect(onOpen).toHaveBeenCalledWith("nB", "here");
  });

  it("opens a note in a new tab with Ctrl/⌘+click or a middle click (Shift: in front)", async () => {
    const { onOpen } = renderTree();
    fireEvent.click(await screen.findByText("Beta"), { ctrlKey: true });
    expect(onOpen).toHaveBeenLastCalledWith("nB", "background");
    fireEvent.click(screen.getByText("Gamma"), { metaKey: true, shiftKey: true });
    expect(onOpen).toHaveBeenLastCalledWith("nC", "tab");
    fireEvent(screen.getByText("Alpha"), new MouseEvent("auxclick", { bubbles: true, button: 1 }));
    expect(onOpen).toHaveBeenLastCalledWith("nA", "background");
  });
});

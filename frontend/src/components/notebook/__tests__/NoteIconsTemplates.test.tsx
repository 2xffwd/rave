import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { child, detail, json, stubNotebookServer, type Call } from "@/test/notebookServer";
import { EMPTY_TABS } from "@/lib/noteTabs";
import { useNoteTabsStore } from "@/stores/useNoteTabsStore";
import { useUiStore } from "@/stores/useUiStore";
import { NotePane } from "../NoteEditor";
import { NotesPanel } from "../NotesPanel";
import { NoteTree } from "../NoteTree";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));
vi.mock("@/lib/mermaid", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/mermaid")>()),
  renderMermaid: vi.fn(async () => "<svg></svg>"),
}));
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => false }));
// The real picker loads every emoji; one to pick is enough here.
vi.mock("@/components/mail/EmojiPicker", () => ({
  EmojiPicker: ({ onPick }: { onPick: (e: string) => void }) => (
    <button type="button" data-testid="emoji-pick" onClick={() => onPick("🌻")}>
      pick
    </button>
  ),
}));

const TOP = [
  child({ entry_id: 1, note_id: "nA", title: "Alpha", icon: "🌱" }),
  child({ entry_id: 2, note_id: "nB", title: "Beta", template: true }),
];
const TEMPLATES = [{ id: "nB", title: "Beta", icon: "📋", day: false, children: 2 }];

function server(templates = TEMPLATES) {
  return stubNotebookServer([
    (c: Call) => (c.method === "GET" && c.path === "/notebook/tree?parent=root" ? json(200, { parent_id: null, children: TOP }) : undefined),
    (c: Call) => (c.method === "GET" && c.path.startsWith("/notebook/tree") ? json(200, { parent_id: null, children: [] }) : undefined),
    (c: Call) => (c.method === "GET" && c.path === "/notebook/templates" ? json(200, templates) : undefined),
    (c: Call) => (c.method === "GET" && c.path.startsWith("/notebook/trash") ? json(200, []) : undefined),
    (c: Call) => (c.method === "GET" && c.path.startsWith("/notebook/days") ? json(200, []) : undefined),
    (c: Call) => (c.method === "PATCH" ? json(200, detail({ id: "nA", title: "Alpha" })) : undefined),
    (c: Call) => (c.method === "POST" && c.path === "/notebook/notes" ? json(201, detail({ id: "nNew", title: "Beta" })) : undefined),
    (c: Call) => (c.method === "GET" && c.path === "/notebook/notes/nNew" ? json(200, detail({ id: "nNew", title: "Beta" })) : undefined),
  ]);
}

function wrap(ui: React.ReactNode) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(<QueryClientProvider client={client}>{ui}</QueryClientProvider>);
}

const row = (title: string) => screen.getByText(title).closest("[data-testid=note-tree-row]") as HTMLElement;
const patches = (calls: Call[]) => calls.filter((c) => c.method === "PATCH").map((c) => ({ path: c.path, body: c.body }));

beforeEach(() => {
  localStorage.clear();
  useNoteTabsStore.setState({ ...EMPTY_TABS });
  useUiStore.getState().setNotesPlace(null);
});

describe("Notes → icons", () => {
  it("shows a note's emoji in the tree instead of the default icon, and marks templates", async () => {
    server();
    wrap(<NoteTree selectedId={null} onOpen={() => {}} onNewNote={() => {}} />);
    await screen.findByText("Alpha");
    expect(within(row("Alpha")).getByTestId("note-icon").textContent).toBe("🌱");
    expect(within(row("Beta")).queryByTestId("note-icon")).toBeNull();
    expect(row("Beta").querySelector("svg")).not.toBeNull();
    expect(within(row("Beta")).getByTestId("note-tree-template-mark")).toBeTruthy();
    expect(within(row("Alpha")).queryByTestId("note-tree-template-mark")).toBeNull();
  });

  it("sets and removes an icon from the tree's right-click menu", async () => {
    const calls = server();
    wrap(<NoteTree selectedId={null} onOpen={() => {}} onNewNote={() => {}} />);
    await screen.findByText("Alpha");
    fireEvent.contextMenu(row("Beta"));
    expect(screen.queryByTestId("note-tree-remove-icon")).toBeNull();
    fireEvent.click(await screen.findByTestId("note-tree-set-icon"));
    fireEvent.click(await screen.findByTestId("emoji-pick"));
    await waitFor(() => expect(patches(calls)).toEqual([{ path: "/notebook/notes/nB", body: { icon: "🌻" } }]));
    expect(screen.queryByTestId("emoji-pick")).toBeNull();
    fireEvent.contextMenu(row("Alpha"));
    fireEvent.click(await screen.findByTestId("note-tree-remove-icon"));
    await waitFor(() => expect(patches(calls)[1]).toEqual({ path: "/notebook/notes/nA", body: { icon: null } }));
  });

  it("shows the icon by the title and in the path bar, and the ⋯ menu changes or removes it", async () => {
    const note = detail({
      id: "n1",
      title: "Plans",
      body: "Text",
      icon: "🗂️",
      places: [{ entry_id: 1, parent_id: "p1", prefix: null, path: [{ id: "p1", title: "Projects", icon: "📁" }] }],
    });
    const calls = stubNotebookServer([
      (c: Call) => (c.method === "GET" && c.path === "/notebook/notes/n1" ? json(200, note) : undefined),
      (c: Call) => (c.method === "GET" && c.path.startsWith("/notebook/tree") ? json(200, { children: [] }) : undefined),
      (c: Call) => (c.method === "PATCH" ? json(200, note) : undefined),
    ]);
    wrap(<NotePane id="n1" onOpenNote={() => {}} infoOpen={false} onToggleInfo={() => {}} />);
    expect((await screen.findByTestId("note-title-icon")).textContent).toBe("🗂️");
    const bar = screen.getByTestId("note-path-bar");
    expect(within(bar).getAllByTestId("note-icon").map((e) => e.textContent)).toEqual(["📁", "🗂️"]);
    // Click the icon by the title: the picker.
    fireEvent.click(screen.getByTestId("note-title-icon"));
    fireEvent.click(await screen.findByTestId("emoji-pick"));
    await waitFor(() => expect(patches(calls)).toEqual([{ path: "/notebook/notes/n1", body: { icon: "🌻" } }]));
    fireEvent.pointerDown(screen.getByTestId("note-more"), { button: 0, ctrlKey: false });
    fireEvent.click(await screen.findByTestId("note-remove-icon"));
    await waitFor(() => expect(patches(calls)[1]).toEqual({ path: "/notebook/notes/n1", body: { icon: null } }));
  });
});

describe("Notes → templates", () => {
  it("marks a note as a template from its ⋯ menu; a template can be the day notes' one", async () => {
    let note = detail({ id: "n1", title: "Weekly", body: "Text" });
    const calls = stubNotebookServer([
      (c: Call) => (c.method === "GET" && c.path === "/notebook/notes/n1" ? json(200, note) : undefined),
      (c: Call) => (c.method === "GET" && c.path.startsWith("/notebook/tree") ? json(200, { children: [] }) : undefined),
      (c: Call) => {
        if (c.method !== "PATCH") return undefined;
        note = { ...note, template: true };
        return json(200, note);
      },
    ]);
    wrap(<NotePane id="n1" onOpenNote={() => {}} infoOpen={false} onToggleInfo={() => {}} />);
    await screen.findByTestId("note-title");
    fireEvent.pointerDown(screen.getByTestId("note-more"), { button: 0, ctrlKey: false });
    expect(screen.queryByTestId("note-day-template")).toBeNull();
    fireEvent.click(await screen.findByTestId("note-template"));
    await waitFor(() => expect(patches(calls)).toEqual([{ path: "/notebook/notes/n1", body: { template: true } }]));
    await waitFor(() => expect(calls.filter((c) => c.method === "GET" && c.path === "/notebook/notes/n1").length).toBeGreaterThan(1));
    fireEvent.pointerDown(screen.getByTestId("note-more"), { button: 0, ctrlKey: false });
    fireEvent.click(await screen.findByTestId("note-day-template"));
    await waitFor(() => expect(patches(calls)[1]).toEqual({ path: "/notebook/notes/n1", body: { day_template: true } }));
  });

  it("makes a note inside another from a template in the tree's menu", async () => {
    server();
    const onNewNote = vi.fn();
    wrap(<NoteTree selectedId={null} onOpen={() => {}} onNewNote={onNewNote} />);
    await screen.findByText("Alpha");
    fireEvent.contextMenu(row("Alpha"));
    const sub = await screen.findByTestId("note-tree-from-template");
    fireEvent.keyDown(sub, { key: "ArrowRight" });
    const item = await screen.findByTestId("note-template-item");
    expect(item.textContent).toContain("📋");
    expect(item.textContent).toContain("Beta");
    fireEvent.click(item);
    expect(onNewNote).toHaveBeenCalledWith("nA", "nB");
  });

  it("New note's split button lists the templates and makes a note from one", async () => {
    const calls = server();
    wrap(<NotesPanel />);
    await screen.findByText("Alpha");
    fireEvent.pointerDown(screen.getByTestId("notes-new-template"), { button: 0, ctrlKey: false });
    fireEvent.click(await screen.findByTestId("note-template-item"));
    await waitFor(() => expect(calls.some((c) => c.method === "POST" && c.path === "/notebook/notes")).toBe(true));
    expect(calls.find((c) => c.method === "POST")?.body).toEqual({ title: "", template_id: "nB" });
    await waitFor(() => expect(useUiStore.getState().notesPlace).toBe("nNew"));
  });

  it("says how to make a template when there is none", async () => {
    server([]);
    wrap(<NotesPanel />);
    await screen.findByText("Alpha");
    fireEvent.pointerDown(screen.getByTestId("notes-new-template"), { button: 0, ctrlKey: false });
    expect((await screen.findByTestId("note-templates-none")).textContent).toMatch(/Use as template/);
  });
});

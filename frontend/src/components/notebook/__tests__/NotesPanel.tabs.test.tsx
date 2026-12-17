import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { child, detail, json, stubNotebookServer, type Call } from "@/test/notebookServer";
import { noteKey } from "@/hooks/useNotebook";
import { runShortcutHandler } from "@/lib/shortcuts/handlers";
import { EMPTY_TABS, NOTE_TABS_KEY } from "@/lib/noteTabs";
import { useNoteTabsStore } from "@/stores/useNoteTabsStore";
import { useUiStore } from "@/stores/useUiStore";
import { NotesPanel } from "../NotesPanel";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));
vi.mock("@/lib/mermaid", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/mermaid")>()),
  renderMermaid: vi.fn(async () => "<svg></svg>"),
}));
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => false }));

const NOTES = { nA: "Alpha", nB: "Beta", nC: "Gamma" } as Record<string, string>;
const TOP = Object.entries(NOTES).map(([id, title], i) => child({ entry_id: i + 1, note_id: id, title, position: i }));

function renderPanel() {
  const calls = stubNotebookServer([
    (c: Call) => (c.method === "GET" && c.path === "/notebook/tree?parent=root" ? json(200, { parent_id: null, children: TOP }) : undefined),
    (c: Call) => (c.method === "GET" && c.path.startsWith("/notebook/tree") ? json(200, { parent_id: null, children: [] }) : undefined),
    (c: Call) => {
      const m = c.method === "GET" && c.path.match(/^\/notebook\/notes\/(\w+)$/);
      if (!m) return undefined;
      return NOTES[m[1]] ? json(200, detail({ id: m[1], title: NOTES[m[1]], body: `Text of ${NOTES[m[1]]}` })) : json(404, { error: { code: "NOTEBOOK_NOT_FOUND" } });
    },
    (c: Call) => (c.method === "GET" && c.path.startsWith("/notebook/trash") ? json(200, []) : undefined),
    (c: Call) => (c.method === "GET" && c.path.startsWith("/notebook/days") ? json(200, []) : undefined),
    (c: Call) =>
      c.method === "GET" && c.path === "/notebook/titles" ? json(200, Object.entries(NOTES).map(([id, title]) => ({ id, title, parent_id: null, icon: null }))) : undefined,
  ]);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <NotesPanel />
    </QueryClientProvider>,
  );
  return { calls, client };
}

const tabTitles = () => screen.queryAllByTestId("note-tab-title").map((e) => e.textContent);
const treeTitle = async (title: string) => (await screen.findAllByTestId("note-tree-title")).find((b) => b.textContent?.includes(title))!;
const shownTitle = () => (screen.getAllByTestId("note-layer").find((l) => l.hasAttribute("data-shown"))!.querySelector("[data-testid=note-title]") as HTMLInputElement).value;
const tab = (title: string) => screen.getAllByTestId("note-tab").find((t) => t.textContent?.includes(title))!;

beforeEach(() => {
  localStorage.clear();
  useNoteTabsStore.setState({ ...EMPTY_TABS });
  useUiStore.getState().setNotesPlace(null);
});

describe("Notes → tabs", () => {
  it("shows scroll arrows only when the tabs do not fit, and the wheel scrolls the strip sideways", async () => {
    renderPanel();
    fireEvent.click(await treeTitle("Alpha"));
    await waitFor(() => expect(tabTitles()).toEqual(["Alpha"]));
    expect(screen.queryByTestId("note-tabs-right")).toBeNull();
    const list = screen.getByRole("tablist");
    Object.defineProperty(list, "clientWidth", { configurable: true, value: 200 });
    Object.defineProperty(list, "scrollWidth", { configurable: true, value: 600 });
    list.scrollBy = vi.fn();
    act(() => { list.dispatchEvent(new Event("scroll")); });
    expect(await screen.findByTestId("note-tabs-right")).toBeTruthy();
    expect(screen.queryByTestId("note-tabs-left")).toBeNull();
    fireEvent.click(screen.getByTestId("note-tabs-right"));
    expect(list.scrollBy).toHaveBeenCalledWith({ left: 150, behavior: "smooth" });
    fireEvent.wheel(list, { deltaY: 120 });
    expect(list.scrollLeft).toBe(120);
    act(() => { list.dispatchEvent(new Event("scroll")); });
    expect(await screen.findByTestId("note-tabs-left")).toBeTruthy();
  });

  it("a tree click replaces the tab; Ctrl+click and a middle click open new tabs behind it", async () => {
    renderPanel();
    fireEvent.click(await treeTitle("Alpha"));
    await waitFor(() => expect(tabTitles()).toEqual(["Alpha"]));
    fireEvent.click(await treeTitle("Beta"));
    await waitFor(() => expect(tabTitles()).toEqual(["Beta"]));
    fireEvent.click(await treeTitle("Alpha"), { ctrlKey: true });
    fireEvent(await treeTitle("Gamma"), new MouseEvent("auxclick", { bubbles: true, button: 1 }));
    await waitFor(() => expect(tabTitles()).toEqual(["Beta", "Gamma", "Alpha"]));
    // Still on Beta, and the URL's place too.
    expect(useUiStore.getState().notesPlace).toBe("nB");
    expect(tab("Beta").getAttribute("aria-selected")).toBe("true");
  });

  it("a pinned tab keeps its note: the tree opens the next one in a new tab", async () => {
    renderPanel();
    fireEvent.click(await treeTitle("Alpha"));
    await waitFor(() => expect(tabTitles()).toEqual(["Alpha"]));
    fireEvent.contextMenu(tab("Alpha"));
    fireEvent.click(await screen.findByTestId("note-tab-pin"));
    fireEvent.click(await treeTitle("Beta"));
    await waitFor(() => expect(tabTitles()).toEqual(["Alpha", "Beta"]));
    expect(tab("Alpha").hasAttribute("data-pinned")).toBe(true);
    // A pinned tab has no ×.
    expect(within(tab("Alpha")).queryByTestId("note-tab-close")).toBeNull();
  });

  it("switching tabs keeps each note open with what was typed", async () => {
    renderPanel();
    fireEvent.click(await treeTitle("Alpha"));
    fireEvent.click(await treeTitle("Beta"), { ctrlKey: true });
    await waitFor(() => expect(tabTitles()).toEqual(["Alpha", "Beta"]));
    await waitFor(() => expect(shownTitle()).toBe("Alpha"));
    fireEvent.change(screen.getAllByTestId("note-title")[0], { target: { value: "Alpha, typed" } });
    fireEvent.click(tab("Beta"));
    await waitFor(() => expect(shownTitle()).toBe("Beta"));
    expect(useUiStore.getState().notesPlace).toBe("nB");
    // Alpha is still open behind it, with the typing.
    expect(screen.getAllByTestId("note-layer")).toHaveLength(2);
    fireEvent.click(tab("Alpha"));
    await waitFor(() => expect(shownTitle()).toBe("Alpha, typed"));
  });

  it("closes from × and the menu, reopens the last closed, and the keys do the same", async () => {
    renderPanel();
    fireEvent.click(await treeTitle("Alpha"));
    fireEvent.click(await treeTitle("Beta"), { ctrlKey: true });
    fireEvent.click(await treeTitle("Gamma"), { ctrlKey: true });
    await waitFor(() => expect(tabTitles()).toEqual(["Alpha", "Gamma", "Beta"]));
    fireEvent.contextMenu(tab("Gamma"));
    fireEvent.click(await screen.findByTestId("note-tab-close-others"));
    await waitFor(() => expect(tabTitles()).toEqual(["Gamma"]));
    expect(useUiStore.getState().notesPlace).toBe("nC");
    act(() => {
      expect(runShortcutHandler("notes", "noteTabReopen")).toBe(true);
    });
    await waitFor(() => expect(tabTitles()).toEqual(["Alpha", "Gamma"]));
    expect(useUiStore.getState().notesPlace).toBe("nA");
    fireEvent.click(within(tab("Alpha")).getByTestId("note-tab-close"));
    await waitFor(() => expect(tabTitles()).toEqual(["Gamma"]));
    expect(useUiStore.getState().notesPlace).toBe("nC");
    // Alt+←/→ with one tab: nothing to do, the key keeps its usual meaning.
    expect(runShortcutHandler("notes", "noteTabNext")).toBe(false);
    act(() => {
      runShortcutHandler("notes", "noteTabClose");
    });
    await waitFor(() => expect(tabTitles()).toEqual([]));
    expect(useUiStore.getState().notesPlace).toBeNull();
    expect(screen.getByTestId("notes-home")).toBeTruthy();
  });

  it("+ opens an empty tab that the next note fills", async () => {
    renderPanel();
    fireEvent.click(await treeTitle("Alpha"));
    await waitFor(() => expect(tabTitles()).toEqual(["Alpha"]));
    fireEvent.click(screen.getByTestId("note-tab-new"));
    await waitFor(() => expect(tabTitles()).toEqual(["Alpha", "New tab"]));
    expect(screen.getByTestId("notes-home")).toBeTruthy();
    fireEvent.click(await treeTitle("Beta"));
    await waitFor(() => expect(tabTitles()).toEqual(["Alpha", "Beta"]));
  });

  it("a note deleted while open closes its tab", async () => {
    const { client } = renderPanel();
    fireEvent.click(await treeTitle("Alpha"));
    fireEvent.click(await treeTitle("Beta"), { ctrlKey: true });
    await waitFor(() => expect(tabTitles()).toEqual(["Alpha", "Beta"]));
    act(() => {
      client.setQueryData(noteKey("nB"), detail({ id: "nB", title: "Beta", trashed_at: 1765000100 }));
    });
    await waitFor(() => expect(tabTitles()).toEqual(["Alpha"]));
  });

  it("restores the tabs and the active one when Notes opens again", async () => {
    localStorage.setItem(
      NOTE_TABS_KEY,
      JSON.stringify({
        tabs: [
          { key: "k1", noteId: "nA", pinned: true },
          { key: "k2", noteId: "nB", pinned: false },
          { key: "k3", noteId: "gone1", pinned: false },
        ],
        active: "k2",
        closed: [],
      }),
    );
    vi.resetModules();
    const { useNoteTabsStore: fresh } = await import("@/stores/useNoteTabsStore");
    useNoteTabsStore.setState({ tabs: fresh.getState().tabs, active: fresh.getState().active, closed: fresh.getState().closed });
    renderPanel();
    await waitFor(() => expect(useUiStore.getState().notesPlace).toBe("nB"));
    // A note that is gone (deleted elsewhere) loses its tab.
    await waitFor(() => expect(tabTitles()).toEqual(["Alpha", "Beta"]));
    await waitFor(() => expect(shownTitle()).toBe("Beta"));
  });
});

describe("Notes → the jump box", () => {
  it("opens with Ctrl/⌘+J (again: closes) and from the sidebar's button; the note picked opens in a new tab with Ctrl+Enter", async () => {
    renderPanel();
    fireEvent.click(await treeTitle("Alpha"));
    await waitFor(() => expect(tabTitles()).toEqual(["Alpha"]));
    act(() => {
      expect(runShortcutHandler("notes", "noteJump")).toBe(true);
    });
    expect(await screen.findByTestId("note-jump")).toBeTruthy();
    act(() => {
      runShortcutHandler("notes", "noteJump");
    });
    await waitFor(() => expect(screen.queryByTestId("note-jump")).toBeNull());
    fireEvent.click(screen.getByTestId("notes-jump"));
    const input = await screen.findByTestId("note-jump-input");
    await waitFor(() => expect(screen.getAllByTestId("note-jump-item").length).toBe(3));
    fireEvent.change(input, { target: { value: "gam" } });
    fireEvent.keyDown(input, { key: "Enter", ctrlKey: true });
    await waitFor(() => expect(tabTitles()).toEqual(["Alpha", "Gamma"]));
    await waitFor(() => expect(shownTitle()).toBe("Gamma"));
  });
});

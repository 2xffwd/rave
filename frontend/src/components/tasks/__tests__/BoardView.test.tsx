import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { useUiStore } from "@/stores/useUiStore";
import type { Board, BoardCard, Task, TaskList } from "@/types/task";
import { TasksPanel } from "../TasksPanel";
import { forgetShownColumns } from "../BoardView";
import { checklist, moveLocally, notesExcerpt, spotAt } from "../boardUtils";
import { closesOnEscape, expectFocusTrapped, expectNoAxeViolations, openDialog } from "@/test/dialog";

const api = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn(), put: vi.fn(), patch: vi.fn(), del: vi.fn() }));
vi.mock("@/lib/api", () => ({ apiGet: api.get, apiPost: api.post, apiPut: api.put, apiPatch: api.patch, apiDelete: api.del }));
vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn() }) }));
const env = vi.hoisted(() => ({ mobile: false }));
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => env.mobile }));

const all = { priority: true, due_time: true, reminders: true };

function list(over: Partial<TaskList> = {}): TaskList {
  return { id: 1, name: "Project", color: "blue", kind: "local", account_id: null, account: null, can_write: true, open: 3, detached: false, features: all, view: "board", ...over };
}

function card(over: Partial<BoardCard>): BoardCard {
  return {
    id: "t",
    list_id: 1,
    uid: "u",
    title: "Task",
    notes: "",
    due: null,
    due_all_day: false,
    due_zone: null,
    priority: 0,
    completed: false,
    completed_at: null,
    parent_id: null,
    reminder_minutes: null,
    mail: null,
    created_at: null,
    updated_at: null,
    can_write: true,
    position: 0,
    assignees: [],
    assigned_to_me: false,
    column: "todo",
    order_key: "",
    archived: false,
    ...over,
  };
}

function freshBoard(over: Partial<Board> = {}): Board {
  return {
    list_id: 1,
    kind: "local",
    can_write: true,
    view: "board",
    format: 1,
    default: true,
    columns: [
      { id: "todo", name: "", role: "todo" },
      { id: "doing", name: "", role: "in_progress" },
      { id: "done", name: "", role: "done" },
    ],
    cards: [
      card({ id: "a", title: "Draft the plan", notes: "- [x] scope\n- [ ] budget" }),
      card({ id: "b", title: "Book a room", comment_count: 3, last_comment_at: "2027-01-02T10:00:00Z" }),
      card({ id: "c", title: "Ship it", column: "doing" }),
      card({ id: "d", title: "Kick-off", column: "done", completed: true }),
      card({ id: "e", title: "Old idea", archived: true }),
    ],
    ...over,
  };
}

/** The server: the board as moves leave it. */
let server: Board;
let lists: TaskList[];

function setup(b: Board = freshBoard(), l: TaskList = list()) {
  server = b;
  lists = [l];
  api.get.mockImplementation((path: string) => {
    if (path === "/tasks/lists") return Promise.resolve({ lists });
    if (path === "/tasks/lists/1/board") return Promise.resolve(server);
    if (path.startsWith("/tasks?")) return Promise.resolve({ tasks: server.cards as Task[] });
    return Promise.reject(new Error(`unexpected ${path}`));
  });
  api.put.mockImplementation((path: string, body: Record<string, unknown>) => {
    const place = /^\/tasks\/([^/]+)\/place$/.exec(path);
    if (place && typeof body.column === "string") {
      server = moveLocally(server, { id: decodeURIComponent(place[1]), column: body.column, after: (body.after as string) ?? null, before: (body.before as string) ?? null });
      return Promise.resolve(server);
    }
    if (place && typeof body.archived === "boolean") {
      server = { ...server, cards: server.cards.map((c) => (c.id === place[1] ? { ...c, archived: body.archived as boolean } : c)) };
      return Promise.resolve(server);
    }
    if (path === "/tasks/lists/1/board") {
      const cols = (body.columns as { id?: string; name: string; role?: string }[]).map((c, i) => ({ id: c.id ?? `new${i}`, name: c.name, ...(c.role ? { role: c.role } : {}) }));
      server = { ...server, default: false, columns: cols as Board["columns"] };
      return Promise.resolve(server);
    }
    if (path === "/tasks/lists/1") {
      lists = lists.map((x) => ({ ...x, ...(body as Partial<TaskList>) }));
      return Promise.resolve(lists[0]);
    }
    return Promise.reject(new Error(`unexpected PUT ${path}`));
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return renderWithIntl(
    <QueryClientProvider client={client}>
      <TasksPanel />
    </QueryClientProvider>,
  );
}

function column(name: RegExp): HTMLElement {
  return screen.getByRole("region", { name });
}

function titles(col: HTMLElement): string[] {
  return within(col)
    .queryAllByTestId("board-card")
    .map((c) => within(c).getByTestId("card-title").textContent ?? "");
}

function cardEl(title: string): HTMLElement {
  return screen.getAllByTestId("board-card").find((c) => c.textContent?.includes(title))!;
}

function lastPlace(): [string, Record<string, unknown>] {
  const calls = api.put.mock.calls.filter(([p]) => String(p).endsWith("/place"));
  return calls[calls.length - 1] as [string, Record<string, unknown>];
}

describe("board view", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    forgetShownColumns();
    env.mobile = false;
    act(() => useUiStore.setState({ taskListId: 1, taskId: null, viewMode: "tasks" }));
  });

  it("shows the columns with their cards, counts and the default names, archived cards apart", async () => {
    setup();
    await screen.findByTestId("task-board");
    expect(titles(column(/^To do, 2 cards/))).toEqual(["Draft the plan", "Book a room"]);
    expect(titles(column(/^In progress, 1 card/))).toEqual(["Ship it"]);
    expect(titles(column(/^Done, 1 card/))).toEqual(["Kick-off"]);
    expect(within(cardEl("Draft the plan")).getByTestId("card-checklist").textContent).toBe("1/2");
    // Comments are counted on the card; none, nothing shown.
    expect(within(cardEl("Book a room")).getByTestId("card-comments").textContent).toBe("3");
    expect(within(cardEl("Book a room")).getByTestId("card-comments").getAttribute("title")).toBe("3 comments");
    expect(within(cardEl("Draft the plan")).queryByTestId("card-comments")).toBeNull();
    expect(screen.queryByText("Old idea")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Archived (1)" }));
    const archived = screen.getByTestId("archived-cards");
    fireEvent.click(within(archived).getByRole("button", { name: /Restore/ }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/tasks/e/place", { archived: false }));
    expect(await screen.findByText("Old idea")).toBeTruthy();
  });

  it("on a wide screen archives a card with its own button, no Move to… menu", async () => {
    setup();
    await screen.findByTestId("task-board");
    const c = cardEl("Book a room");
    expect(within(c).queryByRole("combobox")).toBeNull();
    fireEvent.click(within(c).getByRole("button", { name: "Archive Book a room" }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith(expect.stringMatching(/\/place$/), { archived: true }));
  });

  it("drops a dragged card into another column and within one", async () => {
    setup();
    await screen.findByTestId("task-board");
    // Into In progress, below Ship it (the empty part of the column).
    fireEvent.dragStart(cardEl("Book a room"));
    fireEvent.dragOver(column(/^In progress/));
    fireEvent.drop(column(/^In progress/));
    await waitFor(() => expect(titles(column(/^In progress/))).toEqual(["Ship it", "Book a room"]));
    expect(lastPlace()).toEqual(["/tasks/b/place", { column: "doing", after: "c", before: null }]);
    expect(titles(column(/^To do/))).toEqual(["Draft the plan"]);
    // Onto the upper half of Ship it: above it.
    fireEvent.dragStart(cardEl("Book a room"));
    vi.spyOn(cardEl("Ship it"), "getBoundingClientRect").mockReturnValue({ top: 100, height: 40, bottom: 140, left: 0, right: 200, width: 200, x: 0, y: 100, toJSON: () => ({}) });
    fireEvent.dragOver(cardEl("Ship it"), { clientY: 105 });
    expect(within(column(/^In progress/)).getByTestId("drop-line")).toBeTruthy();
    fireEvent.drop(column(/^In progress/));
    await waitFor(() => expect(titles(column(/^In progress/))).toEqual(["Book a room", "Ship it"]));
    expect(lastPlace()).toEqual(["/tasks/b/place", { column: "doing", after: null, before: "c" }]);
    // Dropped where it already is: nothing sent.
    const n = api.put.mock.calls.length;
    fireEvent.dragStart(cardEl("Book a room"));
    fireEvent.dragOver(cardEl("Book a room"), { clientY: 0 });
    fireEvent.drop(column(/^In progress/));
    expect(api.put.mock.calls.length).toBe(n);
  });

  it("moves the focused card with [ and ] between columns and Alt+arrows within one", async () => {
    setup();
    await screen.findByTestId("task-board");
    const open = (title: string) => within(cardEl(title)).getAllByRole("button")[0];
    fireEvent.keyDown(open("Draft the plan"), { key: "]" });
    await waitFor(() => expect(titles(column(/^In progress/))).toEqual(["Draft the plan", "Ship it"]));
    expect(lastPlace()).toEqual(["/tasks/a/place", { column: "doing", after: null, before: "c" }]);
    await waitFor(() => expect(document.activeElement).toBe(open("Draft the plan")));
    expect(screen.getByTestId("board-announce").textContent).toBe("Draft the plan moved to In progress");
    fireEvent.keyDown(open("Draft the plan"), { key: "ArrowDown", altKey: true });
    await waitFor(() => expect(titles(column(/^In progress/))).toEqual(["Ship it", "Draft the plan"]));
    expect(lastPlace()).toEqual(["/tasks/a/place", { column: "doing", after: "c", before: null }]);
    fireEvent.keyDown(open("Draft the plan"), { key: "[" });
    await waitFor(() => expect(titles(column(/^To do/))).toEqual(["Draft the plan", "Book a room"]));
    // Nothing before the first column; the app's shortcuts get keys the board does not use.
    const calls = api.put.mock.calls.length;
    const e = new KeyboardEvent("keydown", { key: "[", bubbles: true, cancelable: true });
    open("Draft the plan").dispatchEvent(e);
    expect(api.put.mock.calls.length).toBe(calls);
  });

  it("on a phone shows one column at a time, no column heading, and moves cards from the card's menu", async () => {
    env.mobile = true;
    setup();
    await screen.findByTestId("task-board");
    expect(screen.getAllByTestId("board-column")).toHaveLength(1);
    expect(screen.getByRole("tab", { name: /To do/ }).getAttribute("aria-selected")).toBe("true");
    // The chip names the column and counts its cards: no heading repeating it, but the column keeps its name.
    expect(within(column(/^To do, 2 cards/)).queryByRole("heading")).toBeNull();
    expect(screen.queryByTestId("column-count")).toBeNull();
    // No Move to… field on the cards: their ⋯ menu.
    expect(screen.queryByRole("combobox")).toBeNull();
    const opener = screen.getByRole("button", { name: "Actions for Book a room" });
    const sheet = await openDialog(opener, "Book a room");
    expectFocusTrapped(sheet);
    await expectNoAxeViolations(sheet);
    // Its own column is not offered.
    expect(within(sheet).queryByRole("button", { name: "To do" })).toBeNull();
    await closesOnEscape(sheet, opener);
    fireEvent.click(screen.getByRole("button", { name: "Actions for Book a room" }));
    fireEvent.click(within(await screen.findByRole("dialog", { name: "Book a room" })).getByRole("button", { name: "Done" }));
    await waitFor(() => expect(lastPlace()).toEqual(["/tasks/b/place", { column: "done", after: null, before: "d" }]));
    expect(screen.queryByRole("dialog")).toBeNull();
    fireEvent.click(screen.getByRole("tab", { name: /Done/ }));
    expect(titles(column(/^Done/))).toEqual(["Book a room", "Kick-off"]);
    // Archive from the same menu, opened with a long press on the card (which does not also open it).
    vi.useFakeTimers();
    try {
      const body = within(cardEl("Kick-off")).getAllByRole("button")[0];
      fireEvent.pointerDown(body, { clientX: 10, clientY: 10 });
      act(() => vi.advanceTimersByTime(600));
      fireEvent.pointerUp(body);
      fireEvent.click(body);
    } finally {
      vi.useRealTimers();
    }
    expect(useUiStore.getState().taskId).toBeNull();
    fireEvent.click(within(await screen.findByRole("dialog", { name: "Kick-off" })).getByRole("button", { name: "Archive" }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/tasks/d/place", { archived: true }));
    await waitFor(() => expect(titles(column(/^Done/))).toEqual(["Book a room"]));
  });

  it("on a phone keeps a card's notes to one line", async () => {
    env.mobile = true;
    const b = freshBoard();
    b.cards = b.cards.map((c) => (c.id === "b" ? { ...c, notes: "First line of the notes\nand another" } : c));
    setup(b);
    await screen.findByTestId("task-board");
    expect(within(cardEl("Book a room")).getByTestId("card-notes").className).toContain("line-clamp-1");
  });

  it("on a phone puts the board's filters in a sheet beside the search, counted on its button, cleared at once", async () => {
    env.mobile = true;
    const b = freshBoard({ labels: [{ id: "l1", name: "Bug", color: "red" }] });
    b.cards = b.cards.map((c) => (c.id === "a" ? { ...c, labels: ["l1"], assigned_to_me: true } : c));
    setup(b);
    await screen.findByTestId("task-board");
    // The toolbar is gone: the search and a Filters button beside it.
    const search = screen.getByTestId("task-list-search");
    const opener = within(search).getByRole("button", { name: "Filters" });
    expect(screen.queryByRole("button", { name: "Assigned to me" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Edit columns" })).toBeNull();
    expect(screen.queryByTestId("board-filters-badge")).toBeNull();
    const sheet = await openDialog(opener, "Filters");
    expectFocusTrapped(sheet);
    await expectNoAxeViolations(sheet);
    // Only filters: the board's settings are in the header's menu.
    expect(within(sheet).queryByRole("button", { name: "Edit columns" })).toBeNull();
    expect(within(sheet).queryByRole("button", { name: "Labels & milestones" })).toBeNull();
    const clear = within(sheet).getByRole("button", { name: "Clear filters" }) as HTMLButtonElement;
    expect(clear.disabled).toBe(true);
    fireEvent.click(within(sheet).getByRole("button", { name: "Archived (1)" }));
    fireEvent.click(within(sheet).getByRole("button", { name: "Assigned to me" }));
    fireEvent.change(within(sheet).getByRole("combobox", { name: "Show cards with label" }), { target: { value: "l1" } });
    expect(screen.getByTestId("board-filters-badge").textContent).toBe("3");
    expect(screen.getByTestId("board-filters-button").getAttribute("aria-label")).toBe("Filters, 3 on");
    // The board behind the sheet is hidden from screen readers while it is open.
    const shown = () => within(screen.getByTestId("board-column")).queryAllByTestId("card-title").map((t) => t.textContent);
    expect(shown()).toEqual(["Draft the plan"]);
    // Archived cards shown (none of them match the other filters).
    expect(screen.getByText("No archived cards")).toBeTruthy();
    expect(clear.disabled).toBe(false);
    fireEvent.click(clear);
    expect(screen.queryByTestId("board-filters-badge")).toBeNull();
    expect(shown()).toEqual(["Draft the plan", "Book a room"]);
    expect(screen.queryByText("No archived cards")).toBeNull();
    // On a phone too, Edit columns is in the header's settings menu.
    fireEvent.click(within(sheet).getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByTestId("board-filters")).toBeNull());
    fireEvent.click(screen.getByRole("button", { name: "Board settings" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Edit columns" }));
    expect(await screen.findByRole("dialog", { name: /columns/i })).toBeTruthy();
  });

  it("searches the board: words, #number, label:", async () => {
    const b = freshBoard({ labels: [{ id: "l1", name: "Bug", color: "red" }] });
    b.cards = b.cards.map((c) => (c.id === "c" ? { ...c, number: 3, labels: ["l1"] } : c));
    setup(b);
    await screen.findByTestId("task-board");
    const box = screen.getByLabelText("Search this board");
    fireEvent.change(box, { target: { value: "plan" } });
    expect(titles(column(/^To do/))).toEqual(["Draft the plan"]);
    fireEvent.change(box, { target: { value: "#3" } });
    expect(titles(column(/^In progress/))).toEqual(["Ship it"]);
    fireEvent.change(box, { target: { value: "label:bug" } });
    expect(titles(column(/^In progress/))).toEqual(["Ship it"]);
    fireEvent.change(box, { target: { value: "" } });
    expect(titles(column(/^To do/))).toEqual(["Draft the plan", "Book a room"]);
  });

  it("on a phone keeps the column shown while a card is open, so going back lands on it", async () => {
    env.mobile = true;
    setup();
    await screen.findByTestId("task-board");
    fireEvent.click(screen.getByRole("tab", { name: /In progress/ }));
    expect(screen.getByRole("tab", { name: /In progress/ }).getAttribute("aria-selected")).toBe("true");
    act(() => useUiStore.setState({ taskId: "c" }));
    await waitFor(() => expect(screen.queryByTestId("task-board")).toBeNull());
    act(() => useUiStore.setState({ taskId: null }));
    await screen.findByTestId("task-board");
    expect(screen.getByRole("tab", { name: /In progress/ }).getAttribute("aria-selected")).toBe("true");
  });

  it("keeps a column's scroll position while a card is open on a phone", async () => {
    // jsdom keeps no scroll position: a plain property stands in for it.
    const original = Object.getOwnPropertyDescriptor(Element.prototype, "scrollTop");
    Object.defineProperty(Element.prototype, "scrollTop", {
      configurable: true,
      get(this: Element & { _top?: number }) {
        return this._top ?? 0;
      },
      set(this: Element & { _top?: number }, v: number) {
        this._top = v;
      },
    });
    try {
      env.mobile = true;
      setup();
      await screen.findByTestId("task-board");
      fireEvent.click(screen.getByRole("tab", { name: /In progress/ }));
      const list = () => within(screen.getByTestId("board-column")).getByRole("list");
      list().scrollTop = 240;
      fireEvent.scroll(list());
      act(() => useUiStore.setState({ taskId: "c" }));
      await waitFor(() => expect(screen.queryByTestId("task-board")).toBeNull());
      act(() => useUiStore.setState({ taskId: null }));
      await screen.findByTestId("task-board");
      await waitFor(() => expect(list().scrollTop).toBe(240));
    } finally {
      if (original) Object.defineProperty(Element.prototype, "scrollTop", original);
    }
  });

  it("on a phone lists the search's matches from every column, named, and clearing it shows the column again", async () => {
    env.mobile = true;
    const b = freshBoard();
    b.cards = [
      ...b.cards.map((c) => (c.id === "c" ? { ...c, title: "Plan the launch" } : c.id === "d" ? { ...c, title: "Plan review" } : c)),
      card({ id: "f", title: "Old plan", column: "doing", archived: true }),
    ];
    setup(b);
    await screen.findByTestId("task-board");
    fireEvent.click(screen.getByRole("tab", { name: /In progress/ }));
    const box = screen.getByLabelText("Search this board");
    fireEvent.change(box, { target: { value: "plan" } });
    const results = screen.getByTestId("board-search-results");
    expect(screen.queryByRole("tablist")).toBeNull();
    expect(screen.queryByTestId("board-column")).toBeNull();
    expect(screen.getByTestId("board-search-count").textContent).toBe("3 cards match");
    const cards = within(results).getAllByTestId("board-card");
    expect(cards.map((c) => within(c).getByTestId("card-title").textContent)).toEqual(["Draft the plan", "Plan the launch", "Plan review"]);
    expect(cards.map((c) => within(c).getByTestId("card-column").textContent)).toEqual(["To do", "In progress", "Done"]);
    // No Move to… menu here.
    expect(within(results).queryByRole("combobox")).toBeNull();
    // One match: singular.
    fireEvent.change(box, { target: { value: "launch" } });
    expect(screen.getByTestId("board-search-count").textContent).toBe("1 card matches");
    // Escape clears: the column chosen before is back.
    fireEvent.keyDown(box, { key: "Escape" });
    expect(screen.queryByTestId("board-search-results")).toBeNull();
    expect(screen.getByRole("tab", { name: /In progress/ }).getAttribute("aria-selected")).toBe("true");
    expect(titles(column(/^In progress/))).toEqual(["Plan the launch"]);
    // And the × too.
    fireEvent.change(box, { target: { value: "plan" } });
    expect(screen.getByTestId("board-search-results")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Clear search" }));
    expect(screen.getAllByTestId("board-column")).toHaveLength(1);
    expect(screen.getByRole("tab", { name: /In progress/ }).getAttribute("aria-selected")).toBe("true");
    // Tapping a result opens the card.
    fireEvent.change(box, { target: { value: "review" } });
    fireEvent.click(within(screen.getByTestId("board-search-results")).getAllByRole("button")[0]);
    expect(useUiStore.getState()).toMatchObject({ taskId: "d" });
  });

  it("on a phone says so when no card matches the search", async () => {
    env.mobile = true;
    setup();
    await screen.findByTestId("task-board");
    fireEvent.change(screen.getByLabelText("Search this board"), { target: { value: "zebra" } });
    expect(screen.getByTestId("board-search-count").textContent).toBe("No cards match");
    expect(screen.queryAllByTestId("board-card")).toHaveLength(0);
  });

  it("on a wide screen the search shows only the columns with a match, no result list", async () => {
    setup();
    await screen.findByTestId("task-board");
    const box = screen.getByLabelText("Search this board");
    fireEvent.change(box, { target: { value: "plan" } });
    expect(screen.queryByTestId("board-search-results")).toBeNull();
    expect(screen.getAllByTestId("board-column")).toHaveLength(1);
    expect(screen.queryByTestId("card-column")).toBeNull();
    expect(titles(column(/^To do/))).toEqual(["Draft the plan"]);
    fireEvent.change(box, { target: { value: "nothing like this" } });
    expect(screen.queryAllByTestId("board-column")).toHaveLength(0);
    expect(screen.getByTestId("board-search-none")).toBeTruthy();
    fireEvent.change(box, { target: { value: "" } });
    expect(screen.getAllByTestId("board-column")).toHaveLength(3);
  });

  it("adds a card with the form: a column's Add card chooses it, the card goes to its bottom; no quick-add field", async () => {
    api.post.mockImplementation((_p: string, body: { title: string }) => {
      const made = card({ id: "n", title: body.title });
      server = { ...server, cards: [made, ...server.cards] };
      return Promise.resolve(made);
    });
    setup();
    await screen.findByTestId("task-board");
    expect(screen.queryByTestId("task-add-row")).toBeNull();
    fireEvent.click(within(column(/^In progress/)).getByTestId("card-add-row"));
    const form = await screen.findByTestId("task-new");
    expect((within(form).getByLabelText("Column") as HTMLSelectElement).value).toBe("doing");
    fireEvent.change(within(form).getByLabelText("Title"), { target: { value: "Write the notes" } });
    fireEvent.click(within(form).getByTestId("task-create"));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/tasks", { list_id: 1, title: "Write the notes" }));
    await waitFor(() => expect(lastPlace()).toEqual(["/tasks/n/place", { column: "doing", after: "c", before: null }]));
    // New task (the header) opens it with the first column.
    fireEvent.click(screen.getByTestId("task-new-button"));
    const again = await screen.findByTestId("task-new");
    expect((within(again).getByLabelText("Column") as HTMLSelectElement).value).toBe("todo");
  });

  it("a read-only list's board cannot be changed", async () => {
    setup(freshBoard({ can_write: false }), list({ can_write: false }));
    await screen.findByTestId("task-board");
    expect(screen.getByText("Read-only: cards cannot be moved.")).toBeTruthy();
    expect(screen.queryByRole("combobox", { name: /^Move / })).toBeNull();
    expect(cardEl("Book a room").getAttribute("draggable")).toBe("false");
    fireEvent.keyDown(within(cardEl("Book a room")).getAllByRole("button")[0], { key: "]" });
    expect(api.put).not.toHaveBeenCalled();
  });

  it("edits the columns: a new one with a name, statuses one per column", async () => {
    setup();
    await screen.findByTestId("task-board");
    fireEvent.click(screen.getByRole("button", { name: "Board settings" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Edit columns" }));
    const dialog = screen.getByRole("dialog", { name: "Edit columns" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Add column" }));
    const save = within(dialog).getByRole("button", { name: "Save" }) as HTMLButtonElement;
    expect(save.disabled).toBe(true);
    expect(within(dialog).getByText("A column without a status needs a name.")).toBeTruthy();
    const names = within(dialog).getAllByLabelText("Column name");
    fireEvent.change(names[3], { target: { value: "Review" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Move Review up" }));
    // Done is taken by its column.
    const status = within(dialog).getByRole("combobox", { name: "Status of Review" }) as HTMLSelectElement;
    expect((within(status).getByRole("option", { name: "Done" }) as HTMLOptionElement).disabled).toBe(true);
    fireEvent.click(save);
    await waitFor(() =>
      expect(api.put).toHaveBeenCalledWith("/tasks/lists/1/board", {
        columns: [
          { id: "todo", name: "", role: "todo" },
          { id: "doing", name: "", role: "in_progress" },
          { name: "Review" },
          { id: "done", name: "", role: "done" },
        ],
      }),
    );
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getByRole("region", { name: /^Review, 0 cards/ })).toBeTruthy();
  });

  it("switches a list between list and board", async () => {
    setup(freshBoard(), list({ view: "list" }));
    expect(await screen.findByTestId("open-tasks")).toBeTruthy();
    const toggle = screen.getByTestId("task-view-toggle");
    expect(within(toggle).getByRole("button", { name: "List" }).getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(within(toggle).getByRole("button", { name: "Board" }));
    expect(await screen.findByTestId("task-board")).toBeTruthy();
    expect(api.put).toHaveBeenCalledWith("/tasks/lists/1", { view: "board" });
    expect(screen.queryByTestId("open-tasks")).toBeNull();
    fireEvent.click(within(screen.getByTestId("task-view-toggle")).getByRole("button", { name: "List" }));
    expect(await screen.findByTestId("open-tasks")).toBeTruthy();
  });

  it("shows the user's cards only with Assigned to me, and assigns a task to the user in its panel", async () => {
    setup(freshBoard({ cards: [card({ id: "a", title: "Draft the plan" }), card({ id: "c", title: "Ship it", column: "doing", assignees: ["me"], assigned_to_me: true })] }));
    await screen.findByTestId("task-board");
    expect(within(cardEl("Ship it")).getByTestId("card-assignees").getAttribute("aria-label")).toBe("Assigned to me");
    expect(within(cardEl("Draft the plan")).queryByTestId("card-assignees")).toBeNull();
    const chip = screen.getByRole("button", { name: "Assigned to me" });
    fireEvent.click(chip);
    expect(chip.getAttribute("aria-pressed")).toBe("true");
    await waitFor(() => expect(screen.queryByText("Draft the plan")).toBeNull());
    expect(screen.getByText("Ship it")).toBeTruthy();
    fireEvent.click(chip);
    fireEvent.click(within(cardEl("Draft the plan")).getAllByRole("button")[0]);
    const detail = await screen.findByTestId("task-detail");
    api.patch.mockResolvedValue({});
    fireEvent.click(within(detail).getByTestId("task-add-property"));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Assign to me" }));
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/a", { assignees: ["me"] }));
  });

  it("opens a card's details", async () => {
    setup();
    await screen.findByTestId("task-board");
    fireEvent.click(within(cardEl("Ship it")).getAllByRole("button")[0]);
    expect(useUiStore.getState()).toMatchObject({ taskListId: 1, taskId: "c" });
    expect(await screen.findByTestId("task-detail")).toBeTruthy();
  });
});

describe("list and board settings menu", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    env.mobile = false;
    forgetShownColumns();
    act(() => useUiStore.setState({ taskListId: 1, taskId: null, viewMode: "tasks" }));
  });

  const openMenu = (name: string) => {
    fireEvent.click(screen.getByRole("button", { name }));
    return screen.getByRole("menu", { name });
  };
  const items = (menu: HTMLElement) => within(menu).getAllByRole("menuitem").map((i) => i.textContent);

  it("an own board: rename, columns, labels & milestones and delete; the filter row keeps only filters", async () => {
    setup();
    await screen.findByTestId("task-board");
    const toolbar = screen.getByTestId("board-toolbar");
    expect(within(toolbar).queryByRole("button", { name: "Edit columns" })).toBeNull();
    expect(within(toolbar).queryByRole("button", { name: "Labels & milestones" })).toBeNull();
    expect(screen.queryByRole("button", { name: "Delete list" })).toBeNull();
    expect(items(openMenu("Board settings"))).toEqual(["Rename list", "Edit columns", "Labels & milestones", "Delete list"]);
  });

  it("an own list: rename and delete; delete asks first", async () => {
    api.del.mockResolvedValue({});
    setup(freshBoard(), list({ view: "list" }));
    await screen.findByTestId("open-tasks");
    const menu = openMenu("List settings");
    expect(items(menu)).toEqual(["Rename list", "Delete list"]);
    fireEvent.click(within(menu).getByRole("menuitem", { name: "Delete list" }));
    expect(screen.queryByRole("menu")).toBeNull();
    expect(api.del).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(api.del).toHaveBeenCalledWith("/tasks/lists/1"));
  });

  it("renames from the menu", async () => {
    setup(freshBoard(), list({ view: "list" }));
    await screen.findByTestId("open-tasks");
    fireEvent.click(within(openMenu("List settings")).getByRole("menuitem", { name: "Rename list" }));
    const field = screen.getByRole("textbox", { name: "List name" });
    fireEvent.change(field, { target: { value: "Plans" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/tasks/lists/1", { name: "Plans" }));
  });

  it("a synced list's board: only columns and labels & milestones (renamed and deleted on its account)", async () => {
    setup(freshBoard({ kind: "caldav" }), list({ kind: "caldav", account_id: 5, account: "Home server" }));
    await screen.findByTestId("task-board");
    expect(items(openMenu("Board settings"))).toEqual(["Edit columns", "Labels & milestones"]);
  });

  it("a synced list shown as a list: no settings button", async () => {
    setup(freshBoard({ kind: "caldav" }), list({ kind: "caldav", account_id: 5, account: "Home server", view: "list" }));
    await screen.findByTestId("open-tasks");
    expect(screen.queryByRole("button", { name: "List settings" })).toBeNull();
  });

  it("is used from the keyboard: arrows move, Escape closes back on the button", async () => {
    setup();
    await screen.findByTestId("task-board");
    const button = screen.getByRole("button", { name: "Board settings" });
    expect(button.getAttribute("aria-haspopup")).toBe("menu");
    const menu = openMenu("Board settings");
    expect(button.getAttribute("aria-expanded")).toBe("true");
    const all = within(menu).getAllByRole("menuitem");
    // (The first item takes the focus on the next frame; the arrows work from anywhere.)
    act(() => all[0].focus());
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(document.activeElement).toBe(all[1]);
    fireEvent.keyDown(document.activeElement!, { key: "ArrowUp" });
    fireEvent.keyDown(document.activeElement!, { key: "ArrowUp" });
    expect(document.activeElement).toBe(all[3]);
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(button);
  });

  it("on a wide screen puts the board's search first in the filter row", async () => {
    setup();
    await screen.findByTestId("task-board");
    const toolbar = screen.getByTestId("board-toolbar");
    const search = within(toolbar).getByTestId("task-list-search");
    expect(toolbar.firstElementChild).toBe(search);
    expect(within(search).getByRole("textbox", { name: "Search this board" })).toBeTruthy();
    expect(screen.getAllByTestId("task-list-search")).toHaveLength(1);
  });

  it("on a phone the settings menu is in the header too", async () => {
    env.mobile = true;
    setup();
    await screen.findByTestId("task-board");
    expect(items(openMenu("Board settings"))).toEqual(["Rename list", "Edit columns", "Labels & milestones", "Delete list"]);
  });
});

describe("board helpers", () => {
  it("place a card by its neighbours and move it the way the server will", () => {
    const b = freshBoard();
    const todo = b.cards.filter((c) => c.column === "todo" && !c.archived);
    expect(spotAt(todo, "x", 0)).toEqual({ after: null, before: "a" });
    expect(spotAt(todo, "a", 1)).toEqual({ after: "b", before: null });
    expect(spotAt(todo, "x", 9)).toEqual({ after: "b", before: null });
    const moved = moveLocally(b, { id: "b", column: "done", after: null, before: null });
    const done = moved.cards.filter((c) => c.column === "done");
    expect(done.map((c) => [c.id, c.completed])).toEqual([
      ["d", true],
      ["b", true],
    ]);
    expect(moveLocally(moved, { id: "d", column: "todo", after: "a", before: null }).cards.find((c) => c.id === "d")?.completed).toBe(false);
    expect(moveLocally(b, { id: "nope", column: "done", after: null, before: null })).toBe(b);
  });

  it("shows the start of the notes as plain text, without checklists and code", () => {
    expect(notesExcerpt("# Plan\n- [ ] one\n**Bold** and [a link](https://example.com)\n```\ncode\n```\n- item")).toBe("Plan Bold and a link item");
    expect(notesExcerpt("- [ ] only a checklist")).toBe("");
    expect(notesExcerpt("x".repeat(300), 20)).toBe(`${"x".repeat(19)}…`);
  });

  it("counts Markdown checklists in notes", () => {
    expect(checklist("- [ ] one\n* [x] two\n  - [X] three\nnot - [ ] this")).toEqual({ done: 2, total: 3 });
    expect(checklist("no list")).toBeNull();
  });
});

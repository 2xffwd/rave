import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { answerConfirm } from "@/test/confirm";
import { useUiStore } from "@/stores/useUiStore";
import type { Board, BoardCard, BoardMembers, Task, TaskList, TaskListShared, TaskPatch } from "@/types/task";
import { patchedTask } from "@/hooks/useTasks";
import { TasksPanel } from "../TasksPanel";
import { githubLink } from "../TaskDetail";
import { closesOnEscape, expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";

const api = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn(), put: vi.fn(), patch: vi.fn(), del: vi.fn() }));
vi.mock("@/lib/api", () => ({ apiGet: api.get, apiPost: api.post, apiPut: api.put, apiPatch: api.patch, apiDelete: api.del }));
const toast = vi.hoisted(() => Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn(), warning: vi.fn(), info: vi.fn() }));
vi.mock("sonner", () => ({ toast }));
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => false }));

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
    labels: [],
    milestone: null,
    number: null,
    links: [],
    blocked: false,
    ...over,
  };
}

function board(over: Partial<Board> = {}): Board {
  return {
    list_id: 1,
    kind: "local",
    can_write: true,
    view: "board",
    format: 1,
    default: false,
    columns: [
      { id: "todo", name: "", role: "todo" },
      { id: "doing", name: "", role: "in_progress" },
      { id: "done", name: "", role: "done" },
    ],
    labels: [
      { id: "bug", name: "Bug", color: "red" },
      { id: "docs", name: "Docs", color: "blue" },
    ],
    milestones: [{ id: "m1", name: "1.0", date: null, state: "open" }],
    cards: [
      card({ id: "a", number: 1, title: "Fix login", notes: "Steps:\n\n- [ ] reproduce\n\nGitHub: [#7](https://github.com/example/app/issues/7)", labels: ["bug"], priority: 1, due: "2027-03-01", due_all_day: true }),
      card({ id: "b", number: 2, title: "Write guide" }),
      card({ id: "c", number: 3, title: "Plan the release", column: "doing" }),
    ],
    ...over,
  };
}

const other: TaskList = list({ id: 2, name: "Errands", view: "list" });

let server: Board;
let lists: TaskList[];
let members: BoardMembers | null;
/** What the server was sent for each task (patches are kept, so a reload shows them). */
let kept: Record<string, Partial<Task>>;
let client: QueryClient;

function withKept(c: BoardCard): BoardCard {
  return { ...c, ...kept[c.id] } as BoardCard;
}

function setup(b: Board = board(), ls: TaskList[] = [list(), other]) {
  server = b;
  lists = ls;
  const id = (path: string) => decodeURIComponent(path.split("/")[2]);
  api.get.mockImplementation((path: string) => {
    if (path === "/tasks/lists") return Promise.resolve({ lists });
    if (path === `/tasks/lists/${b.list_id}/board`) return Promise.resolve({ ...server, cards: server.cards.map(withKept) });
    if (path === `/tasks/lists/${b.list_id}/members` && members) return Promise.resolve(members);
    if (path.startsWith(`/tasks?list_id=${b.list_id}`)) return Promise.resolve({ tasks: server.cards.map(withKept) });
    if (path.startsWith("/tasks?")) return Promise.resolve({ tasks: [] });
    if (/^\/tasks\/[^/]+\/comments$/.test(path) && b.kind !== "matrix") return Promise.resolve({ shared: false, room: null, account: null, thread: null, comments: [] });
    return Promise.reject(new Error(`unexpected ${path}`));
  });
  api.patch.mockImplementation((path: string, body: TaskPatch) => {
    const { labels_add, labels_remove, links_add, links_remove, ...plain } = body;
    kept[id(path)] = { ...kept[id(path)], ...(plain as Partial<Task>) };
    // A change of labels goes on the labels as the server has them.
    if (labels_add || labels_remove || links_add || links_remove) {
      const now = withKept(server.cards.find((c) => c.id === id(path))!);
      kept[id(path)].labels = patchedTask(now, { labels_add, labels_remove }).labels;
    }
    return Promise.resolve(withKept(server.cards.find((c) => c.id === id(path))!));
  });
  api.put.mockImplementation((path: string, body: { column?: string; labels?: { id?: string; name: string; color: string }[] }) => {
    if (path.endsWith("/place")) {
      kept[id(path)] = { ...kept[id(path)], column: body.column } as Partial<Task>;
      return Promise.resolve({ ...server, cards: server.cards.map(withKept) });
    }
    if (path.endsWith("/labels")) {
      server = { ...server, labels: (body.labels ?? []).map((l, i) => ({ id: l.id ?? `new${i}`, name: l.name, color: l.color as "red" })) };
      return Promise.resolve(server);
    }
    return Promise.resolve(server);
  });
  api.del.mockResolvedValue({});
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return renderWithIntl(
    <QueryClientProvider client={client}>
      <TasksPanel />
    </QueryClientProvider>,
  );
}

async function open(id: string): Promise<HTMLElement> {
  act(() => useUiStore.setState({ taskListId: server.list_id, taskId: id, viewMode: "tasks" }));
  return screen.findByTestId("task-detail");
}

/** The Undo of the last "Saved" notice. */
function undoLast() {
  const calls = toast.mock.calls.filter((c) => c[0] === "Saved");
  const action = (calls.at(-1)?.[1] as { action: { onClick: () => void } }).action;
  act(() => action.onClick());
}

describe("the task panel", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    kept = {};
    members = null;
    act(() => useUiStore.setState({ taskListId: 1, taskId: null, viewMode: "tasks", taskNotesRaw: false, shortcutPreset: "gmail" }));
  });

  it("opens to read: notes shown, Edit opens the editor, Done saves them (with Undo) and Cancel drops them", async () => {
    setup();
    const detail = await open("a");
    const notes = within(detail).getByTestId("task-notes");
    expect(notes.getAttribute("contenteditable")).toBe("false");
    expect(within(detail).queryByRole("toolbar")).toBeNull();
    // A box still ticks, saved at once.
    fireEvent.click(within(notes).getByRole("checkbox", { name: "Done: reproduce" }));
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/a", { notes: expect.stringContaining("- [x] reproduce") }));

    fireEvent.click(within(detail).getByTestId("task-notes-edit"));
    expect(within(detail).getByRole("toolbar")).toBeDefined();
    await waitFor(() => expect(within(detail).getByTestId("task-notes").getAttribute("contenteditable")).toBe("true"));
    fireEvent.click(within(detail).getByRole("button", { name: "Markdown" }));
    fireEvent.change(within(detail).getByTestId("task-notes-markdown"), { target: { value: "Rewritten" } });
    fireEvent.click(within(detail).getByRole("button", { name: "Cancel" }));
    expect(within(detail).queryByRole("toolbar")).toBeNull();
    expect(api.patch).not.toHaveBeenCalledWith("/tasks/a", { notes: "Rewritten" });

    // A double-click opens it too.
    fireEvent.doubleClick(within(detail).getByTestId("task-notes-view"));
    fireEvent.change(within(detail).getByTestId("task-notes-markdown"), { target: { value: "Rewritten" } });
    fireEvent.click(within(detail).getByTestId("task-notes-done"));
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/a", { notes: "Rewritten" }));
    await waitFor(() => expect(within(detail).getByTestId("task-saved").textContent).toBe("Saved"));
    undoLast();
    await waitFor(() => expect(api.patch).toHaveBeenLastCalledWith("/tasks/a", { notes: expect.stringContaining("reproduce") }));
  });

  it("edits the title in place: Enter saves, Escape cancels, Undo takes it back", async () => {
    setup();
    const detail = await open("b");
    expect(within(detail).queryByRole("button", { name: "Save" })).toBeNull();
    fireEvent.click(within(detail).getByTestId("task-title"));
    let field = within(detail).getByLabelText("Title");
    fireEvent.change(field, { target: { value: "Throw away" } });
    fireEvent.keyDown(field, { key: "Escape" });
    expect(within(detail).getByTestId("task-title").textContent).toBe("Write guide");
    // Escape in the field does not close the panel.
    expect(useUiStore.getState().taskId).toBe("b");

    fireEvent.click(within(detail).getByTestId("task-title"));
    field = within(detail).getByLabelText("Title");
    fireEvent.change(field, { target: { value: "Write the guide" } });
    fireEvent.keyDown(field, { key: "Enter" });
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/b", { title: "Write the guide" }));
    expect(api.patch).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(within(detail).getByTestId("task-title").textContent).toBe("Write the guide"));
    undoLast();
    await waitFor(() => expect(api.patch).toHaveBeenLastCalledWith("/tasks/b", { title: "Write guide" }));

    // Leaving the field saves too; an empty title is not saved.
    fireEvent.click(within(detail).getByTestId("task-title"));
    field = within(detail).getByLabelText("Title");
    fireEvent.change(field, { target: { value: "  " } });
    fireEvent.blur(field);
    expect(api.patch).toHaveBeenCalledTimes(2);
  });

  it("shows a card's properties as chips and offers only the missing ones under + Add", async () => {
    setup();
    let detail = await open("a");
    expect(within(detail).getByTestId("task-number").textContent).toBe("#1");
    expect((await within(detail).findAllByTestId("task-label")).map((l) => l.textContent)).toEqual(["Bug"]);
    expect(within(detail).getByTestId("task-priority").textContent).toContain("High");
    expect(within(detail).getByTestId("task-due-chip")).toBeDefined();
    fireEvent.click(within(detail).getByTestId("task-add-property"));
    const menu = await screen.findByRole("menu", { name: "Add" });
    expect(within(menu).getAllByRole("menuitem").map((i) => i.textContent)).toEqual(["Assign to me", "Milestone", "Links"]);
    fireEvent.keyDown(menu, { key: "Escape" });

    // A simple card stays simple: no chips, everything under + Add.
    detail = await open("b");
    for (const id of ["task-labels", "task-priority", "task-due-chip", "task-milestone", "task-link-chips"]) expect(within(detail).queryByTestId(id)).toBeNull();
    fireEvent.click(within(detail).getByTestId("task-add-property"));
    const items = within(await screen.findByRole("menu", { name: "Add" })).getAllByRole("menuitem");
    expect(items.map((i) => i.textContent)).toEqual(["Assign to me", "Due date", "Priority", "Labels", "Milestone", "Links"]);
  });

  it("assigns people of a shared board with a picker to search", async () => {
    const shared: TaskListShared = { account: "main", room_id: "!r:example.com", user_id: "@anna:example.com", role: "member", members: 30, notices: true, can_manage: false, can_invite: false, can_set_roles: false, newer_format: false, pending: 0, loaded: true };
    const names = ["Anna", "Bob", ...Array.from({ length: 28 }, (_, i) => `Member ${i + 1}`)];
    members = {
      members: names.map((n, i) => ({ user_id: `@${n.toLowerCase().replace(" ", "")}:example.com`, name: n, membership: "join" as const, level: 0, role: "member" as const, me: i === 0 })),
      can_invite: false,
      can_remove: false,
      can_set_roles: false,
    };
    const b = board({ list_id: 9, kind: "matrix", shared, labels: [], milestones: [], cards: [card({ id: "s", list_id: 9, number: 4, title: "Plant tulips", assignees: ["@bob:example.com"] })] });
    setup(b, [list({ id: 9, name: "Garden", kind: "matrix", shared })]);
    const detail = await open("s");
    const chip = await within(detail).findByTestId("task-assignees-chip");
    await waitFor(() => expect(chip.getAttribute("title")).toBe("Assigned to Bob"));
    fireEvent.click(chip);
    const picker = await screen.findByTestId("task-assignees");
    const search = within(picker).getByRole("combobox", { name: "Search people" });
    // The user first; a search narrows the list.
    expect(within(picker).getAllByRole("option")[0].textContent).toContain("Anna (you)");
    fireEvent.change(search, { target: { value: "member 2" } });
    expect(within(picker).getAllByRole("option").map((o) => within(o).getByText(/^Member/).textContent)).toEqual(["Member 2", "Member 20", "Member 21", "Member 22", "Member 23", "Member 24", "Member 25", "Member 26", "Member 27", "Member 28"]);
    // Picked from the keyboard: down, Enter.
    fireEvent.keyDown(search, { key: "ArrowDown" });
    fireEvent.keyDown(search, { key: "Enter" });
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/s", { assignees: ["@bob:example.com", "@member20:example.com"] }));
    // And taken off with a click.
    fireEvent.change(search, { target: { value: "bob" } });
    const bob = within(picker).getByRole("option", { name: /^Bob/ });
    expect(bob.getAttribute("aria-selected")).toBe("true");
    fireEvent.click(bob);
    await waitFor(() => expect(api.patch).toHaveBeenLastCalledWith("/tasks/s", { assignees: ["@member20:example.com"] }));
    // Closing it offers Undo for both picks at once.
    fireEvent.keyDown(search, { key: "Escape" });
    await waitFor(() => expect(toast).toHaveBeenCalledWith("Saved", expect.anything()));
    undoLast();
    await waitFor(() => expect(api.patch).toHaveBeenLastCalledWith("/tasks/s", { assignees: ["@bob:example.com"] }));
  });

  it("picks labels with a search, and makes a new label for a manager", async () => {
    setup();
    const detail = await open("a");
    fireEvent.click(await within(detail).findByTestId("task-labels"));
    const picker = await screen.findByTestId("task-marks");
    const search = within(picker).getByRole("combobox", { name: "Search labels" });
    fireEvent.change(search, { target: { value: "do" } });
    expect(within(picker).getAllByRole("option").map((o) => o.textContent)).toEqual(["Docs", "Create label “do”"]);
    fireEvent.click(within(picker).getByRole("option", { name: "Docs" }));
    // A change, not the whole list: a label someone else set meanwhile stays.
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/a", { labels_add: ["docs"] }));

    fireEvent.change(search, { target: { value: "UX" } });
    fireEvent.click(within(picker).getByTestId("picker-create"));
    await waitFor(() =>
      expect(api.put).toHaveBeenCalledWith("/tasks/lists/1/labels", {
        labels: [
          { id: "bug", name: "Bug", color: "red" },
          { id: "docs", name: "Docs", color: "blue" },
          { name: "UX", color: expect.any(String) },
        ],
      }),
    );
    await waitFor(() => expect(api.patch).toHaveBeenLastCalledWith("/tasks/a", { labels_add: ["new2"] }));
  });

  it("does not undo a change someone made again since", async () => {
    setup();
    const detail = await open("b");
    fireEvent.click(within(detail).getByTestId("task-title"));
    const field = within(detail).getByLabelText("Title");
    fireEvent.change(field, { target: { value: "Write the guide" } });
    fireEvent.keyDown(field, { key: "Enter" });
    await waitFor(() => expect(within(detail).getByTestId("task-title").textContent).toBe("Write the guide"));
    // Another member renames it meanwhile: Undo would bring back the old title over theirs.
    kept.b = { ...kept.b, title: "Write the user guide" };
    await act(() => client.invalidateQueries());
    await waitFor(() => expect(within(detail).getByTestId("task-title").textContent).toBe("Write the user guide"));
    const calls = api.patch.mock.calls.length;
    undoLast();
    expect(toast).toHaveBeenLastCalledWith("Not undone: it was changed again since.");
    expect(api.patch.mock.calls.length).toBe(calls);

    // A move: undone while the card is where the user put it, not once it moved on.
    const status = within(detail).getByTestId("task-status");
    fireEvent.click(status);
    fireEvent.click(within(await screen.findByRole("menu", { name: "Status" })).getByRole("menuitemradio", { name: "In progress" }));
    await waitFor(() => expect(within(detail).getByTestId("task-status").textContent).toContain("In progress"));
    kept.b = { ...kept.b, column: "done" } as Partial<Task>;
    await act(() => client.invalidateQueries());
    await waitFor(() => expect(within(detail).getByTestId("task-status").textContent).toContain("Done"));
    const puts = api.put.mock.calls.length;
    undoLast();
    expect(toast).toHaveBeenLastCalledWith("Not undone: it was changed again since.");
    expect(api.put.mock.calls.length).toBe(puts);
  });

  it("undoes labels as a change, and not once they changed again", async () => {
    setup();
    const detail = await open("a");
    fireEvent.click(await within(detail).findByTestId("task-labels"));
    const picker = await screen.findByTestId("task-marks");
    fireEvent.click(within(picker).getByRole("option", { name: "Docs" }));
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/a", { labels_add: ["docs"] }));
    fireEvent.keyDown(within(picker).getByRole("combobox"), { key: "Escape" });
    await waitFor(() => expect(toast).toHaveBeenCalledWith("Saved", expect.anything()));
    undoLast();
    await waitFor(() => expect(api.patch).toHaveBeenLastCalledWith("/tasks/a", { labels_add: [], labels_remove: ["docs"] }));

    // Added again, then taken off by someone else: nothing to undo.
    fireEvent.click(within(detail).getByTestId("task-labels"));
    const again = await screen.findByTestId("task-marks");
    fireEvent.click(within(again).getByRole("option", { name: "Docs" }));
    await waitFor(() => expect(api.patch).toHaveBeenLastCalledWith("/tasks/a", { labels_add: ["docs"] }));
    fireEvent.keyDown(within(again).getByRole("combobox"), { key: "Escape" });
    kept.a = { ...kept.a, labels: ["bug"] };
    await act(() => client.invalidateQueries());
    await waitFor(() => expect(within(detail).getAllByTestId("task-label").map((l) => l.textContent)).toEqual(["Bug"]));
    const calls = api.patch.mock.calls.length;
    undoLast();
    expect(toast).toHaveBeenLastCalledWith("Not undone: it was changed again since.");
    expect(api.patch.mock.calls.length).toBe(calls);
  });

  it("moves the card to another list and makes it a subtask from the ⋯ menu", async () => {
    setup(board({ cards: [...board().cards, card({ id: "d", number: 4, title: "Old thing", completed: true, column: "done" })] }));
    let detail = await open("b");
    fireEvent.click(within(detail).getByTestId("task-menu"));
    fireEvent.click(await screen.findByTestId("task-menu-parent"));
    const dialog = await screen.findByTestId("task-parent-dialog");
    await waitFor(() => expectModalDialog(dialog, { name: "Make subtask of" }));
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    // Not itself, nor a done task.
    expect(within(dialog).getAllByRole("option").map((o) => o.textContent)).toEqual(["Not a subtask", "Fix login#1", "Plan the release#3"]);
    fireEvent.change(within(dialog).getByRole("combobox"), { target: { value: "plan" } });
    fireEvent.keyDown(within(dialog).getByRole("combobox"), { key: "Enter" });
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/b", { parent_id: "c" }));
    expect(screen.queryByTestId("task-parent-dialog")).toBeNull();
    detail = screen.getByTestId("task-detail");
    await waitFor(() => expect(within(detail).getByTestId("task-parent").textContent).toBe("Subtask of Plan the release"));

    fireEvent.click(within(detail).getByTestId("task-menu"));
    fireEvent.click(await screen.findByTestId("task-menu-move"));
    const move = await screen.findByTestId("task-move-dialog");
    await waitFor(() => expectModalDialog(move, { name: /Move/ }));
    // Escape closes the dialog, not the card behind it.
    await closesOnEscape(move);
    expect(screen.getByTestId("task-detail")).toBeTruthy();
    fireEvent.click(within(detail).getByTestId("task-menu"));
    fireEvent.click(await screen.findByTestId("task-menu-move"));
    const moveAgain = await screen.findByTestId("task-move-dialog");
    fireEvent.click(within(moveAgain).getByRole("option", { name: "Errands" }));
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/b", { list_id: 2, parent_id: null }));
    await waitFor(() => expect(useUiStore.getState()).toMatchObject({ taskListId: 2, taskId: "b" }));
  });

  it("moves the card between columns with the status button, and archives and deletes it from the ⋯ menu", async () => {
    setup();
    const detail = await open("b");
    const status = within(detail).getByTestId("task-status");
    await waitFor(() => expect(status.textContent).toContain("To do"));
    fireEvent.click(status);
    const menu = await screen.findByRole("menu", { name: "Status" });
    expect(within(menu).getAllByRole("menuitemradio").map((i) => [i.textContent, i.getAttribute("aria-checked")])).toEqual([
      ["To do", "true"],
      ["In progress", "false"],
      ["Done", "false"],
    ]);
    fireEvent.click(within(menu).getByRole("menuitemradio", { name: "In progress" }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/tasks/b/place", { column: "doing", after: null, before: "c" }));
    await waitFor(() => expect(within(detail).getByTestId("task-status").textContent).toContain("In progress"));
    undoLast();
    await waitFor(() => expect(api.put).toHaveBeenLastCalledWith("/tasks/b/place", expect.objectContaining({ column: "todo" })));

    fireEvent.click(within(detail).getByTestId("task-menu"));
    fireEvent.click(await screen.findByTestId("task-menu-archive"));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/tasks/b/place", { archived: true }));

    fireEvent.click(within(detail).getByTestId("task-menu"));
    fireEvent.click(await screen.findByTestId("task-menu-delete"));
    expect(await answerConfirm("Cancel")).toContain("Write guide");
    expect(api.del).not.toHaveBeenCalled();
    fireEvent.click(within(detail).getByTestId("task-menu"));
    fireEvent.click(await screen.findByTestId("task-menu-delete"));
    await answerConfirm("Delete");
    await waitFor(() => expect(api.del).toHaveBeenCalledWith("/tasks/b"));
  });

  it("on a list shown as a list the status is open or done", async () => {
    setup(board({ view: "list" }), [list({ view: "list" })]);
    const detail = await open("b");
    fireEvent.click(within(detail).getByTestId("task-status"));
    const menu = await screen.findByRole("menu", { name: "Status" });
    expect(within(menu).getAllByRole("menuitemradio").map((i) => i.textContent)).toEqual(["Open", "Completed"]);
    fireEvent.click(within(menu).getByRole("menuitemradio", { name: "Completed" }));
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/b", { completed: true }));
  });

  it("has keys for the open panel, not while typing, and none with the set Off", async () => {
    setup();
    const detail = await open("b");
    const key = (k: string, target: Element = detail) => fireEvent.keyDown(target, { key: k });
    key("e");
    expect(within(detail).getByRole("toolbar")).toBeDefined();
    fireEvent.click(within(detail).getByRole("button", { name: "Cancel" }));

    key("c");
    expect(document.activeElement).toBe(within(detail).getByTestId("card-comment-input"));
    // Typed in the comment box: not a shortcut.
    key("e", document.activeElement!);
    expect(within(detail).queryByRole("toolbar")).toBeNull();

    key("l");
    expect(await screen.findByTestId("task-marks")).toBeDefined();
    fireEvent.keyDown(screen.getByRole("combobox", { name: "Search labels" }), { key: "Escape" });
    await waitFor(() => expect(screen.queryByTestId("task-marks")).toBeNull());
    key("m");
    expect(await screen.findByTestId("task-milestone-picker")).toBeDefined();
    fireEvent.keyDown(screen.getByRole("combobox", { name: "Search milestones" }), { key: "Escape" });
    key("d");
    expect(await screen.findByTestId("task-due-editor")).toBeDefined();
    fireEvent.keyDown(screen.getByLabelText("Due", { selector: "input" }), { key: "Escape" });
    await waitFor(() => expect(screen.queryByTestId("task-due-editor")).toBeNull());
    // On a list that is not shared, a assigns the user.
    key("a");
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/b", { assignees: ["me"] }));

    act(() => useUiStore.setState({ shortcutPreset: "off" }));
    key("e");
    expect(within(detail).queryByRole("toolbar")).toBeNull();
    act(() => useUiStore.setState({ shortcutPreset: "gmail" }));
    key("Escape");
    expect(useUiStore.getState().taskId).toBeNull();
  });

  it("shows a read-only card without anything to change", async () => {
    setup(board({ can_write: false, cards: board().cards.map((c) => ({ ...c, can_write: false })) }), [list({ can_write: false })]);
    const detail = await open("a");
    expect(within(detail).getByText("You cannot change this task: its list is read-only.")).toBeDefined();
    expect(within(detail).getByTestId("task-title").tagName).toBe("H2");
    expect(within(detail).getByTestId("task-status").tagName).toBe("SPAN");
    expect(within(detail).getByTestId("task-priority").tagName).toBe("SPAN");
    expect(within(detail).queryByTestId("task-add-property")).toBeNull();
    expect(within(detail).queryByTestId("task-notes-edit")).toBeNull();
    for (const box of within(within(detail).getByTestId("task-notes")).getAllByRole("checkbox")) expect((box as HTMLInputElement).disabled).toBe(true);
    fireEvent.keyDown(detail, { key: "e" });
    expect(within(detail).queryByRole("toolbar")).toBeNull();
    fireEvent.click(within(detail).getByTestId("task-menu"));
    expect((await screen.findAllByRole("menuitem")).map((i) => i.textContent)).toEqual(["Copy link"]);
  });

  it("shows the GitHub issue a card came from in its header", async () => {
    expect(githubLink("Text\nGitHub: [#47](https://github.com/example/app/issues/47)")).toEqual({ number: 47, url: "https://github.com/example/app/issues/47" });
    expect(githubLink("GitHub: [#47](https://evil.example.com/x)")).toBeNull();
    setup();
    const detail = await open("a");
    expect(within(detail).getByTestId("task-github").getAttribute("href")).toBe("https://github.com/example/app/issues/7");
    // The notes keep the line.
    expect(within(detail).getByTestId("task-notes").textContent).toContain("GitHub:");
  });

  it("writes a new task in the panel and opens it once made", async () => {
    api.post.mockResolvedValue(card({ id: "n", title: "Call the plumber" }));
    setup();
    await screen.findByTestId("task-board");
    fireEvent.click(screen.getByTestId("task-new-button"));
    const panel = await screen.findByTestId("task-new");
    expect((within(panel).getByLabelText("Title") as HTMLInputElement).value).toBe("");
    fireEvent.change(within(panel).getByLabelText("Title"), { target: { value: "Call the plumber" } });
    fireEvent.change(within(panel).getByLabelText("Priority"), { target: { value: "high" } });
    fireEvent.change(within(panel).getByLabelText("Due"), { target: { value: "2027-04-01" } });
    fireEvent.click(within(panel).getByTestId("task-create"));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/tasks", { list_id: 1, title: "Call the plumber", due: "2027-04-01", due_all_day: true, priority: 1 }));
    await waitFor(() => expect(useUiStore.getState().taskId).toBe("n"));
    expect(screen.queryByTestId("task-new")).toBeNull();
  });
});

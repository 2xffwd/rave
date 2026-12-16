import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { useUiStore } from "@/stores/useUiStore";
import type { Board, BoardCard, BoardMilestone, Task, TaskList } from "@/types/task";
import { TasksPanel } from "../TasksPanel";
import { archivedGroups, cardRefParts, cardRefs, chipClass, matchesFilter, releasedCards, sortedMilestones } from "../marks";
import { closesOnEscape, expectFocusTrapped, expectModalDialog, expectNoAxeViolations, openDialog } from "@/test/dialog";

const api = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn(), put: vi.fn(), patch: vi.fn(), del: vi.fn() }));
vi.mock("@/lib/api", () => ({ apiGet: api.get, apiPost: api.post, apiPut: api.put, apiPatch: api.patch, apiDelete: api.del }));
vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn(), warning: vi.fn() }) }));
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
    ...over,
  };
}

const MILESTONES: BoardMilestone[] = [
  { id: "m13", name: "1.3", date: "2026-11-01", state: "released" },
  { id: "m14", name: "1.4", date: "2027-01-15", state: "open" },
];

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
      { id: "done", name: "", role: "done" },
    ],
    labels: [
      { id: "bug", name: "Bug", color: "red" },
      { id: "docs", name: "Docs", color: "blue" },
    ],
    milestones: MILESTONES,
    cards: [
      card({ id: "a", number: 1, title: "Fix login", labels: ["bug"], milestone: "m14", notes: "See #2 first" }),
      card({ id: "b", number: 2, title: "Write guide", labels: ["docs"] }),
      card({ id: "c", number: 3, title: "Ship", column: "done", completed: true }),
      card({ id: "d", number: 4, title: "Old release", archived: true, milestone: "m13" }),
      card({ id: "e", number: 5, title: "Stray", archived: true }),
    ],
    ...over,
  };
}

let server: Board;

function setup(b: Board = board(), l: TaskList = list()) {
  server = b;
  api.get.mockImplementation((path: string) => {
    if (path === "/tasks/lists") return Promise.resolve({ lists: [l] });
    if (path === "/tasks/lists/1/board") return Promise.resolve(server);
    if (path.startsWith("/tasks?")) return Promise.resolve({ tasks: server.cards as Task[] });
    return Promise.reject(new Error(`unexpected ${path}`));
  });
  api.put.mockImplementation((path: string) => Promise.resolve(path.endsWith("/labels") || path.endsWith("/milestones") ? server : server));
  api.post.mockImplementation(() => Promise.resolve({ board: server, archived: 1 }));
  api.patch.mockImplementation((path: string, body: Record<string, unknown>) => {
    const id = decodeURIComponent(path.split("/")[2]);
    const t = server.cards.find((c) => c.id === id)!;
    return Promise.resolve({ ...t, ...body });
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return renderWithIntl(
    <QueryClientProvider client={client}>
      <TasksPanel />
    </QueryClientProvider>,
  );
}

function cardEl(title: string): HTMLElement {
  return screen.getAllByTestId("board-card").find((c) => c.textContent?.includes(title))!;
}

function shown(): string[] {
  return screen.queryAllByTestId("card-title").map((c) => c.textContent ?? "");
}

describe("labels, milestones and numbers", () => {
  it("finds card references, not fragments or entities", () => {
    expect(cardRefs("See #12, and #3. Not a#4, x.html#5, &#39; or #12 again")).toEqual([12, 3]);
    expect(cardRefParts("(#7)")).toEqual([{ text: "(" }, { text: "#7", number: 7 }, { text: ")" }]);
    expect(cardRefParts("#1")).toEqual([{ text: "#1", number: 1 }]);
  });

  it("filters, sorts and groups by milestone", () => {
    const a = { labels: ["bug"], milestone: "m14" };
    expect(matchesFilter(a, { labels: ["bug"], milestone: "open" }, MILESTONES)).toBe(true);
    expect(matchesFilter(a, { labels: ["docs"], milestone: null }, MILESTONES)).toBe(false);
    expect(matchesFilter({ labels: [], milestone: "gone" }, { labels: [], milestone: "none" }, MILESTONES)).toBe(true);
    expect(sortedMilestones(MILESTONES).map((m) => m.name)).toEqual(["1.4", "1.3"]);
    const groups = archivedGroups([card({ id: "x", milestone: "m13" }), card({ id: "y" })], MILESTONES);
    expect(groups.map((g) => [g.milestone?.name ?? null, g.cards.length])).toEqual([["1.3", 1], [null, 1]]);
    expect(chipClass("url(x)")).toBe(chipClass("gray"));
  });

  beforeEach(() => {
    vi.clearAllMocks();
    act(() => useUiStore.setState({ taskListId: 1, taskId: null, viewMode: "tasks" }));
  });

  it("shows numbers, labels and milestones on cards, and filters by them", async () => {
    setup();
    await screen.findByTestId("task-board");
    const fix = cardEl("Fix login");
    expect(within(fix).getByTestId("card-number").textContent).toBe("#1");
    expect(within(fix).getByTestId("card-label").textContent).toBe("Bug");
    expect(within(fix).getByTestId("card-milestone").textContent).toBe("1.4");
    expect(shown()).toEqual(["Fix login", "Write guide", "Ship"]);
    fireEvent.change(screen.getByTestId("board-filter-label"), { target: { value: "docs" } });
    expect(shown()).toEqual(["Write guide"]);
    fireEvent.change(screen.getByTestId("board-filter-label"), { target: { value: "" } });
    fireEvent.change(screen.getByTestId("board-filter-milestone"), { target: { value: "open" } });
    expect(shown()).toEqual(["Fix login"]);
    fireEvent.change(screen.getByTestId("board-filter-milestone"), { target: { value: "none" } });
    expect(shown()).toEqual(["Write guide", "Ship"]);
  });

  it("opens the card a note refers to", async () => {
    setup();
    await screen.findByTestId("task-board");
    fireEvent.click(within(cardEl("Fix login")).getByRole("button", { name: "#2" }));
    await waitFor(() => expect(useUiStore.getState().taskId).toBe("b"));
  });

  it("groups the archive by milestone", async () => {
    setup();
    await screen.findByTestId("task-board");
    fireEvent.click(screen.getByRole("button", { name: "Archived (2)" }));
    const groups = within(screen.getByTestId("archived-cards")).getAllByTestId("archived-group");
    expect(groups.map((g) => within(g).getAllByRole("button")[0].textContent)).toEqual([expect.stringMatching(/^1\.3 \(.+, 1 card\)$/), "No milestone (1 card)"]);
    fireEvent.click(within(groups[0]).getAllByRole("button")[0]);
    expect(within(groups[0]).getByText("Old release")).toBeTruthy();
  });

  it("archives Done as a release", async () => {
    setup();
    await screen.findByTestId("task-board");
    fireEvent.click(screen.getByTestId("board-release"));
    const dialog = await screen.findByRole("dialog", { name: "Archive done as release" });
    // The milestone field starts with focus.
    expectModalDialog(dialog, { name: "Archive done as release" });
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    const name = within(dialog).getByPlaceholderText("e.g. 1.4") as HTMLInputElement;
    expect(name.value).toBe("1.4");
    fireEvent.change(name, { target: { value: "2.0" } });
    expect(within(dialog).getByText(/A new milestone “2.0” is made/)).toBeTruthy();
    fireEvent.click(within(dialog).getByTestId("board-release-submit"));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/tasks/lists/1/release", { milestone: "2.0", date: expect.stringMatching(/^\d{4}-\d{2}-\d{2}$/) }));
  });

  it("counts the Done cards of this milestone or none, as the server releases them", async () => {
    const cards = [
      card({ id: "c", number: 3, title: "Ship", column: "done", completed: true }),
      card({ id: "f", number: 6, title: "For 1.4", column: "done", completed: true, milestone: "m14" }),
      card({ id: "g", number: 7, title: "For 1.3", column: "done", completed: true, milestone: "m13" }),
      card({ id: "h", number: 8, title: "Gone milestone", column: "done", completed: true, milestone: "m99" }),
      card({ id: "i", number: 9, title: "Archived", column: "done", completed: true, archived: true }),
    ];
    expect(releasedCards({ columns: board().columns, cards, milestones: MILESTONES }, "m14").cards.map((c) => c.id)).toEqual(["c", "f", "h"]);
    expect(releasedCards({ columns: board().columns, cards, milestones: MILESTONES }, undefined)).toMatchObject({ others: 2 });
    setup(board({ cards }));
    await screen.findByTestId("task-board");
    fireEvent.click(screen.getByTestId("board-release"));
    const dialog = await screen.findByRole("dialog", { name: "Archive done as release" });
    const hint = within(dialog).getByTestId("board-release-hint");
    expect(hint.textContent).toContain("The 3 cards in Done get");
    expect(hint.textContent).toContain("1 card with another milestone stays in Done.");
    expect(within(dialog).getByTestId("board-release-submit").textContent).toContain("Archive 3 cards");
    // A new name: only the cards without a (known) milestone go.
    fireEvent.change(within(dialog).getByPlaceholderText("e.g. 1.4"), { target: { value: "2.0" } });
    expect(hint.textContent).toContain("The 2 cards in Done get");
    expect(hint.textContent).toContain("2 cards with another milestone stay in Done.");
  });

  it("edits the columns in a dialog that keeps focus and closes on Escape, back on its button", async () => {
    setup();
    await screen.findByTestId("task-board");
    // From the board's settings menu; closed, the focus is back on the settings button.
    const opener = screen.getByRole("button", { name: "Board settings" });
    fireEvent.click(opener);
    const item = within(screen.getByRole("menu", { name: "Board settings" })).getByRole("menuitem", { name: "Edit columns" });
    const dialog = await openDialog(item, "Edit columns");
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    await closesOnEscape(dialog, opener);
    // Escape closed only the dialog.
    expect(screen.getByTestId("task-board")).toBeTruthy();
  });

  it("edits labels and milestones, and not on a shared board it does not manage", async () => {
    setup();
    await screen.findByTestId("task-board");
    fireEvent.click(screen.getByRole("button", { name: "Board settings" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Labels & milestones" }));
    const dialog = await screen.findByRole("dialog", { name: "Labels and milestones" });
    await waitFor(() => expectModalDialog(dialog, { name: "Labels and milestones" }));
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    fireEvent.click(within(dialog).getByRole("button", { name: "Add label" }));
    const names = within(dialog).getAllByRole("textbox", { name: "Label name" });
    fireEvent.change(names[2], { target: { value: "UX" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(api.put).toHaveBeenCalledWith("/tasks/lists/1/labels", {
        labels: [
          { id: "bug", name: "Bug", color: "red" },
          { id: "docs", name: "Docs", color: "blue" },
          { name: "UX", color: expect.any(String) },
        ],
      }),
    );
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/tasks/lists/1/milestones", { milestones: expect.any(Array) }));
  });

  it("hides the editor and the release from a member of a shared board", async () => {
    const shared = { account: "main" as const, room_id: "!r:example.com", user_id: "@me:example.com", role: "member" as const, members: 2, notices: true, can_manage: false, can_invite: false, can_set_roles: false, newer_format: false, pending: 0, loaded: true };
    api.get.mockClear();
    setup(board({ kind: "matrix", shared }), list({ kind: "matrix", shared }));
    await screen.findByTestId("task-board");
    expect(screen.queryByTestId("board-edit-marks")).toBeNull();
    // Nothing for a member to set: no settings button at all.
    expect(screen.queryByRole("button", { name: "Board settings" })).toBeNull();
    expect(screen.queryByTestId("board-release")).toBeNull();
    expect(screen.getByTestId("board-filter-label")).toBeTruthy();
  });

  it("sets a task's labels and milestone in its panel", async () => {
    setup();
    act(() => useUiStore.setState({ taskListId: 1, taskId: "b", viewMode: "tasks" }));
    const chip = await screen.findByTestId("task-labels");
    expect(screen.getByTestId("task-number").textContent).toBe("#2");
    expect(within(chip).getAllByTestId("task-label").map((l) => l.textContent)).toEqual(["Docs"]);
    fireEvent.click(chip);
    const panel = await screen.findByTestId("task-marks");
    fireEvent.click(within(panel).getByRole("option", { name: "Bug" }));
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/b", { labels_add: ["bug"] }));
    fireEvent.keyDown(within(panel).getByRole("combobox"), { key: "Escape" });
    // No milestone yet: under + Add.
    const detail = screen.getByTestId("task-detail");
    fireEvent.click(within(detail).getByTestId("task-add-property"));
    fireEvent.click(await screen.findByTestId("task-add-milestone"));
    const picker = await screen.findByTestId("task-milestone-picker");
    fireEvent.click(within(picker).getByRole("option", { name: /^1\.4/ }));
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/b", { milestone: "m14" }));
  });
});

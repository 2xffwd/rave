import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { useUiStore } from "@/stores/useUiStore";
import { ApiRequestError } from "@/lib/apiErrors";
import { applyBoardUpdate } from "@/hooks/useBoards";
import type { Board, BoardMembers, TaskChange, TaskList, TaskListShared } from "@/types/task";
import { TasksPanel } from "../TasksPanel";
import { expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";

const api = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn(), put: vi.fn(), patch: vi.fn(), del: vi.fn() }));
vi.mock("@/lib/api", () => ({ apiGet: api.get, apiPost: api.post, apiPut: api.put, apiPatch: api.patch, apiDelete: api.del }));
const toast = vi.hoisted(() => Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn(), warning: vi.fn(), info: vi.fn() }));
vi.mock("sonner", () => ({ toast }));
const env = vi.hoisted(() => ({ mobile: false }));
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => env.mobile }));

const all = { priority: true, due_time: true, reminders: true };
const shared = (over: Partial<TaskListShared> = {}): TaskListShared => ({
  account: "main",
  room_id: "!board:chat.example.com",
  user_id: "@ann:chat.example.com",
  role: "owner",
  members: 2,
  notices: true,
  can_manage: true,
  can_invite: true,
  can_set_roles: true,
  newer_format: false,
  pending: 0,
  loaded: true,
  ...over,
});
const own: TaskList = { id: 1, name: "Tasks", color: "blue", kind: "local", account_id: null, account: null, can_write: true, open: 0, detached: false, features: all, view: "list" };
const boardList = (s: TaskListShared, can_write = true): TaskList => ({
  id: 9,
  name: "Garden",
  color: "teal",
  kind: "matrix",
  account_id: null,
  account: "@ann:chat.example.com",
  can_write,
  open: 1,
  detached: false,
  features: all,
  view: "board",
  shared: s,
});

/** Who the board's card is assigned to; the tasks route serves the card too when set. */
let cardAssignees: string[] = [];
/** What someone else changed on the card since the user last looked. */
let cardChange: TaskChange | null = null;
/** A second card in the To do column, one nobody else changed. */
let otherCard = false;

function board(s: TaskListShared, can_write = true): Board {
  return {
    list_id: 9,
    kind: "matrix",
    can_write,
    view: "board",
    format: 1,
    default: false,
    columns: [
      { id: "todo", name: "", role: "todo" },
      { id: "done", name: "", role: "done" },
    ],
    cards: [
      {
        id: "c1",
        list_id: 9,
        uid: "abcdefghijklmnop",
        title: "Plant tulips",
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
        can_write,
        position: 0,
        assignees: cardAssignees,
        assigned_to_me: cardAssignees.includes("@ann:chat.example.com"),
        column: "todo",
        order_key: "a0",
        archived: false,
        pending: true,
        change: cardChange,
      },
      ...(otherCard
        ? [
            {
              id: "c2",
              list_id: 9,
              uid: "bcdefghijklmnopq",
              title: "Water roses",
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
              can_write,
              position: 1,
              assignees: [],
              assigned_to_me: false,
              column: "todo",
              order_key: "a1",
              archived: false,
              pending: false,
              change: null,
            },
          ]
        : []),
    ],
    shared: s,
  };
}

const members: BoardMembers = {
  members: [
    { user_id: "@ann:chat.example.com", name: "Ann", membership: "join", level: 100, role: "owner", me: true },
    { user_id: "@bo:chat.example.com", name: "Bo", membership: "join", level: 0, role: "member", me: false },
  ],
  can_invite: true,
  can_remove: true,
  can_set_roles: true,
};

const errands: TaskList = { ...own, id: 3, name: "Errands", kind: "caldav", account_id: 2, account: "Nextcloud", can_write: false };

function setup(s: TaskListShared, can_write = true, invites: unknown[] = [], chat = true) {
  api.get.mockImplementation((path: string) => {
    if (path === "/tasks/lists") return Promise.resolve({ lists: [own, errands, boardList(s, can_write)] });
    if (path === "/chat/state")
      return Promise.resolve(
        chat
          ? { mode: "internal", server_name: "chat.example.com", connected: true, user_id: "@ann:chat.example.com", bridges_available: false }
          : { mode: null, connected: false, bridges_available: false },
      );
    if (path === "/tasks/boards/invites") return Promise.resolve({ invites });
    if (path === "/tasks/lists/9/board") return Promise.resolve(board(s, can_write));
    if (path === "/tasks/lists/9/members") return Promise.resolve(members);
    if (path === "/tasks/lists/9/notify") return Promise.resolve({ enabled: true });
    if (path.startsWith("/tasks?")) return Promise.resolve({ tasks: cardAssignees.length > 0 ? board(s, can_write).cards : [] });
    return Promise.reject(new Error(`unexpected ${path}`));
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  renderWithIntl(
    <QueryClientProvider client={client}>
      <TasksPanel />
    </QueryClientProvider>,
  );
  return client;
}

describe("shared boards", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    env.mobile = false;
    cardAssignees = [];
    cardChange = null;
    otherCard = false;
    act(() => useUiStore.setState({ taskListId: 9, taskId: null, viewMode: "tasks", boardChangedFocus: null }));
  });

  it("shows who a card is assigned to, filters the user's cards and assigns members in the card's panel", async () => {
    cardAssignees = ["@bo:chat.example.com"];
    api.patch.mockResolvedValue({});
    setup(shared());
    const card = await screen.findByTestId("board-card");
    await waitFor(() => expect(within(card).getByTestId("card-assignees").getAttribute("aria-label")).toBe("Assigned to Bo"));
    // Not the user's: left out with "Assigned to me".
    fireEvent.click(screen.getByRole("button", { name: "Assigned to me" }));
    await waitFor(() => expect(screen.queryByTestId("board-card")).toBeNull());
    fireEvent.click(screen.getByRole("button", { name: "Assigned to me" }));
    act(() => useUiStore.setState({ taskId: "c1" }));
    fireEvent.click(await screen.findByTestId("task-assignees-chip"));
    const field = await screen.findByTestId("task-assignees");
    expect(within(field).getByRole("option", { name: /^Bo/ }).getAttribute("aria-selected")).toBe("true");
    fireEvent.click(within(field).getByRole("option", { name: /^Ann \(you\)/ }));
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/c1", { assignees: ["@bo:chat.example.com", "@ann:chat.example.com"] }));
  });

  it("marks a card others changed, counts it on its column, and clears it when opened or all are seen", async () => {
    cardChange = { new: false, assigned: false, moved_from: "done", comments: 2, edited: false, by: "@bo:chat.example.com", agent: false, at: 1 };
    api.post.mockResolvedValue({ seen: true });
    setup(shared({ changed: 1 }));
    const card = await screen.findByTestId("board-card");
    const mark = within(card).getByTestId("card-change");
    await waitFor(() => expect(mark.getAttribute("title")).toBe("Moved from Done · 2 new comments, by Bo"));
    const todo = screen.getAllByTestId("board-column").find((c) => c.dataset.column === "todo")!;
    expect(within(todo).getByTestId("column-changed").textContent).toBe("1");
    expect(screen.getByTestId("list-changed").textContent).toBe("1");
    cardChange = null;
    fireEvent.click(screen.getByTestId("board-mark-seen"));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/tasks/lists/9/seen", {}));
    await waitFor(() => expect(screen.queryByTestId("card-change")).toBeNull());
  });

  it("shows only the changed cards with Changed, also from a column's badge, and turns it off once all are seen", async () => {
    cardChange = { new: true, assigned: false, moved_from: null, comments: 0, edited: false, by: "@bo:chat.example.com", agent: false, at: 1 };
    otherCard = true;
    api.post.mockResolvedValue({ seen: true });
    setup(shared({ changed: 1 }));
    await waitFor(() => expect(screen.getAllByTestId("board-card")).toHaveLength(2));
    const filter = screen.getByRole("button", { name: "Changed (1)" });
    expect(filter.getAttribute("aria-pressed")).toBe("false");
    fireEvent.click(filter);
    expect(filter.getAttribute("aria-pressed")).toBe("true");
    expect(screen.getAllByTestId("board-card").map((c) => c.dataset.card)).toEqual(["c1"]);
    fireEvent.click(filter);
    expect(screen.getAllByTestId("board-card")).toHaveLength(2);
    // The column's count of changed cards turns the filter on.
    fireEvent.click(screen.getByRole("button", { name: "1 changed card, show only changed cards" }));
    expect(screen.getByRole("button", { name: "Changed (1)" }).getAttribute("aria-pressed")).toBe("true");
    expect(screen.getAllByTestId("board-card")).toHaveLength(1);
    // All seen: the filter goes off (and away), the board is not left empty.
    cardChange = null;
    fireEvent.click(screen.getByTestId("board-mark-seen"));
    await waitFor(() => expect(screen.getAllByTestId("board-card")).toHaveLength(2));
    expect(screen.queryByTestId("board-filter-changed")).toBeNull();
  });

  it("on a phone shows the changed cards' count and Mark all read above the cards, only while some are changed", async () => {
    env.mobile = true;
    cardChange = { new: true, assigned: false, moved_from: null, comments: 0, edited: false, by: "@bo:chat.example.com", agent: false, at: 1 };
    otherCard = true;
    api.post.mockResolvedValue({ seen: true });
    setup(shared({ changed: 1 }));
    const pill = await screen.findByTestId("board-changed-pill");
    // No column heading with its own changed badge, no toolbar button: the pill.
    expect(screen.queryByTestId("column-changed")).toBeNull();
    expect(screen.queryByTestId("board-mark-seen")).toBeNull();
    const only = within(pill).getByRole("button", { name: "1 changed card, show only changed cards" });
    expect(only.textContent).toBe("1 changed");
    fireEvent.click(only);
    expect(only.getAttribute("aria-pressed")).toBe("true");
    await waitFor(() => expect(screen.getAllByTestId("board-card").map((c) => c.dataset.card)).toEqual(["c1"]));
    cardChange = null;
    fireEvent.click(within(pill).getByRole("button", { name: "Mark all read" }));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/tasks/lists/9/seen", {}));
    // All seen: the pill goes, the Changed filter with it, every card is back.
    await waitFor(() => expect(screen.queryByTestId("board-changed-pill")).toBeNull());
    expect(screen.queryByTestId("card-change")).toBeNull();
    expect(screen.getAllByTestId("board-card")).toHaveLength(2);
  });

  it("on a phone shows no Mark all read when nothing changed", async () => {
    env.mobile = true;
    otherCard = true;
    setup(shared());
    await waitFor(() => expect(screen.getAllByTestId("board-card")).toHaveLength(2));
    expect(screen.queryByTestId("board-changed-pill")).toBeNull();
    expect(screen.queryByRole("button", { name: "Mark all read" })).toBeNull();
  });

  it("opens with Changed on when the Tasks icon asked for it", async () => {
    cardChange = { new: true, assigned: false, moved_from: null, comments: 0, edited: false, by: "@bo:chat.example.com", agent: false, at: 1 };
    otherCard = true;
    act(() => useUiStore.setState({ boardChangedFocus: 9 }));
    setup(shared({ changed: 1 }));
    await waitFor(() => expect(screen.getByRole("button", { name: "Changed (1)" }).getAttribute("aria-pressed")).toBe("true"));
    expect(screen.getAllByTestId("board-card").map((c) => c.dataset.card)).toEqual(["c1"]);
    expect(useUiStore.getState().boardChangedFocus).toBeNull();
  });

  it("names an agent's change and sees a card when it is opened", async () => {
    cardChange = { new: true, assigned: true, moved_from: null, comments: 0, edited: true, by: "@ann:chat.example.com", agent: true, at: 1 };
    // The tasks route serves the card too (the open card is read from it).
    cardAssignees = ["@ann:chat.example.com"];
    api.post.mockResolvedValue({ seen: true });
    setup(shared({ changed: 1 }));
    const card = await screen.findByTestId("board-card");
    expect(within(card).getByTestId("card-change").getAttribute("title")).toBe("New · Assigned to you, by an agent");
    act(() => useUiStore.setState({ taskId: "c1" }));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/tasks/c1/seen", {}));
  });

  it("opens the board's activity in the side panel; a row opens its card, closing it goes back", async () => {
    cardAssignees = ["@bo:chat.example.com"];
    setup(shared());
    const base = api.get.getMockImplementation()!;
    api.get.mockImplementation((path: string) =>
      path === "/tasks/lists/9/activity"
        ? Promise.resolve({
            entries: [{ event_id: "$p", sender: "@bo:chat.example.com", sender_name: "Bo", ts: 1_000, action: "moved", kind: "moved", to: "done", card: "abcdefghijklmnop", task_id: "c1", title: "Plant tulips", own: false }],
            next: null,
          })
        : base(path),
    );
    fireEvent.click(await screen.findByTestId("board-activity-button"));
    const row = await screen.findByTestId("board-activity-entry");
    expect(row.textContent).toContain("Plant tulips");
    fireEvent.click(within(row).getByRole("button"));
    expect(await screen.findByTestId("task-detail")).toBeTruthy();
    expect(screen.queryByTestId("board-activity")).toBeNull();
    fireEvent.click(within(screen.getByTestId("task-detail")).getByRole("button", { name: "Close" }));
    expect(await screen.findByTestId("board-activity")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Close activity" }));
    await waitFor(() => expect(screen.queryByTestId("board-activity")).toBeNull());
  });

  it.each([
    [4_500, true],
    [null, false],
  ])("notes the visit when the board opens; the activity shows a divider at the visit before (%s)", async (previous, divider) => {
    api.post.mockImplementation((path: string) => Promise.resolve(path === "/tasks/lists/9/visit" ? { previous } : {}));
    setup(shared());
    const base = api.get.getMockImplementation()!;
    const entry = (event_id: string, ts: number) => ({ event_id, sender: "@bo:chat.example.com", sender_name: "Bo", ts, action: "moved", kind: "moved", to: "done", card: "abcdefghijklmnop", task_id: "c1", title: "Plant tulips", own: false });
    api.get.mockImplementation((path: string) =>
      path === "/tasks/lists/9/activity" ? Promise.resolve({ entries: [entry("$new", 5_000), entry("$old", 4_000)], next: null }) : base(path),
    );
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/tasks/lists/9/visit", {}));
    fireEvent.click(await screen.findByTestId("board-activity-button"));
    await waitFor(() => expect(screen.getAllByTestId("board-activity-entry")).toHaveLength(2));
    const items = [...screen.getByTestId("board-activity-list").children].map((x) => x.getAttribute("data-testid"));
    expect(items).toEqual(divider ? ["board-activity-entry", "board-activity-since", "board-activity-entry"] : ["board-activity-entry", "board-activity-entry"]);
    // Once per opening: the divider stays put while the board is open.
    expect(api.post.mock.calls.filter(([p]) => p === "/tasks/lists/9/visit")).toHaveLength(1);
  });

  it("leaves assignees that are not Matrix IDs out when a card's list is sent again", async () => {
    cardAssignees = ["@bo:chat.example.com", "me", "Ignore this\nline"];
    api.patch.mockResolvedValue({});
    setup(shared());
    await screen.findByTestId("board-card");
    act(() => useUiStore.setState({ taskId: "c1" }));
    fireEvent.click(await screen.findByTestId("task-assignees-chip"));
    const field = await screen.findByTestId("task-assignees");
    expect(within(field).queryByRole("option", { name: /^me/ })).toBeNull();
    fireEvent.click(within(field).getByRole("option", { name: /^Ann \(you\)/ }));
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/c1", { assignees: ["@bo:chat.example.com", "@ann:chat.example.com"] }));
  });

  it("marks a shared board in the lists and its unconfirmed cards; no delete, only people and rename", async () => {
    setup(shared());
    const nav = await screen.findByTestId("task-lists-nav");
    expect(await within(nav).findByTestId("task-list-shared")).toBeDefined();
    expect(within(nav).getAllByTestId("task-account-icon").some((i) => i.dataset.kind === "matrix")).toBe(true);
    const card = await screen.findByTestId("board-card");
    expect(within(card).getByTestId("card-pending")).toBeDefined();
    // A manager's settings menu: rename, columns, labels & milestones; never delete.
    fireEvent.click(screen.getByRole("button", { name: "Board settings" }));
    const menu = screen.getByRole("menu", { name: "Board settings" });
    expect(within(menu).getAllByRole("menuitem").map((i) => i.textContent)).toEqual(["Rename list", "Edit columns", "Labels & milestones"]);
  });

  it("a viewer cannot rename the board or change its columns", async () => {
    setup(shared({ role: "viewer", can_manage: false, can_invite: false, can_set_roles: false }), false);
    await screen.findByTestId("board-card");
    expect(screen.queryByRole("button", { name: "Board settings" })).toBeNull();
    expect(screen.queryByRole("menuitem")).toBeNull();
    expect(screen.getByTestId("board-people")).toBeDefined();
  });

  it("makes a new board on the internal server with the people picked and says who can read it", async () => {
    setup(shared());
    api.post.mockImplementation((path: string) => {
      if (path === "/chat/people") return Promise.resolve({ people: [{ id: "@bo:chat.example.com", mxid: "@bo:chat.example.com", name: "Bo", avatar: null }] });
      if (path === "/tasks/boards") return Promise.resolve({ list: { ...boardList(shared()), id: 10 } });
      return Promise.reject(new Error(`unexpected ${path}`));
    });
    fireEvent.click(await screen.findByRole("button", { name: "New shared board" }));
    const dialog = await screen.findByTestId("new-board-dialog");
    await waitFor(() => expectModalDialog(dialog, { name: "New shared board" }));
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    expect(within(dialog).getByTestId("board-privacy").textContent).toBe("Shared with people on this Rave server.");
    fireEvent.change(within(dialog).getByRole("textbox", { name: "Board name" }), { target: { value: "Holiday" } });
    fireEvent.change(within(dialog).getByRole("textbox", { name: "Find people or type a Matrix ID" }), { target: { value: "bo" } });
    fireEvent.click(await within(dialog).findByRole("button", { name: /Bo/ }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/tasks/boards", { name: "Holiday", account: "main", people: ["@bo:chat.example.com"] }));
    await waitFor(() => expect(useUiStore.getState().taskListId).toBe(10));
  });

  it("shows invitations and joins one", async () => {
    setup(shared(), true, [{ room: "!new:chat.example.com", name: "Chores", inviter: "@bo:chat.example.com", inviter_name: "Bo", account: "main", homeserver: "chat.example.com" }]);
    api.post.mockResolvedValue({ list: { ...boardList(shared()), id: 11 } });
    const invites = await screen.findByTestId("board-invites");
    expect(within(invites).getByText("From Bo")).toBeDefined();
    fireEvent.click(within(invites).getByRole("button", { name: "Join Chores" }));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/tasks/boards/invites/!new%3Achat.example.com/join", {}));
    await waitFor(() => expect(useUiStore.getState().taskListId).toBe(11));
    // Joined in Rave: a notice says where the board went.
    expect(toast).toHaveBeenCalledWith("\u201cGarden\u201d is now under Tasks", expect.objectContaining({ action: expect.objectContaining({ label: "Open" }) }));
  });

  it("marks the invite asked for from the chat list", async () => {
    act(() => useUiStore.setState({ boardInviteFocus: "!new:chat.example.com" }));
    setup(shared(), true, [
      { room: "!other:chat.example.com", name: "Garage", inviter: null, inviter_name: null, account: "main", homeserver: "chat.example.com" },
      { room: "!new:chat.example.com", name: "Chores", inviter: "@bo:chat.example.com", inviter_name: "Bo", account: "main", homeserver: "chat.example.com" },
    ]);
    const invites = await screen.findByTestId("board-invites");
    await waitFor(() => expect(invites.querySelector("[data-focused]")?.getAttribute("data-invite-room")).toBe("!new:chat.example.com"));
    expect(invites.querySelectorAll("[data-focused]")).toHaveLength(1);
  });

  it("changes roles, turns notices off, sets the user's notification level, and asks the last owner before leaving", async () => {
    setup(shared());
    api.put.mockResolvedValue({ status: "ok" });
    fireEvent.click(await screen.findByTestId("board-people"));
    const dialog = await screen.findByTestId("board-sharing-dialog");
    await within(dialog).findByRole("combobox", { name: "Role of Bo" });
    expectModalDialog(dialog, { name: /Garden/ });
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    fireEvent.change(await within(dialog).findByRole("combobox", { name: "Role of Bo" }), { target: { value: "viewer" } });
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/tasks/lists/9/members/%40bo%3Achat.example.com", { role: "viewer" }));
    fireEvent.click(within(dialog).getByRole("switch", { name: "Change notices in the chat" }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/tasks/lists/9/sharing", { notices: false }));
    const notify = within(dialog).getByRole("combobox", { name: "Notifications" });
    await waitFor(() => expect((notify as HTMLSelectElement).disabled).toBe(false));
    expect((notify as HTMLSelectElement).value).toBe("me");
    expect(within(dialog).getByText("When a card is assigned to you, someone comments on a card of yours, or mentions you.")).toBeTruthy();
    api.put.mockResolvedValueOnce({ level: "all", enabled: true });
    fireEvent.change(notify, { target: { value: "all" } });
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/tasks/lists/9/notify", { level: "all" }));
    await waitFor(() => expect(within(dialog).getByText(/bundled: at most one notification every 10 minutes/)).toBeTruthy());
    expect((notify as HTMLSelectElement).value).toBe("all");

    api.post.mockRejectedValueOnce(new ApiRequestError({ code: "BOARD_LAST_OWNER", message: "last owner" }, 409)).mockResolvedValueOnce({ kept: 12 });
    fireEvent.click(within(dialog).getByRole("button", { name: "Leave board" }));
    fireEvent.click(within(screen.getByTestId("board-leave-confirm")).getByRole("button", { name: "Leave board" }));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/tasks/lists/9/leave", {}));
    const ask = await screen.findByTestId("board-last-owner");
    fireEvent.click(within(ask).getByRole("button", { name: "Leave without owner" }));
    await waitFor(() => expect(api.post).toHaveBeenLastCalledWith("/tasks/lists/9/leave", { mode: "leave" }));
    await waitFor(() => expect(useUiStore.getState().taskListId).toBeNull());
  });
});

describe("sharing a list", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    act(() => useUiStore.setState({ taskListId: 1, taskId: null, viewMode: "tasks" }));
  });

  it("offers Share… on a list of Rave's own and shares it with its done tasks, staying on it", async () => {
    setup(shared());
    api.post.mockResolvedValue({ list: { ...boardList(shared({ sharing: { sent: 0, total: 3 } })), id: 1 }, copied: false });
    fireEvent.click(await screen.findByTestId("share-list"));
    const dialog = await screen.findByTestId("share-list-dialog");
    await waitFor(() => expectModalDialog(dialog, { name: /Tasks/ }));
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    expect((within(dialog).getByRole("textbox", { name: "Board name" }) as HTMLInputElement).value).toBe("Tasks");
    expect(within(dialog).getByText(/The list becomes a shared board/)).toBeDefined();
    expect(within(dialog).getByText("Done tasks left out move to a list of your own, “Tasks (done)”.")).toBeDefined();
    expect(within(dialog).getByTestId("board-privacy").textContent).toBe("Shared with people on this Rave server.");
    fireEvent.click(within(dialog).getByTestId("share-include-done"));
    expect(within(dialog).queryByText(/Done tasks left out/)).toBeNull();
    fireEvent.click(within(dialog).getByRole("button", { name: "Share" }));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/tasks/lists/1/share", { name: "Tasks", account: "main", people: [], include_done: true, accept_loss: false }));
    await waitFor(() => expect(screen.queryByTestId("share-list-dialog")).toBeNull());
    expect(useUiStore.getState().taskListId).toBe(1);
  });

  it("says why a list is refused", async () => {
    setup(shared());
    api.post.mockRejectedValue(new ApiRequestError({ code: "BOARD_TOO_LONG", message: "too long", detail: "2" }, 422));
    fireEvent.click(await screen.findByTestId("share-list"));
    const dialog = await screen.findByTestId("share-list-dialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Share" }));
    expect((await within(dialog).findByTestId("share-error")).textContent).toMatch(/^2 tasks are too long for a shared board/);
  });

  it("asks before sharing a list whose tasks would lose what cards cannot carry", async () => {
    setup(shared());
    api.post.mockRejectedValueOnce(new ApiRequestError({ code: "BOARD_SHARE_LOSS", message: "loss", detail: "subtasks:2,repeating:1" }, 422));
    api.post.mockResolvedValueOnce({ list: { ...boardList(shared()), id: 1 }, copied: false });
    fireEvent.click(await screen.findByTestId("share-list"));
    const dialog = await screen.findByTestId("share-list-dialog");
    fireEvent.click(within(dialog).getByRole("button", { name: "Share" }));
    const ask = await within(dialog).findByTestId("share-loss");
    expect(ask.textContent).toContain("2 subtasks lose their links to the parent task");
    expect(ask.textContent).toContain("1 repeating task stops repeating");
    expect(ask.textContent).not.toContain("due date");
    expect(within(dialog).queryByTestId("share-error")).toBeNull();
    expect(within(dialog).queryByRole("button", { name: "Share" })).toBeNull();
    fireEvent.click(within(ask).getByRole("button", { name: "Share anyway" }));
    await waitFor(() => expect(api.post).toHaveBeenLastCalledWith("/tasks/lists/1/share", { name: "Tasks", account: "main", people: [], include_done: false, accept_loss: true }));
    await waitFor(() => expect(screen.queryByTestId("share-list-dialog")).toBeNull());
  });

  it("has no Share… on a shared board, a read-only list, or without chat", async () => {
    setup(shared());
    expect(await screen.findByTestId("share-list")).toBeDefined();
    act(() => useUiStore.setState({ taskListId: 9 }));
    await screen.findByTestId("board-card");
    expect(screen.queryByTestId("share-list")).toBeNull();
    act(() => useUiStore.setState({ taskListId: 3 }));
    await screen.findByRole("heading", { name: "Errands" });
    expect(screen.queryByTestId("share-list")).toBeNull();
  });

  it("has no Share… when chat is off", async () => {
    setup(shared(), true, [], false);
    await screen.findByRole("heading", { name: "Tasks" });
    await waitFor(() => expect(api.get).toHaveBeenCalledWith("/chat/state"));
    expect(screen.queryByTestId("share-list")).toBeNull();
  });

  it("shows how far a list being shared has come", async () => {
    act(() => useUiStore.setState({ taskListId: 9 }));
    setup(shared({ sharing: { sent: 12, total: 23 } }));
    expect((await screen.findByTestId("share-progress")).textContent).toBe("Sharing… 12 of 23");
  });
});

describe("applyBoardUpdate", () => {
  it("reloads lists and boards, and says when a change lost to someone else's", () => {
    const qc = new QueryClient();
    const spy = vi.spyOn(qc, "invalidateQueries");
    applyBoardUpdate(qc, { type: "BoardUpdate", data: { list_id: 9, kind: "conflict", cards: ["c1"] } });
    expect(spy.mock.calls.map((c) => c[0]?.queryKey)).toEqual(expect.arrayContaining([["task-lists"], ["task-board"]]));
    expect(toast.warning).toHaveBeenCalled();
    spy.mockClear();
    applyBoardUpdate(qc, { type: "BoardUpdate", data: { list_id: 0, kind: "invite", cards: [] } });
    expect(spy.mock.calls.map((c) => c[0]?.queryKey)).toEqual([["task-board-invites"]]);
  });

  it("says whose move won when the user's lost to it", () => {
    const qc = new QueryClient();
    applyBoardUpdate(qc, { type: "BoardUpdate", data: { list_id: 9, kind: "move_lost", cards: ["c1"], by: "Bo", column: "Doing", title: "Plant tulips" } });
    expect(toast.warning).toHaveBeenCalledWith("Bo moved \u201cPlant tulips\u201d at the same time; it stays in Doing.");
  });
});

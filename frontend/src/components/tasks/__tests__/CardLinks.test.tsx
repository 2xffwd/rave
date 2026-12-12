import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { answerConfirm } from "@/test/confirm";
import { useUiStore } from "@/stores/useUiStore";
import type { Board, BoardCard, Task, TaskList } from "@/types/task";
import { TasksPanel } from "../TasksPanel";
import { openBlockers, parseCardNumber } from "../CardLinks";
import { patchedTask } from "@/hooks/useTasks";

const api = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn(), put: vi.fn(), patch: vi.fn(), del: vi.fn() }));
vi.mock("@/lib/api", () => ({ apiGet: api.get, apiPost: api.post, apiPut: api.put, apiPatch: api.patch, apiDelete: api.del }));
vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn(), warning: vi.fn() }) }));
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => false }));

const all = { priority: true, due_time: true, reminders: true };

function list(): TaskList {
  return { id: 1, name: "Project", color: "blue", kind: "local", account_id: null, account: null, can_write: true, open: 3, detached: false, features: all, view: "board" };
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

function board(): Board {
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
    labels: [],
    milestones: [],
    cards: [
      card({ id: "a", number: 1, title: "Fix login", links: [{ type: "blocks", card: 2, id: "b", title: "Ship it", done: false }] }),
      card({ id: "b", number: 2, title: "Ship it", blocked: true, links: [{ type: "blocked_by", card: 1, id: "a", title: "Fix login", done: false }] }),
      card({ id: "c", number: 3, title: "Write guide" }),
    ],
  };
}

let server: Board;

function setup() {
  server = board();
  api.get.mockImplementation((path: string) => {
    if (path === "/tasks/lists") return Promise.resolve({ lists: [list()] });
    if (path === "/tasks/lists/1/board") return Promise.resolve(server);
    if (path.startsWith("/tasks?")) return Promise.resolve({ tasks: server.cards as Task[] });
    return Promise.reject(new Error(`unexpected ${path}`));
  });
  api.put.mockImplementation(() => Promise.resolve(server));
  api.patch.mockImplementation((path: string, body: Record<string, unknown>) => {
    const id = decodeURIComponent(path.split("/")[2]);
    return Promise.resolve({ ...server.cards.find((c) => c.id === id)!, ...body });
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

describe("links between cards", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    act(() => useUiStore.setState({ taskListId: 1, taskId: null, viewMode: "tasks" }));
  });

  it("reads card numbers and builds the full set of links", () => {
    expect([parseCardNumber("12"), parseCardNumber("#12"), parseCardNumber(" # 7 "), parseCardNumber("0"), parseCardNumber("x"), parseCardNumber("#1.5")]).toEqual([12, 12, 7, null, null, null]);
    const t = { links: [{ type: "blocked_by" as const, card: 1, id: "a", title: "A", done: true }, { type: "related" as const, card: 3, id: "c", title: "C", done: false }] };
    // A change shown before the server answers: removed links go at once, others stay.
    const task = { ...t, labels: ["bug", "ui"] } as unknown as Task;
    expect(patchedTask(task, { links_remove: [{ type: "related", card: 3 }] }).links?.map((l) => l.card)).toEqual([1]);
    expect(patchedTask(task, { links_add: [{ type: "blocks", card: 4 }] }).links).toHaveLength(2);
    expect(patchedTask(task, { labels_add: ["docs", "ui"], labels_remove: ["bug"] }).labels).toEqual(["ui", "docs"]);
    expect(openBlockers(t)).toEqual([]);
  });

  it("marks a blocked card and asks before it is moved to Done", async () => {
    setup();
    await screen.findByTestId("task-board");
    expect(within(cardEl("Ship it")).getByTestId("card-blocked").getAttribute("title")).toBe("Blocked by #1");
    expect(within(cardEl("Fix login")).queryByTestId("card-blocked")).toBeNull();
    const open = (title: string) => within(cardEl(title)).getAllByRole("button")[0];

    fireEvent.keyDown(open("Ship it"), { key: "]" });
    expect(await answerConfirm("Cancel")).toContain("#1 Fix login");
    expect(api.put).not.toHaveBeenCalled();

    fireEvent.keyDown(open("Ship it"), { key: "]" });
    await answerConfirm("Move anyway");
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/tasks/b/place", expect.objectContaining({ column: "done" })));

    // A card that is not blocked moves without a question.
    fireEvent.keyDown(open("Write guide"), { key: "]" });
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/tasks/c/place", expect.objectContaining({ column: "done" })));
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });

  it("shows, opens, adds and removes links in the task's panel", async () => {
    setup();
    act(() => useUiStore.setState({ taskListId: 1, taskId: "b", viewMode: "tasks" }));
    // A chip per link ("blocked by #1"), opening the links in a popover.
    const chips = await screen.findByTestId("task-link-chips");
    expect(chips.textContent).toContain("blocked by #1");
    fireEvent.click(chips);
    const panel = await screen.findByTestId("task-links");
    const blockedBy = within(panel).getByTestId("task-links-blocked_by");
    expect(blockedBy.textContent).toContain("#1");
    expect(blockedBy.textContent).toContain("Fix login");

    // Add: the number is checked against the board's cards first.
    fireEvent.change(within(panel).getByRole("combobox", { name: "Link type" }), { target: { value: "related" } });
    const number = within(panel).getByRole("combobox", { name: "Card number" });
    fireEvent.change(number, { target: { value: "#9" } });
    fireEvent.click(within(panel).getByRole("button", { name: "Add link" }));
    expect(within(panel).getByRole("alert").textContent).toBe("There is no card #9 on this board.");
    fireEvent.change(number, { target: { value: "2" } });
    fireEvent.keyDown(number, { key: "Enter" });
    expect(within(panel).getByRole("alert").textContent).toBe("A card cannot be linked to itself.");
    fireEvent.change(number, { target: { value: "#3" } });
    fireEvent.keyDown(number, { key: "Enter" });
    // Sent as a change: a link someone else made meanwhile stays.
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/b", { links_add: [{ type: "related", card: 3 }] }));

    // Remove, then jump to the linked card.
    fireEvent.click(within(panel).getByRole("button", { name: "Remove link to #1" }));
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/b", { links_remove: [{ type: "blocked_by", card: 1 }] }));
  });

  it("opens the linked card, and asks before a blocked card is ticked off", async () => {
    setup();
    act(() => useUiStore.setState({ taskListId: 1, taskId: "b", viewMode: "tasks" }));
    const detail = await screen.findByTestId("task-detail");
    // The status button moves it to Done: asked first.
    fireEvent.click(await within(detail).findByRole("button", { name: "Status: To do. Change" }));
    fireEvent.click(await screen.findByRole("menuitemradio", { name: "Done" }));
    expect(await answerConfirm("Cancel")).toContain("Move it to Done anyway?");
    expect(api.put).not.toHaveBeenCalled();
    expect(api.patch).not.toHaveBeenCalled();
    fireEvent.click(within(detail).getByTestId("task-link-chips"));
    const panel = await screen.findByTestId("task-links");
    fireEvent.click(within(panel).getByRole("button", { name: /Fix login/ }));
    await waitFor(() => expect(useUiStore.getState().taskId).toBe("a"));
  });
});

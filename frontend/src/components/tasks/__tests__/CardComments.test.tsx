import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { applyBoardUpdate, showTaskNotify } from "@/hooks/useBoards";
import type { Task, TaskList } from "@/types/task";
import { CardComments } from "../CardComments";

const api = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn(), put: vi.fn(), patch: vi.fn(), del: vi.fn(), form: vi.fn() }));
vi.mock("@/lib/api", () => ({ apiGet: api.get, apiPost: api.post, apiPut: api.put, apiPatch: api.patch, apiDelete: api.del, apiPostFormData: api.form, apiLinkUrl: (p: string) => `/api${p}` }));
const toast = vi.hoisted(() => Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn(), warning: vi.fn(), info: vi.fn() }));
vi.mock("sonner", () => ({ toast }));
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => false }));

const all = { priority: true, due_time: true, reminders: true };
const local: TaskList = { id: 1, name: "Home", color: "blue", kind: "local", account_id: null, account: null, can_write: true, open: 1, detached: false, features: all, view: "list" };
const board: TaskList = {
  ...local,
  id: 9,
  name: "Garden",
  kind: "matrix",
  shared: {
    account: "main",
    room_id: "!board:example.com",
    user_id: "@anna:example.com",
    role: "member",
    members: 2,
    notices: true,
    can_manage: false,
    can_invite: false,
    can_set_roles: false,
    newer_format: false,
    pending: 0,
    loaded: true,
  },
};
const task = (list: TaskList): Task => ({
  id: "t1",
  list_id: list.id,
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
  can_write: true,
  position: 0,
  assignees: [],
  assigned_to_me: false,
});

function render(list: TaskList, refs?: { tasks: Task[]; onOpenTask: (id: string) => void }, composer = true) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  renderWithIntl(
    <QueryClientProvider client={client}>
      <CardComments task={task(list)} list={list} tasks={refs?.tasks} onOpenTask={refs?.onOpenTask} composer={composer} />
    </QueryClientProvider>,
  );
  return client;
}

describe("comments on a task", () => {
  beforeEach(() => vi.clearAllMocks());

  it("keeps a local list's comments in Rave and adds one", async () => {
    api.get.mockImplementation((path: string) => {
      if (path === "/tasks/t1/comments")
        return Promise.resolve({ shared: false, room: null, account: null, thread: null, comments: [{ event_id: "c1", sender: null, sender_name: null, own: true, ts: 1, kind: "message", body: "Bulbs bought", via: null }] });
      return Promise.reject(new Error(`unexpected ${path}`));
    });
    api.post.mockResolvedValue({ comment: {} });
    render(local);
    expect(await screen.findByText("Bulbs bought")).toBeDefined();
    expect(screen.queryByTestId("card-history-toggle")).toBeNull();
    fireEvent.change(screen.getByTestId("card-comment-input"), { target: { value: "Water them" } });
    fireEvent.click(screen.getByRole("button", { name: "Comment" }));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/tasks/t1/comments", { body: "Water them" }));
  });

  it("leaves the composer to the task panel when asked (it keeps one at its bottom)", async () => {
    api.get.mockResolvedValue({ shared: false, room: null, account: null, thread: null, comments: [] });
    render(local, undefined, false);
    expect(await screen.findByText("No comments yet.")).toBeDefined();
    expect(screen.queryByTestId("card-comment-input")).toBeNull();
    expect(screen.queryByTestId("card-activity-toggle")).toBeNull();
  });

  it("links card references (#12) in a plain comment to the card", async () => {
    api.get.mockImplementation((path: string) => {
      if (path === "/tasks/t1/comments")
        return Promise.resolve({ shared: false, room: null, account: null, thread: null, comments: [{ event_id: "c1", sender: null, sender_name: null, own: true, ts: 1, kind: "message", body: "Same as #12, not #99, see https://example.com", via: null }] });
      return Promise.reject(new Error(`unexpected ${path}`));
    });
    const onOpenTask = vi.fn();
    const other: Task = { ...task(local), id: "t12", title: "Buy bulbs", number: 12 };
    render(local, { tasks: [task(local), other], onOpenTask });
    const ref = await screen.findByRole("button", { name: "#12" });
    expect(screen.getByText(/not #99, see/)).toBeDefined();
    expect(screen.getByRole("link", { name: "https://example.com" })).toBeDefined();
    fireEvent.click(ref);
    expect(onOpenTask).toHaveBeenCalledWith("t12");
  });

  it("shows a board card's thread with its files, and its history on request", async () => {
    api.get.mockImplementation((path: string) => {
      if (path === "/tasks/t1/comments")
        return Promise.resolve({
          shared: true,
          room: "!board:example.com",
          account: "main",
          thread: "$root",
          comments: [
            { event_id: "$a", sender: "@bob:example.com", sender_name: "Bob", own: false, ts: 1000, kind: "message", body: "Which colour?", formatted: null, msgtype: "m.text", mentions: [], via: null },
            {
              event_id: "$b",
              sender: "@anna:example.com",
              sender_name: "Anna",
              own: true,
              ts: 3000,
              kind: "media",
              body: "plan.pdf",
              filename: "plan.pdf",
              msgtype: "m.file",
              media: { msgtype: "m.file", mimetype: "application/pdf", size: 2048, mxc: "mxc://example.com/x", encrypted: true, thumbnail: null },
              via: "agent",
            },
          ],
        });
      if (path === "/tasks/t1/history")
        return Promise.resolve({ history: [{ event_id: "$p", sender: "@bob:example.com", sender_name: "Bob", ts: 2000, action: "moved", from: "todo", to: "review", from_name: null, to_name: "Review" }] });
      if (path === "/tasks/lists/9/board") return Promise.resolve({ columns: [{ id: "todo", name: "", role: "todo" }, { id: "review", name: "Review" }] });
      if (path === "/tasks/lists/9/members") return Promise.resolve({ members: [], can_invite: false, can_remove: false, can_set_roles: false });
      return Promise.reject(new Error(`unexpected ${path}`));
    });
    api.del.mockResolvedValue({});
    render(board);
    expect(await screen.findByText("Which colour?")).toBeDefined();
    expect(screen.getByText("Comments are end-to-end encrypted in the board's chat room; other Matrix apps show them as a thread.")).toBeDefined();
    const files = screen.getByTestId("card-files");
    const link = within(files).getByRole("link", { name: "plan.pdf" });
    expect(link.getAttribute("href")).toContain("/chat/rooms/!board%3Aexample.com/media/%24b");
    expect(screen.getByTitle("Written by an AI agent for its user")).toBeDefined();
    // History: collapsed until asked for, then between the comments by time.
    expect(api.get).not.toHaveBeenCalledWith("/tasks/t1/history");
    const toggle = screen.getByTestId("card-activity-toggle");
    expect(within(toggle).getByRole("button", { name: "Comments" }).getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(screen.getByTestId("card-history-toggle"));
    expect(screen.getByTestId("card-history-toggle").getAttribute("aria-pressed")).toBe("true");
    const line = await screen.findByTestId("card-history-entry");
    expect(line.textContent).toContain("Bob moved it to Review");
    const list = screen.getByTestId("card-comment-list");
    const order = Array.from(list.children).map((li) => li.getAttribute("data-testid"));
    expect(order).toEqual(["card-comment", "card-history-entry", "card-comment"]);
    // The user's own comment is deleted as a chat message.
    fireEvent.click(screen.getAllByRole("button", { name: "Delete comment" })[0]);
    await waitFor(() => expect(api.del).toHaveBeenCalledWith("/chat/rooms/!board%3Aexample.com/events/%24b"));
  });

  it("reloads a card's comments when they change and tells the user what concerns them", () => {
    const client = new QueryClient();
    const spy = vi.spyOn(client, "invalidateQueries");
    applyBoardUpdate(client, { type: "BoardUpdate", data: { list_id: 9, kind: "comments", cards: ["t1"] } });
    expect(spy).toHaveBeenCalledWith({ queryKey: ["task-comments", "t1"] });
    expect(spy).toHaveBeenCalledWith({ queryKey: ["task-board"] });
    expect(spy).not.toHaveBeenCalledWith({ queryKey: ["task-lists"] });
    showTaskNotify({ type: "TaskNotify", data: { list_id: 9, task_id: "t1", reason: "mention", by: "Bob", title: "Plant tulips", preview: "@Anna look" } });
    expect(toast).toHaveBeenCalledWith("Bob mentioned you on “Plant tulips”", expect.objectContaining({ description: "@Anna look" }));
  });

  it("tells a bundle of a board's changes in the user's language and opens the board", () => {
    showTaskNotify({
      type: "TaskNotify",
      data: {
        list_id: 9,
        task_id: "",
        reason: "board",
        by: "",
        title: "Garden",
        preview: "in English",
        summary: [
          { name: "Alex", agent: false, changes: [{ change: "moved", count: 3 }, { change: "commented", count: 1, card: "#42" }] },
          { name: "Bob", agent: true, changes: [{ change: "added", count: 1 }] },
        ],
      },
    });
    expect(toast).toHaveBeenCalledWith("Changes on “Garden”", expect.objectContaining({ description: "Alex moved 3 cards, commented on #42; Bob (agent) added a card" }));
    const action = (vi.mocked(toast).mock.calls.at(-1)?.[1] as { action: { onClick: () => void } }).action;
    action.onClick();
    expect(window.location.hash).toBe("#/tasks/9");
  });
});

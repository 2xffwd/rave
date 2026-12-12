import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { useUiStore } from "@/stores/useUiStore";
import type { Task, TaskList } from "@/types/task";
import { TasksPanel } from "../TasksPanel";
import { taskRows } from "../taskUtils";

const api = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn(), put: vi.fn(), patch: vi.fn(), del: vi.fn() }));
vi.mock("@/lib/api", () => ({ apiGet: api.get, apiPost: api.post, apiPut: api.put, apiPatch: api.patch, apiDelete: api.del }));
vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn() }) }));
const env = vi.hoisted(() => ({ mobile: false }));
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => env.mobile }));

const all = { priority: true, due_time: true, reminders: true };
const lists: TaskList[] = [
  { id: 1, name: "Tasks", color: "blue", kind: "local", account_id: null, account: null, can_write: true, open: 2, detached: false, features: all, view: "list" },
  { id: 2, name: "Errands", color: "green", kind: "caldav", account_id: 5, account: "Home server", can_write: true, open: 1, detached: false, features: all, view: "list" },
  {
    id: 3,
    name: "Shopping",
    color: "teal",
    kind: "google",
    account_id: 7,
    account: "user@example.com",
    can_write: true,
    open: 0,
    detached: false,
    features: { priority: false, due_time: false, reminders: false },
    view: "list",
  },
  { id: 4, name: "Shared", color: "red", kind: "caldav", account_id: 5, account: "Home server", can_write: false, open: 0, detached: false, features: all, view: "list" },
  { id: 5, name: "Archive (from Office)", color: "gray", kind: "local", account_id: null, account: null, can_write: true, open: 0, detached: true, features: all, view: "list" },
];

function task(over: Partial<Task>): Task {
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
    ...over,
  };
}

const tasksOf: Record<number, Task[]> = {
  1: [
    task({ id: "a", title: "Write report", due: "2020-01-01", due_all_day: true, priority: 1 }),
    task({ id: "b", title: "Collect figures", parent_id: "a", position: 1 }),
    task({ id: "c", title: "Old thing", notes: "Some stamps left", completed: true, completed_at: "2026-01-01T10:00:00Z" }),
    task({ id: "d", title: "Answer the invoice", mail: { folder: "INBOX", uid: 42, message_id: "<m@example.com>" } }),
  ],
  2: [task({ id: "e", list_id: 2, title: "Buy stamps" }), task({ id: "g", list_id: 2, title: "Pack for the trip", notes: "Bring:\n\n- [x] tent\n- [ ] stove" })],
  3: [task({ id: "f", list_id: 3, title: "Milk", due: "2030-05-01", due_all_day: true })],
  4: [task({ id: "h", list_id: 4, title: "Read the plan", can_write: false, notes: "- [x] **read** [it](https://example.com/plan)\n- [ ] <i>agree</i>" })],
};

/** What the server was sent for each task (patches are kept, so a reload shows them). */
let kept: Record<string, Partial<Task>> = {};
const withKept = (x: Task): Task => ({ ...x, ...kept[x.id] });

function setup() {
  api.patch.mockImplementation((path: string, body: Partial<Task>) => {
    const id = decodeURIComponent(path.split("/")[2]);
    kept[id] = { ...kept[id], ...body };
    const t = Object.values(tasksOf).flat().find((x) => x.id === id) ?? task({ id });
    return Promise.resolve(withKept(t));
  });
  api.get.mockImplementation((path: string) => {
    if (path === "/tasks/lists") return Promise.resolve({ lists });
    const q = /[?&]q=([^&]*)/.exec(path);
    if (q) {
      const words = decodeURIComponent(q[1].replace(/\+/g, " ")).toLowerCase().split(/\s+/);
      const hits = Object.values(tasksOf)
        .flat()
        .filter((x) => words.every((w) => `${x.title}\n${x.notes}`.toLowerCase().includes(w)))
        .sort((a, b) => Number(a.completed) - Number(b.completed));
      return Promise.resolve({ tasks: hits });
    }
    const m = /list_id=(\d+)/.exec(path);
    if (m) return Promise.resolve({ tasks: (tasksOf[Number(m[1])] ?? []).map(withKept) });
    if (path.endsWith("/mail")) return Promise.resolve({ folder: "INBOX", uid: 42 });
    return Promise.reject(new Error(`unexpected ${path}`));
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return renderWithIntl(
    <QueryClientProvider client={client}>
      <TasksPanel />
    </QueryClientProvider>,
  );
}

describe("TasksPanel", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    kept = {};
    env.mobile = false;
    act(() => useUiStore.setState({ taskListId: null, taskId: null, viewMode: "tasks", taskNotesRaw: false }));
  });

  it("shows the lists grouped by account and the first list's tasks, subtasks under their parent", async () => {
    setup();
    const nav = await screen.findByTestId("task-lists-nav");
    expect(within(nav).getByText("In Rave")).toBeDefined();
    expect(within(nav).getByText("Home server")).toBeDefined();
    expect(within(nav).getByText("user@example.com")).toBeDefined();
    const open = await screen.findByTestId("open-tasks");
    const rows = within(open).getAllByTestId("task-row");
    expect(rows.map((r) => r.textContent?.replace(/\s+/g, " "))).toEqual([
      expect.stringContaining("Write report"),
      expect.stringContaining("Collect figures"),
      expect.stringContaining("Answer the invoice"),
    ]);
    expect(rows[1].className).toContain("pl-9");
    // Overdue in red; the done one waits in the folded Completed section.
    expect(within(rows[0]).getByTestId("task-due").className).toContain("destructive");
    expect(screen.queryByText("Old thing")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Completed (1)" }));
    expect(within(screen.getByTestId("completed-tasks")).getByText("Old thing")).toBeDefined();
  });

  it("marks where lists come from: Google's G or a calendar per account, read-only lists with a lock, kept lists", async () => {
    setup();
    const nav = await screen.findByTestId("task-lists-nav");
    const icons = within(nav).getAllByTestId("task-account-icon");
    expect(icons.map((i) => [i.dataset.kind, i.getAttribute("title")])).toEqual([
      ["caldav", "CalDAV: Home server"],
      ["google", "Google Tasks: user@example.com"],
    ]);
    expect(icons[1].querySelector("[data-icon=google]")).not.toBeNull();
    // Rave's own lists have no account icon.
    expect(within(within(nav).getAllByTestId("task-list-group")[0]).queryByTestId("task-account-icon")).toBeNull();
    const shared = within(nav).getByRole("button", { name: /Shared/ });
    expect(within(shared).getByTestId("task-list-read-only").textContent).toBe("read-only");
    expect(within(nav).getAllByTestId("task-list-read-only")).toHaveLength(1);
    const kept = within(nav).getByRole("button", { name: /Archive \(from Office\)/ });
    expect(within(kept).getByTestId("task-list-kept").textContent).toBe("kept");
    expect(within(nav).getAllByTestId("task-list-kept")).toHaveLength(1);
  });

  it("searches all lists by title and notes, open first, each hit with its list; × and Escape clear", async () => {
    setup();
    await screen.findByText("Write report");
    const box = screen.getByLabelText("Search tasks");
    fireEvent.change(box, { target: { value: "STAMPS" } });
    const results = await screen.findByTestId("task-search-results");
    expect(api.get).toHaveBeenCalledWith("/tasks?status=all&q=STAMPS");
    expect(screen.queryByTestId("task-list-view")).toBeNull();
    const rows = within(results).getAllByTestId("task-row");
    expect(rows.map((r) => r.textContent)).toEqual([expect.stringContaining("Buy stamps"), expect.stringContaining("Old thing")]);
    expect(within(rows[0]).getByTestId("task-hit-list").textContent).toBe("Errands");
    expect(within(rows[1]).getByTestId("task-hit-list").textContent).toBe("Tasks");
    expect(within(screen.getByTestId("task-search-done")).getByRole("checkbox", { name: "Mark Old thing as not done" })).toBeDefined();
    expect(within(results).getByText("2 tasks found")).toBeDefined();

    fireEvent.click(screen.getByRole("button", { name: "Clear search" }));
    expect((box as HTMLInputElement).value).toBe("");
    expect(await screen.findByTestId("task-list-view")).toBeDefined();
    expect(document.activeElement).toBe(box);

    fireEvent.change(box, { target: { value: "milk" } });
    expect(await within(await screen.findByTestId("task-search-results")).findByText("Milk")).toBeDefined();
    fireEvent.keyDown(box, { key: "Escape" });
    expect((box as HTMLInputElement).value).toBe("");
    expect(await screen.findByTestId("task-list-view")).toBeDefined();

    fireEvent.change(box, { target: { value: "nothing like this" } });
    expect(await screen.findByText("No tasks found")).toBeDefined();
  });

  it("opens a hit in its list", async () => {
    setup();
    await screen.findByText("Write report");
    fireEvent.change(screen.getByLabelText("Search tasks"), { target: { value: "stamps" } });
    const results = await screen.findByTestId("task-search-results");
    fireEvent.click(within(results).getByRole("button", { name: /Buy stamps/ }));
    const detail = await screen.findByTestId("task-detail");
    expect(within(detail).getByTestId("task-title").textContent).toBe("Buy stamps");
    expect(useUiStore.getState()).toMatchObject({ taskListId: 2, taskId: "e" });
  });

  it("on a phone the hits replace the lists", async () => {
    env.mobile = true;
    setup();
    const nav = await screen.findByTestId("task-lists-nav");
    fireEvent.change(within(nav).getByLabelText("Search tasks"), { target: { value: "milk" } });
    const results = await within(nav).findByTestId("task-search-results");
    expect(within(nav).queryByRole("button", { name: /Errands/ })).toBeNull();
    fireEvent.click(within(results).getByRole("button", { name: /Milk/ }));
    expect(await screen.findByTestId("task-detail")).toBeDefined();
    expect(useUiStore.getState()).toMatchObject({ taskListId: 3, taskId: "f" });
  });

  it("switches lists", async () => {
    setup();
    await screen.findByText("Write report");
    fireEvent.click(within(screen.getByTestId("task-lists-nav")).getByRole("button", { name: /Errands/ }));
    expect(await screen.findByText("Buy stamps")).toBeDefined();
    expect(api.get).toHaveBeenCalledWith("/tasks?list_id=2&status=all");
    expect(useUiStore.getState().taskListId).toBe(2);
  });

  it("adds, completes and edits a task (only what changed is sent)", async () => {
    api.post.mockResolvedValue(task({ id: "n", title: "Call the plumber" }));
    setup();
    await screen.findByText("Write report");
    fireEvent.change(screen.getByLabelText("Add a task"), { target: { value: " Call the plumber " } });
    fireEvent.click(screen.getByRole("button", { name: "Add" }));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/tasks", { list_id: 1, title: "Call the plumber" }));

    fireEvent.click(screen.getByRole("checkbox", { name: "Mark Write report as done" }));
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/a", { completed: true }));

    fireEvent.click(screen.getByRole("button", { name: /Collect figures/ }));
    const detail = await screen.findByTestId("task-detail");
    // Each change is saved on its own.
    fireEvent.click(within(detail).getByTestId("task-title"));
    const title = within(detail).getByLabelText("Title");
    fireEvent.change(title, { target: { value: "Collect all figures" } });
    fireEvent.keyDown(title, { key: "Enter" });
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/b", { title: "Collect all figures" }));
    fireEvent.click(within(detail).getByTestId("task-add-property"));
    fireEvent.click(await screen.findByTestId("task-add-priority"));
    fireEvent.click(await screen.findByRole("menuitemradio", { name: "High" }));
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/b", { priority: 1 }));
  });

  it("notes are Markdown: a checklist count on the row, tick boxes that save at once, the Markdown text on a switch", async () => {
    setup();
    await screen.findByText("Write report");
    fireEvent.click(within(screen.getByTestId("task-lists-nav")).getByRole("button", { name: /Errands/ }));
    const row = (await screen.findByText("Pack for the trip")).closest("li")!;
    expect(within(row).getByTestId("task-checklist").textContent).toBe("1/2");
    expect(within(screen.getByText("Buy stamps").closest("li")!).queryByTestId("task-checklist")).toBeNull();
    fireEvent.click(within(row).getByRole("button", { name: /Pack for the trip/ }));
    const detail = await screen.findByTestId("task-detail");
    const notes = within(detail).getByTestId("task-notes");
    // Shown, not edited: no toolbar, the boxes still tick.
    expect(within(notes).getByText("Bring:")).toBeDefined();
    expect(notes.getAttribute("contenteditable")).toBe("false");
    expect(within(detail).queryByRole("toolbar")).toBeNull();
    expect((within(notes).getByRole("checkbox", { name: "Done: tent" }) as HTMLInputElement).checked).toBe(true);

    fireEvent.click(within(notes).getByRole("checkbox", { name: "Done: stove" }));
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/g", { notes: "Bring:\n\n- [x] tent\n- [x] stove" }));

    fireEvent.click(within(detail).getByTestId("task-notes-edit"));
    fireEvent.click(within(detail).getByRole("button", { name: "Markdown" }));
    expect((within(detail).getByTestId("task-notes-markdown") as HTMLTextAreaElement).value).toBe("Bring:\n\n- [x] tent\n- [x] stove");
    expect(useUiStore.getState().taskNotesRaw).toBe(true);
    expect(within(detail).queryByRole("button", { name: "Checklist" })).toBeNull();
  });

  it("read-only notes are shown formatted, their tick boxes disabled and HTML as text", async () => {
    setup();
    await screen.findByText("Write report");
    fireEvent.click(within(screen.getByTestId("task-lists-nav")).getByRole("button", { name: /Shared/ }));
    fireEvent.click(await screen.findByRole("button", { name: /Read the plan/ }));
    const detail = await screen.findByTestId("task-detail");
    const notes = within(detail).getByTestId("task-notes");
    expect(notes.getAttribute("contenteditable")).toBe("false");
    expect(within(detail).queryByRole("toolbar")).toBeNull();
    for (const box of within(notes).getAllByRole("checkbox")) expect((box as HTMLInputElement).disabled).toBe(true);
    expect(within(notes).getByText("read").tagName).toBe("STRONG");
    const link = within(notes).getByRole("link", { name: "it" });
    expect(link.getAttribute("href")).toBe("https://example.com/plan");
    expect(link.getAttribute("rel")).toContain("noopener noreferrer");
    expect(link.getAttribute("target")).toBe("_blank");
    expect(within(notes).getByText("<i>agree</i>")).toBeDefined();
    expect(notes.querySelector("i")).toBeNull();
  });

  it("a timed due date carries the zone; Google lists offer the date alone", async () => {
    setup();
    fireEvent.click(await screen.findByRole("button", { name: /Collect figures/ }));
    let detail = await screen.findByTestId("task-detail");
    // No due date: offered under + Add.
    expect(within(detail).queryByTestId("task-due-chip")).toBeNull();
    fireEvent.click(within(detail).getByTestId("task-add-property"));
    fireEvent.click(await screen.findByTestId("task-add-due"));
    const due = await screen.findByTestId("task-due-editor");
    fireEvent.change(within(due).getByLabelText("Due"), { target: { value: "2027-03-01" } });
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/b", { due: "2027-03-01", due_all_day: true }));
    await waitFor(() => expect((within(due).getByLabelText("Time") as HTMLInputElement).disabled).toBe(false));
    fireEvent.change(within(due).getByLabelText("Time"), { target: { value: "09:30" } });
    await waitFor(() =>
      expect(api.patch).toHaveBeenCalledWith("/tasks/b", {
        due: "2027-03-01T09:30:00",
        due_all_day: false,
        due_zone: Intl.DateTimeFormat().resolvedOptions().timeZone,
      }),
    );

    fireEvent.click(within(screen.getByTestId("task-lists-nav")).getByRole("button", { name: /Shopping/ }));
    fireEvent.click(await screen.findByRole("button", { name: /Milk/ }));
    detail = await screen.findByTestId("task-detail");
    expect(within(detail).queryByTestId("task-priority")).toBeNull();
    fireEvent.click(within(detail).getByTestId("task-add-property"));
    expect(screen.queryByTestId("task-add-priority")).toBeNull();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    fireEvent.click(within(detail).getByTestId("task-due-chip"));
    const editor = await screen.findByTestId("task-due-editor");
    expect(within(editor).queryByLabelText("Time")).toBeNull();
    expect(within(editor).queryByLabelText("Reminder")).toBeNull();
    expect(within(editor).getByText("This list keeps the date only (no time of day).")).toBeDefined();
  });

  it("opens the email a task was made from", async () => {
    setup();
    fireEvent.click(await screen.findByRole("button", { name: /Answer the invoice/ }));
    fireEvent.click(await screen.findByTestId("task-open-email"));
    await waitFor(() => expect(window.location.hash).toBe("#/mail/INBOX/42"));
    expect(api.get).toHaveBeenCalledWith("/tasks/d/mail");
  });

  it("on a phone: lists, then a list's tasks, then the task", async () => {
    env.mobile = true;
    setup();
    const nav = await screen.findByTestId("task-lists-nav");
    expect(screen.queryByTestId("task-list-view")).toBeNull();
    fireEvent.click(within(nav).getByRole("button", { name: /Tasks/ }));
    expect(await screen.findByText("Write report")).toBeDefined();
    expect(screen.queryByTestId("task-lists-nav")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /Write report/ }));
    expect(await screen.findByTestId("task-detail")).toBeDefined();
    expect(screen.queryByTestId("task-list-view")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Back" }));
    expect(await screen.findByTestId("task-list-view")).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Lists" }));
    expect(await screen.findByTestId("task-lists-nav")).toBeDefined();
  });
});

describe("taskRows", () => {
  it("keeps deeper subtasks under their top task and survives a cycle", () => {
    const rows = taskRows([
      task({ id: "x", title: "Top" }),
      task({ id: "y", title: "Child", parent_id: "x" }),
      task({ id: "z", title: "Grandchild", parent_id: "y" }),
      task({ id: "p", title: "Loop 1", parent_id: "q" }),
      task({ id: "q", title: "Loop 2", parent_id: "p" }),
    ]);
    expect(rows.find((r) => r.task.id === "z")?.depth).toBe(1);
    expect(rows.filter((r) => r.depth === 0).map((r) => r.task.id)).toContain("x");
    expect(rows).toHaveLength(5);
  });
});

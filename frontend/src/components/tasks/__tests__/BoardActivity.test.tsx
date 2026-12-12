import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import type { TaskList } from "@/types/task";
import { BoardActivity, sinceIndex } from "../BoardActivity";

const api = vi.hoisted(() => ({ get: vi.fn() }));
vi.mock("@/lib/api", () => ({ apiGet: api.get, apiPost: vi.fn(), apiPut: vi.fn(), apiPatch: vi.fn(), apiDelete: vi.fn(), apiPostFormData: vi.fn(), apiLinkUrl: (p: string) => `/api${p}` }));

const ANNA = "@anna:example.com";
const BOB = "@bob:example.com";
const board: TaskList = {
  id: 9,
  name: "Garden",
  color: "blue",
  kind: "matrix",
  account_id: null,
  account: null,
  can_write: true,
  open: 1,
  detached: false,
  features: { priority: true, due_time: true, reminders: true },
  view: "board",
  shared: {
    account: "main",
    room_id: "!board:example.com",
    user_id: ANNA,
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

const entry = (over: Record<string, unknown>) => ({ event_id: "$e", sender: BOB, sender_name: "Bob", ts: 1_000, card: "c1", task_id: "t1", title: "Plant tulips", own: false, ...over });
const page1 = {
  entries: [
    entry({ event_id: "$m", action: "comment", kind: "comment", body: "Bulbs bought", ts: 5_000, via: "agent" }),
    entry({ event_id: "$p", action: "moved", kind: "moved", to: "review", to_name: "Review", ts: 4_000 }),
    entry({ event_id: "$d", action: "deleted", kind: "deleted", card: "c2", task_id: null, title: "Water roses", ts: 3_000, sender: ANNA, sender_name: "Anna", own: true }),
  ],
  next: "tok1",
};
const page2 = { entries: [entry({ event_id: "$c", action: "created", kind: "created", card: "c2", task_id: null, title: null, ts: 500 })], next: null };

function render(props: Partial<Parameters<typeof BoardActivity>[0]> = {}) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const onOpenTask = vi.fn();
  renderWithIntl(
    <QueryClientProvider client={client}>
      <BoardActivity list={board} isMobile={false} canOpen={(id) => id === "t1"} onOpenTask={onOpenTask} onClose={vi.fn()} {...props} />
    </QueryClientProvider>,
  );
  return { onOpenTask };
}

describe("a board's activity log", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    api.get.mockImplementation((path: string) => {
      if (path === "/tasks/lists/9/activity") return Promise.resolve(page1);
      if (path === "/tasks/lists/9/activity?from=tok1") return Promise.resolve(page2);
      if (path.startsWith("/tasks/lists/9/activity?")) return Promise.resolve({ entries: [], next: null });
      if (path === "/tasks/lists/9/board") return Promise.resolve({ columns: [{ id: "todo", name: "", role: "todo" }, { id: "review", name: "Review" }] });
      if (path === "/tasks/lists/9/members")
        return Promise.resolve({ members: [{ user_id: ANNA, name: "Anna" }, { user_id: BOB, name: "Bob" }], can_invite: false, can_remove: false, can_set_roles: false });
      return Promise.reject(new Error(`unexpected ${path}`));
    });
  });

  it("shows every card's history newest first, a row opens its card, a deleted card's does not", async () => {
    const { onOpenTask } = render();
    await waitFor(() => expect(screen.getAllByTestId("board-activity-entry")).toHaveLength(3));
    const rows = screen.getAllByTestId("board-activity-entry");
    expect(rows[0].textContent).toContain("Bob commented");
    expect(rows[0].textContent).toContain("Bulbs bought");
    expect(rows[0].textContent).toContain("agent");
    await waitFor(() => expect(rows[1].textContent).toContain("Bob moved it to Review"));
    expect(rows[2].textContent).toContain("Water roses");
    expect(rows[2].textContent).toContain("No longer on the board");
    expect(within(rows[2]).queryByRole("button")).toBeNull();
    fireEvent.click(within(rows[1]).getByRole("button"));
    expect(onOpenTask).toHaveBeenCalledWith("t1");
    // No divider without a last visit.
    expect(screen.queryByTestId("board-activity-since")).toBeNull();

    // Older entries; a deleted card's title comes from its other entries.
    fireEvent.click(screen.getByTestId("board-activity-more"));
    await waitFor(() => expect(screen.getAllByTestId("board-activity-entry")).toHaveLength(4));
    expect(screen.getAllByTestId("board-activity-entry")[3].textContent).toContain("Water roses");
    expect(screen.getByText("The start of the board")).toBeTruthy();
  });

  it("filters by kind and person on the server", async () => {
    render();
    await waitFor(() => expect(screen.getAllByTestId("board-activity-entry")).toHaveLength(3));
    fireEvent.click(within(screen.getByTestId("board-activity-kinds")).getByRole("button", { name: "Moved" }));
    fireEvent.click(within(screen.getByTestId("board-activity-kinds")).getByRole("button", { name: "Comments" }));
    await waitFor(() => expect(api.get).toHaveBeenCalledWith("/tasks/lists/9/activity?kinds=moved%2Ccomment"));
    await waitFor(() => expect(screen.getByText("Nothing matches the filters.")).toBeTruthy());
    await waitFor(() => expect(within(screen.getByTestId("board-activity-person")).getAllByRole("option")).toHaveLength(3));
    fireEvent.change(screen.getByTestId("board-activity-person"), { target: { value: BOB } });
    await waitFor(() => expect(api.get).toHaveBeenCalledWith(`/tasks/lists/9/activity?kinds=moved%2Ccomment&sender=${encodeURIComponent(BOB)}`));
    fireEvent.click(screen.getByRole("button", { name: "Clear filters" }));
    await waitFor(() => expect(screen.getAllByTestId("board-activity-entry")).toHaveLength(3));
  });

  it("puts the since-your-last-visit divider above what is older than the last visit", async () => {
    render({ lastSeen: 4_500 });
    await waitFor(() => expect(screen.getByTestId("board-activity-since")).toBeTruthy());
    const items = screen.getByTestId("board-activity-list").children;
    expect(items[1].getAttribute("data-testid")).toBe("board-activity-since");
    expect(sinceIndex([{ ts: 5 }, { ts: 4 }], null)).toBe(-1);
    // Nothing newer than the last visit: no divider.
    expect(sinceIndex([{ ts: 5 }, { ts: 4 }], 9)).toBe(-1);
    expect(sinceIndex([{ ts: 5 }, { ts: 4 }], 1)).toBe(-1);
    expect(sinceIndex([{ ts: 5 }, { ts: 4 }], 4)).toBe(1);
  });
});

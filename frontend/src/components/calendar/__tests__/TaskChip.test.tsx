import { fireEvent, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import { renderWithIntl } from "@/test/intl";
import { useUiStore } from "@/stores/useUiStore";
import type { Task } from "@/types/task";
import { MonthView } from "../MonthView";

vi.mock("framer-motion", () => ({ AnimatePresence: ({ children }: { children: ReactNode }) => <>{children}</> }));
const api = vi.hoisted(() => ({ get: vi.fn(), patch: vi.fn() }));
vi.mock("@/lib/api", () => ({ apiGet: api.get, apiPatch: api.patch, apiPost: vi.fn(), apiPut: vi.fn(), apiDelete: vi.fn() }));
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => false }));
vi.mock("@/hooks/useCalendar", () => ({
  useCalendarEvents: () => ({ data: { events: [] } }),
  useDeleteEvent: () => ({ mutate: vi.fn(), isPending: false }),
  useUpdateEvent: () => ({ mutate: vi.fn(), isPending: false }),
  useCreateEvent: () => ({ mutate: vi.fn(), isPending: false }),
}));
vi.mock("@/hooks/useCalendarStickers", () => ({
  useCalendarStickers: () => ({ data: undefined }),
  usePutSticker: () => ({ mutate: vi.fn() }),
  useDeleteSticker: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/stores/useCalendarStore", () => {
  const s = {
    selectedDate: new Date(2027, 2, 10, 12),
    setDate: () => {},
    setViewMode: () => {},
    selectEvent: () => {},
    openEventForm: () => {},
  };
  return { useCalendarStore: (sel: (x: typeof s) => unknown) => sel(s) };
});

const base: Task = {
  id: "t1",
  list_id: 4,
  uid: "u1",
  title: "Pay rent",
  notes: "",
  due: "2027-03-12",
  due_all_day: true,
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
};

describe("tasks in the calendar", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useUiStore.setState({ viewMode: "calendar", taskListId: null, taskId: null });
  });

  it("shows a task on its day with a checkbox that ticks it, and opens it in Tasks", async () => {
    const tasks = { tasks: [base, { ...base, id: "t2", title: "Dentist", due: "2027-03-15T09:30:00", due_all_day: false, completed: true }] };
    // The server's health (Notes off: no day-note marks), then the tasks.
    api.get.mockImplementation(async (path: string) => (path === "/health" ? { status: "ok", capabilities: [] } : tasks));
    api.patch.mockResolvedValue({ ...base, completed: true });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    renderWithIntl(
      <QueryClientProvider client={client}>
        <MonthView weekStartsOn={1} timeFormat="24h" />
      </QueryClientProvider>,
    );
    const chips = await screen.findAllByTestId("calendar-task-chip");
    expect(chips).toHaveLength(2);
    expect(api.get).toHaveBeenCalledWith(expect.stringMatching(/^\/tasks\?status=all&due_from=2027-03-01&due_to=2027-04-11$/));
    expect(screen.getByText("Dentist").className).toContain("line-through");
    expect(screen.getByText("09:30")).toBeDefined();
    fireEvent.click(screen.getByRole("checkbox", { name: "Mark Pay rent as done" }));
    await waitFor(() => expect(api.patch).toHaveBeenCalledWith("/tasks/t1", { completed: true }));
    fireEvent.click(screen.getByRole("button", { name: "Pay rent" }));
    expect(useUiStore.getState().viewMode).toBe("tasks");
    expect(useUiStore.getState().taskListId).toBe(4);
    expect(useUiStore.getState().taskId).toBe("t1");
  });
});

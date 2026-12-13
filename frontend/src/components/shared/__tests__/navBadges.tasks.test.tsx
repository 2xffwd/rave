import { act, fireEvent, screen, within, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createElement, type ReactElement } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { useUiStore } from "@/stores/useUiStore";
import type { TaskList } from "@/types/task";

/**
 * The Tasks icon with changed cards on shared boards: from another view a click shows Tasks; in Tasks it opens the
 * next board with changes; its menu marks all seen.
 */

vi.mock("@/hooks/useChat", async (importOriginal) => ({ ...(await importOriginal<typeof import("@/hooks/useChat")>()), useChatConnected: () => false }));
vi.mock("@/hooks/useChatBadge", () => ({ useChatUnread: () => 0, useMarkAllChatsRead: () => ({ mutate: vi.fn(), isPending: false }), useOpenNextUnreadChat: () => () => false, showChatList: vi.fn() }));
vi.mock("@/hooks/useNavBadges", () => ({ useMailUnread: () => 0, useMarkAllMailRead: () => ({ mutate: vi.fn(), isPending: false }), useOpenOldestUnread: () => async () => false }));
vi.mock("@/components/shared/CalendarNavBadge", () => ({ CalendarDot: () => null, useCalendarNavBadge: () => ({ state: null, label: "Calendar", items: [] }) }));
vi.mock("@/hooks/useDisplayPreferences", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useDisplayPreferences")>()),
  useDisplayPreferences: () => ({ data: { mobile_nav_tabs: '["tasks"]', mobile_compose: "fab" } }),
  useUpdateDisplayPreferences: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/hooks/useMobileNav", () => ({ useMobileNav: () => ({ navigateTo: vi.fn() }) }));
const api = vi.hoisted(() => ({ apiPost: vi.fn(), apiPut: vi.fn(), apiGet: vi.fn() }));
vi.mock("@/lib/api", async (importOriginal) => ({ ...(await importOriginal<typeof import("@/lib/api")>()), apiPost: api.apiPost, apiPut: api.apiPut, apiGet: api.apiGet }));
vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

import { NavRail } from "../NavRail";
import { BottomTabBar } from "../BottomTabBar";

const all = { priority: true, due_time: true, reminders: true };
const list = (id: number, name: string, changed: number | null, view: TaskList["view"] = "board"): TaskList =>
  ({
    id,
    name,
    color: "blue",
    kind: changed === null ? "local" : "matrix",
    account_id: null,
    account: null,
    can_write: true,
    open: 0,
    detached: false,
    features: all,
    view,
    shared: changed === null ? undefined : { changed },
  }) as unknown as TaskList;

let lists: TaskList[] = [];
const cache = () => {
  const qc = new QueryClient({ defaultOptions: { queries: { staleTime: Infinity, retry: false } } });
  qc.setQueryData(["task-lists"], { lists });
  return qc;
};
const withQuery = (ui: ReactElement, qc: QueryClient) => createElement(QueryClientProvider, { client: qc }, ui);

beforeEach(() => {
  lists = [list(1, "Own", null), list(2, "Garden", 2), list(3, "Quiet", 0), list(4, "Shop", 1, "list")];
  api.apiPost.mockReset();
  api.apiPut.mockReset();
  api.apiGet.mockReset();
  api.apiGet.mockImplementation((path: string) => (path === "/tasks/lists" ? Promise.resolve({ lists }) : Promise.reject(new Error(path))));
  act(() => useUiStore.setState({ viewMode: "mail", taskListId: null, taskId: null, boardChangedFocus: null }));
});

describe("Tasks icon click", () => {
  it("from another view shows Tasks, then opens the boards with changes in turn, as boards with Changed on", async () => {
    api.apiPut.mockResolvedValue({});
    renderWithIntl(withQuery(<NavRail />, cache()));
    const button = screen.getByRole("button", { name: "Tasks, 3 changed cards" });
    fireEvent.click(button);
    expect(useUiStore.getState()).toMatchObject({ viewMode: "tasks", taskListId: null, boardChangedFocus: null });
    fireEvent.click(button);
    expect(useUiStore.getState()).toMatchObject({ viewMode: "tasks", taskListId: 2, taskId: null, boardChangedFocus: 2 });
    expect(api.apiPut).not.toHaveBeenCalled();
    fireEvent.click(button);
    expect(useUiStore.getState()).toMatchObject({ taskListId: 4, boardChangedFocus: 4 });
    // Shown as a list: switched to the board.
    await waitFor(() => expect(api.apiPut).toHaveBeenCalledWith("/tasks/lists/4", { view: "board" }));
    // Round to the first again.
    fireEvent.click(button);
    expect(useUiStore.getState().taskListId).toBe(2);
  });

  it("with one board with changes, shown already: back to Mail as without changes", () => {
    lists = [list(2, "Garden", 2)];
    act(() => useUiStore.setState({ viewMode: "tasks", taskListId: 2 }));
    renderWithIntl(withQuery(<NavRail />, cache()));
    fireEvent.click(screen.getByRole("button", { name: "Tasks, 2 changed cards" }));
    expect(useUiStore.getState().viewMode).toBe("mail");
  });

  it("without changes toggles Tasks as before", () => {
    lists = [list(1, "Own", null)];
    renderWithIntl(withQuery(<NavRail />, cache()));
    fireEvent.click(screen.getByRole("button", { name: "Tasks" }));
    expect(useUiStore.getState()).toMatchObject({ viewMode: "tasks", taskListId: null, boardChangedFocus: null });
  });

  it("on the phone's tab too", () => {
    renderWithIntl(withQuery(<BottomTabBar />, cache()));
    const tab = screen.getByRole("button", { name: "Tasks, 3 changed cards" });
    fireEvent.click(tab);
    expect(useUiStore.getState()).toMatchObject({ viewMode: "tasks", taskListId: null, boardChangedFocus: null });
    fireEvent.click(tab);
    expect(useUiStore.getState()).toMatchObject({ viewMode: "tasks", taskListId: 2, boardChangedFocus: 2 });
  });
});

describe("Tasks icon menu", () => {
  it("opens a board with changes, or asks before marking all boards seen", async () => {
    const qc = cache();
    renderWithIntl(withQuery(<NavRail />, qc));
    const button = screen.getByRole("button", { name: "Tasks, 3 changed cards" });
    fireEvent.contextMenu(button, { clientX: 5, clientY: 5 });
    expect(screen.getAllByRole("menuitem").map((m) => m.textContent)).toEqual(["Mark all as seen", "Open Garden (2)", "Open Shop (1)"]);
    fireEvent.click(screen.getByRole("menuitem", { name: "Open Shop (1)" }));
    expect(useUiStore.getState()).toMatchObject({ viewMode: "tasks", taskListId: 4, boardChangedFocus: 4 });

    fireEvent.contextMenu(button, { clientX: 5, clientY: 5 });
    fireEvent.click(screen.getByRole("menuitem", { name: "Mark all as seen" }));
    const dialog = screen.getByRole("alertdialog");
    expect(within(dialog).getByText("Mark 3 changed cards as seen?")).toBeTruthy();
    expect(api.apiPost).not.toHaveBeenCalled();
    api.apiPost.mockResolvedValue({ seen: true });
    lists = lists.map((l) => (l.shared ? { ...l, shared: { ...l.shared, changed: 0 } } : l));
    fireEvent.click(within(dialog).getByRole("button", { name: "Mark as seen" }));
    await waitFor(() => expect(api.apiPost).toHaveBeenCalledTimes(2));
    expect(api.apiPost).toHaveBeenCalledWith("/tasks/lists/2/seen", {});
    expect(api.apiPost).toHaveBeenCalledWith("/tasks/lists/4/seen", {});
    // The count drops at once.
    await waitFor(() => expect(screen.getByRole("button", { name: "Tasks" })).toBeTruthy());
  });

  it("has Mark all as seen off without changes", () => {
    lists = [list(1, "Own", null), list(3, "Quiet", 0)];
    renderWithIntl(withQuery(<NavRail />, cache()));
    fireEvent.contextMenu(screen.getByRole("button", { name: "Tasks" }), { clientX: 5, clientY: 5 });
    expect((screen.getByRole("menuitem", { name: "Mark all as seen" }) as HTMLButtonElement).disabled).toBe(true);
  });
});

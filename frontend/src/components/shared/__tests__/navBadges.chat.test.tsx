import { act, fireEvent, screen, within, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createElement, type ReactElement } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { useUiStore } from "@/stores/useUiStore";
import type { ChatRoom, ChatRoomsResponse } from "@/types/chat";

/** The Chat icon's unread badge (rooms that notify) and "Mark all chats as read". */

const room = (id: string, unread: number, extra: Partial<ChatRoom> = {}): ChatRoom =>
  ({ id, name: id, network: null, is_group: false, direct: true, unread, notifications: 0, ts: 1, last: null, avatar: null, ...extra }) as ChatRoom;
const chat = vi.hoisted(() => ({ rooms: [] as unknown[], muted: [] as string[] }));
vi.mock("@/hooks/useChat", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useChat")>()),
  useChatConnected: () => true,
  useChatRooms: () => ({ data: { rooms: chat.rooms, invites: 0 } }),
}));
vi.mock("@/hooks/useNotificationPreferences", () => ({ useNotificationPreferences: () => ({ data: { chat_muted_networks: chat.muted } }) }));
vi.mock("@/hooks/useNavBadges", () => ({ useMailUnread: () => 0, useMarkAllMailRead: () => ({ mutate: vi.fn(), isPending: false }), useOpenOldestUnread: () => async () => false }));
vi.mock("@/components/shared/CalendarNavBadge", () => ({ CalendarDot: () => null, useCalendarNavBadge: () => ({ state: null, label: "Calendar", items: [] }) }));
vi.mock("@/hooks/useDisplayPreferences", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useDisplayPreferences")>()),
  useDisplayPreferences: () => ({ data: { mobile_nav_tabs: null, mobile_compose: "fab" } }),
  useUpdateDisplayPreferences: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/hooks/useMobileNav", () => ({ useMobileNav: () => ({ navigateTo: vi.fn() }) }));
const layout = vi.hoisted(() => ({ mobile: false }));
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => layout.mobile }));
const api = vi.hoisted(() => ({ apiPost: vi.fn() }));
vi.mock("@/lib/api", async (importOriginal) => ({ ...(await importOriginal<typeof import("@/lib/api")>()), apiPost: api.apiPost }));
vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

import { NavRail } from "../NavRail";
import { BottomTabBar } from "../BottomTabBar";
import { useMarkAllChatsRead } from "@/hooks/useChatBadge";
import { CHAT_ROOMS_KEY } from "@/hooks/useChat";

const withQuery = (ui: ReactElement, qc = new QueryClient()) => createElement(QueryClientProvider, { client: qc }, ui);

beforeEach(() => {
  chat.rooms = [room("a", 2), room("b", 0, { notifications: 3, network: "whatsapp" }), room("muted", 9, { muted: true }), room("low", 4, { low_priority: true }), room("sig", 6, { network: "signal" })];
  chat.muted = ["signal"];
  api.apiPost.mockReset();
  layout.mobile = false;
  act(() => useUiStore.setState({ viewMode: "mail", chatRoomId: null }));
});

describe("Chat icon badge", () => {
  it("sums the rooms that notify (not muted, low priority or a muted network), in the label too", () => {
    renderWithIntl(withQuery(<NavRail />), { locale: "sv" });
    const button = screen.getByRole("button", { name: "Chatt, 5 olästa" });
    expect(button.querySelector("[data-nav-badge]")?.textContent).toBe("5");
  });

  it("is on the phone's Chat tab", () => {
    renderWithIntl(withQuery(<BottomTabBar />));
    expect(screen.getByRole("button", { name: "Chat, 5 unread" }).querySelector("[data-nav-badge]")?.textContent).toBe("5");
  });

  it("its menu asks before marking all chats read", async () => {
    renderWithIntl(withQuery(<NavRail />));
    fireEvent.contextMenu(screen.getByRole("button", { name: "Chat, 5 unread" }), { clientX: 5, clientY: 5 });
    fireEvent.click(screen.getByRole("menuitem", { name: "Mark all chats as read" }));
    const dialog = screen.getByRole("alertdialog");
    expect(within(dialog).getByText("Mark all chats as read?")).toBeTruthy();
    expect(api.apiPost).not.toHaveBeenCalled();
    api.apiPost.mockResolvedValue({ rooms: 4, failed: 0 });
    fireEvent.click(within(dialog).getByRole("button", { name: "Mark as read" }));
    await waitFor(() => expect(api.apiPost).toHaveBeenCalledWith("/chat/read-all", {}));
  });
});

describe("Chat icon tap", () => {
  const cache = () => {
    const qc = new QueryClient();
    qc.setQueryData(CHAT_ROOMS_KEY, { rooms: chat.rooms, invites: 0 });
    return qc;
  };

  it("from another view shows the chat list with no chat open, so nothing is read", () => {
    chat.rooms = [room("old", 2, { ts: 10 })];
    act(() => useUiStore.setState({ chatRoomId: "old" }));
    renderWithIntl(withQuery(<NavRail />, cache()));
    fireEvent.click(screen.getByRole("button", { name: "Chat, 2 unread" }));
    expect(useUiStore.getState()).toMatchObject({ viewMode: "chat", chatRoomId: null });
    expect(api.apiPost).not.toHaveBeenCalled();
  });

  it("in chat opens the unread chat waiting longest, then the next one, past the open room", () => {
    chat.rooms = [room("new", 1, { ts: 30 }), room("old", 2, { ts: 10 }), room("read", 0, { ts: 5 }), room("off", 3, { ts: 1, notify: "off" })];
    act(() => useUiStore.setState({ viewMode: "chat" }));
    renderWithIntl(withQuery(<NavRail />, cache()));
    const button = screen.getByRole("button", { name: "Chat, 3 unread" });
    fireEvent.click(button);
    expect(useUiStore.getState()).toMatchObject({ viewMode: "chat", chatRoomId: "old" });
    fireEvent.click(button);
    expect(useUiStore.getState().chatRoomId).toBe("new");
    // Both still unread (read receipts not back): the next tap does not go back to "old".
    fireEvent.click(button);
    expect(useUiStore.getState().chatRoomId).not.toBe("old");
  });

  it("in chat without unread chats goes back to Mail, as before", () => {
    chat.rooms = [room("a", 0)];
    act(() => useUiStore.setState({ viewMode: "chat", chatRoomId: "a" }));
    renderWithIntl(withQuery(<NavRail />, cache()));
    fireEvent.click(screen.getByRole("button", { name: "Chat" }));
    expect(useUiStore.getState().viewMode).toBe("mail");
  });

  it("on the phone: the list first, then the next unread chat, then back to the list", () => {
    layout.mobile = true;
    chat.rooms = [room("lone", 1, { ts: 10 })];
    act(() => useUiStore.setState({ chatRoomId: "lone" }));
    renderWithIntl(withQuery(<BottomTabBar />, cache()));
    const tab = screen.getByRole("button", { name: "Chat, 1 unread" });
    fireEvent.click(tab);
    expect(useUiStore.getState()).toMatchObject({ viewMode: "chat", chatRoomId: null });
    fireEvent.click(tab);
    expect(useUiStore.getState()).toMatchObject({ viewMode: "chat", chatRoomId: "lone" });
    // No other unread chat: the tab goes back to the list.
    fireEvent.click(tab);
    expect(useUiStore.getState()).toMatchObject({ viewMode: "chat", chatRoomId: null });
  });

  it("on the phone without unread chats the tab just opens the list", () => {
    chat.rooms = [room("a", 0)];
    layout.mobile = true;
    renderWithIntl(withQuery(<BottomTabBar />, cache()));
    fireEvent.click(screen.getByRole("button", { name: "Chat" }));
    expect(useUiStore.getState()).toMatchObject({ viewMode: "chat", chatRoomId: null });
  });
});

describe("useMarkAllChatsRead", () => {
  it("clears the rooms' counts once the server has marked them", async () => {
    api.apiPost.mockResolvedValue({ rooms: 2, failed: 0 });
    const qc = new QueryClient();
    qc.setQueryData<ChatRoomsResponse>(CHAT_ROOMS_KEY, { rooms: [room("a", 2), room("b", 0, { notifications: 1 })], invites: 0 } as unknown as ChatRoomsResponse);
    const { result } = renderHook(() => useMarkAllChatsRead(), { wrapper: ({ children }) => withQuery(children as ReactElement, qc) });
    await act(() => result.current.mutateAsync());
    const rooms = qc.getQueryData<ChatRoomsResponse>(CHAT_ROOMS_KEY)!.rooms;
    expect(rooms.map((r) => [r.unread, r.notifications])).toEqual([[0, 0], [0, 0]]);
  });
});

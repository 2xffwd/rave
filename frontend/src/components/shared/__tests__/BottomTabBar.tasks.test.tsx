import { act, fireEvent, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { useUiStore } from "@/stores/useUiStore";
import { BottomTabBar } from "../BottomTabBar";

const prefs = vi.hoisted(() => ({ mobile_nav_tabs: '["calendar","tasks"]' as string | null, mobile_compose: "fab" }));
vi.mock("@/hooks/useDisplayPreferences", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useDisplayPreferences")>()),
  useDisplayPreferences: () => ({ data: prefs }),
}));
const chat = vi.hoisted(() => ({ connected: false }));
vi.mock("@/hooks/useChat", () => ({ useChatConnected: () => chat.connected }));
vi.mock("@/hooks/useChatBadge", () => ({ useChatUnread: () => 0, useMarkAllChatsRead: () => ({ mutate: vi.fn(), isPending: false }), useOpenNextUnreadChat: () => () => false,
  showChatList: () => useUiStore.setState({ viewMode: "chat", chatRoomId: null }),
}));
vi.mock("@/hooks/useMobileNav", () => ({ useMobileNav: () => ({ navigateTo: vi.fn() }) }));
vi.mock("@/components/shared/CalendarNavBadge", () => ({ CalendarDot: () => null, useCalendarNavBadge: () => ({ state: null, label: "Calendar", items: [] }) }));
const tasks = vi.hoisted(() => ({ changed: 0 }));
vi.mock("@/hooks/useTasks", () => ({
  useTaskLists: () => ({ data: { lists: [{ id: 1, kind: "matrix", shared: { changed: tasks.changed } }, { id: 2, kind: "local", shared: null }] } }),
  useSetListView: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/hooks/useBoardSeen", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useBoardSeen")>()),
  useSeeBoards: () => ({ mutate: vi.fn(), isPending: false }),
}));
const files = vi.hoisted(() => ({ enabled: false }));
vi.mock("@/hooks/useFiles", () => ({ useFilesEnabled: () => files.enabled }));
vi.mock("@/hooks/useNotebook", () => ({ useNotebookEnabled: () => false }));
vi.mock("@/hooks/useNavBadges", () => ({ useMailUnread: () => 0, useMarkAllMailRead: () => ({ mutate: vi.fn(), isPending: false }), useOpenOldestUnread: () => async () => false }));

describe("bottom tabs on a phone", () => {
  it("can hold Tasks, which opens the Tasks view", () => {
    act(() => useUiStore.setState({ viewMode: "mail" }));
    renderWithIntl(<BottomTabBar />);
    expect(screen.getAllByRole("button").map((b) => b.getAttribute("aria-label"))).toEqual(["Mail", "Calendar", "Tasks"]);
    fireEvent.click(screen.getByRole("button", { name: "Tasks" }));
    expect(useUiStore.getState().viewMode).toBe("tasks");
  });

  it("counts the cards others changed on shared boards since the user last looked", () => {
    tasks.changed = 3;
    renderWithIntl(<BottomTabBar />);
    expect(screen.getByRole("button", { name: "Tasks, 3 changed cards" }).querySelector("[data-nav-badge]")?.textContent).toBe("3");
    tasks.changed = 0;
  });

  it("is not there by default (the default tabs are unchanged)", () => {
    prefs.mobile_nav_tabs = null;
    renderWithIntl(<BottomTabBar />);
    expect(screen.queryByRole("button", { name: "Tasks" })).toBeNull();
  });

  it("has Chat right after Mail once chat is on, which opens the chat view", () => {
    prefs.mobile_nav_tabs = '["calendar"]';
    chat.connected = true;
    act(() => useUiStore.setState({ viewMode: "mail" }));
    renderWithIntl(<BottomTabBar />);
    expect(screen.getAllByRole("button").map((b) => b.getAttribute("aria-label"))).toEqual(["Mail", "Chat", "Calendar"]);
    fireEvent.click(screen.getByRole("button", { name: "Chat" }));
    expect(useUiStore.getState().viewMode).toBe("chat");
    chat.connected = false;
  });

  it("can hold Files on a server with Files, which opens the Files view", () => {
    prefs.mobile_nav_tabs = '["files"]';
    act(() => useUiStore.setState({ viewMode: "mail" }));
    const { unmount } = renderWithIntl(<BottomTabBar />);
    // Without Files on the server the choice is ignored (only Mail: no bar).
    expect(screen.queryByRole("button", { name: "Files" })).toBeNull();
    unmount();
    files.enabled = true;
    renderWithIntl(<BottomTabBar />);
    expect(screen.getAllByRole("button").map((b) => b.getAttribute("aria-label"))).toEqual(["Mail", "Files"]);
    fireEvent.click(screen.getByRole("button", { name: "Files" }));
    expect(useUiStore.getState().viewMode).toBe("files");
    files.enabled = false;
  });
});

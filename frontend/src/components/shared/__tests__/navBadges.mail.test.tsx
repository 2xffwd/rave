import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createElement, type ReactElement } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderHook } from "@testing-library/react";
import { renderWithIntl } from "@/test/intl";
import { useUiStore } from "@/stores/useUiStore";

/**
 * The unread badge on the Mail icon (the desktop rail, the phone's bottom
 * bar) and its "Mark all as read" menu: right-click, long press or Shift+F10,
 * then a confirmation that says how many and that spam and trash are left.
 */

const mail = vi.hoisted(() => ({ unread: 12, mutate: vi.fn(), isPending: false }));
vi.mock("@/hooks/useNavBadges", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useNavBadges")>()),
  useMailUnread: () => mail.unread,
  useMarkAllMailRead: () => ({ mutate: mail.mutate, isPending: mail.isPending }),
}));
vi.mock("@/hooks/useDisplayPreferences", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useDisplayPreferences")>()),
  useDisplayPreferences: () => ({ data: { mobile_nav_tabs: '["calendar"]', mobile_compose: "fab" } }),
  useUpdateDisplayPreferences: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/hooks/useChatBadge", () => ({ useChatUnread: () => 0, useMarkAllChatsRead: () => ({ mutate: vi.fn(), isPending: false }), useOpenNextUnreadChat: () => () => false, showChatList: vi.fn() }));
vi.mock("@/hooks/useMobileNav", () => ({ useMobileNav: () => ({ navigateTo: vi.fn() }) }));
vi.mock("@/hooks/useChat", () => ({ useChatConnected: () => false }));
const toast = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn() }));
vi.mock("sonner", () => ({ toast }));
const api = vi.hoisted(() => ({ apiPost: vi.fn() }));
vi.mock("@/lib/api", async (importOriginal) => ({ ...(await importOriginal<typeof import("@/lib/api")>()), apiPost: api.apiPost }));

import { NavRail } from "../NavRail";
import { BottomTabBar } from "../BottomTabBar";

function withQuery(ui: ReactElement): ReactElement {
  const qc = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return createElement(QueryClientProvider, { client: qc }, ui);
}

beforeEach(() => {
  mail.unread = 12;
  mail.isPending = false;
  mail.mutate.mockReset();
  toast.success.mockReset();
  act(() => useUiStore.setState({ viewMode: "calendar" }));
});

describe("Mail icon badge", () => {
  it("shows the unread count, and the label says it (Swedish)", () => {
    renderWithIntl(withQuery(<NavRail />), { locale: "sv" });
    const button = screen.getByRole("link", { name: "E-post, 12 olästa" });
    expect(button.querySelector("[data-nav-badge]")?.textContent).toBe("12");
  });

  it("caps at 99+ and is gone at 0", () => {
    mail.unread = 250;
    const { unmount } = renderWithIntl(withQuery(<NavRail />));
    expect(screen.getByRole("link", { name: "Mail, 250 unread" }).querySelector("[data-nav-badge]")?.textContent).toBe("99+");
    unmount();
    mail.unread = 0;
    renderWithIntl(withQuery(<NavRail />));
    expect(screen.getByRole("link", { name: "Mail" }).querySelector("[data-nav-badge]")).toBeNull();
  });

  it("is on the phone's Mail tab too", () => {
    renderWithIntl(withQuery(<BottomTabBar />));
    expect(screen.getByRole("button", { name: "Mail, 12 unread" }).querySelector("[data-nav-badge]")?.textContent).toBe("12");
  });
});

describe("Mark all mail as read", () => {
  it("a right-click opens the menu; the entry asks first, with the count and what is left alone", () => {
    renderWithIntl(withQuery(<NavRail />));
    const button = screen.getByRole("link", { name: "Mail, 12 unread" });
    fireEvent.contextMenu(button, { clientX: 20, clientY: 30 });
    expect(useUiStore.getState().viewMode).toBe("calendar");
    fireEvent.click(within(screen.getByRole("menu")).getByRole("menuitem", { name: "Mark all as read" }));
    expect(screen.queryByRole("menu")).toBeNull();
    const dialog = screen.getByRole("alertdialog");
    expect(within(dialog).getByText("Mark 12 unread messages as read?")).toBeTruthy();
    expect(within(dialog).getByText(/except in Junk, Trash, Drafts and Sent/)).toBeTruthy();
    expect(mail.mutate).not.toHaveBeenCalled();
    fireEvent.click(within(dialog).getByRole("button", { name: "Mark as read" }));
    expect(mail.mutate).toHaveBeenCalledTimes(1);
  });

  it("cancel marks nothing", () => {
    renderWithIntl(withQuery(<NavRail />));
    fireEvent.contextMenu(screen.getByRole("link", { name: "Mail, 12 unread" }), { clientX: 20, clientY: 30 });
    fireEvent.click(screen.getByRole("menuitem", { name: "Mark all as read" }));
    fireEvent.click(within(screen.getByRole("alertdialog")).getByRole("button", { name: "Cancel" }));
    expect(mail.mutate).not.toHaveBeenCalled();
  });

  it("opens from the keyboard (Shift+F10), with the focus in the menu; Escape gives it back", async () => {
    renderWithIntl(withQuery(<NavRail />));
    const button = screen.getByRole("link", { name: "Mail, 12 unread" });
    expect(button.getAttribute("aria-haspopup")).toBe("menu");
    button.focus();
    fireEvent.keyDown(button, { key: "F10", shiftKey: true });
    const item = screen.getByRole("menuitem", { name: "Mark all as read" });
    await waitFor(() => expect(document.activeElement).toBe(item));
    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(document.activeElement).toBe(button);
  });

  it("a long press on the phone's tab opens the menu, and does not switch to Mail", () => {
    vi.useFakeTimers();
    try {
      renderWithIntl(withQuery(<BottomTabBar />));
      const tab = screen.getByRole("button", { name: "Mail, 12 unread" });
      fireEvent.pointerDown(tab, { clientX: 10, clientY: 500 });
      act(() => vi.advanceTimersByTime(600));
      fireEvent.pointerUp(tab);
      fireEvent.click(tab);
      expect(screen.getByRole("menuitem", { name: "Mark all as read" })).toBeTruthy();
      expect(useUiStore.getState().viewMode).toBe("calendar");
    } finally {
      vi.useRealTimers();
    }
  });

  it("the entry is off with nothing unread", () => {
    mail.unread = 0;
    renderWithIntl(withQuery(<NavRail />));
    fireEvent.contextMenu(screen.getByRole("link", { name: "Mail" }), { clientX: 20, clientY: 30 });
    expect((screen.getByRole("menuitem", { name: "Mark all as read" }) as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("useMarkAllMailRead", () => {
  it("asks the server to mark every folder", async () => {
    api.apiPost.mockResolvedValue({ folders: 2, marked: 12, failed: 0 });
    const { useMarkAllMailRead } = await vi.importActual<typeof import("@/hooks/useNavBadges")>("@/hooks/useNavBadges");
    const qc = new QueryClient();
    const { result } = renderHook(() => useMarkAllMailRead(), {
      wrapper: ({ children }) => createElement(QueryClientProvider, { client: qc }, children),
    });
    await act(() => result.current.mutateAsync());
    expect(api.apiPost).toHaveBeenCalledWith("/folders/mark-all-read", {});
  });
});

describe("Tapping the Mail icon with unread mail", () => {
  beforeEach(() => api.apiPost.mockReset());

  it("in Mail, opens the oldest unread message, in its folder (the rail)", async () => {
    api.apiPost.mockResolvedValue({ folder: "Work", uid: 7 });
    act(() => useUiStore.setState({ viewMode: "mail", activeFolder: "INBOX", selectedMessageUid: null, searchActive: true, searchQuery: "x" }));
    renderWithIntl(withQuery(<NavRail />));
    fireEvent.click(screen.getByRole("link", { name: "Mail, 12 unread" }));
    await waitFor(() => expect(useUiStore.getState().selectedMessageUid).toBe(7));
    const ui = useUiStore.getState();
    expect([ui.viewMode, ui.activeFolder, ui.searchActive]).toEqual(["mail", "Work", false]);
    expect(api.apiPost).toHaveBeenCalledWith("/folders/oldest-unread", { skips: [] });
  });

  it("skips the message open now, so the next tap moves on (the phone's tab)", async () => {
    api.apiPost.mockResolvedValue({ folder: "INBOX", uid: 9 });
    act(() => useUiStore.setState({ viewMode: "mail", activeFolder: "INBOX", selectedMessageUid: 3 }));
    renderWithIntl(withQuery(<BottomTabBar />));
    fireEvent.click(screen.getByRole("button", { name: "Mail, 12 unread" }));
    await waitFor(() => expect(useUiStore.getState().selectedMessageUid).toBe(9));
    // The run goes on: what the tap before opened (Work 7, maybe still unread) is skipped too.
    expect(api.apiPost).toHaveBeenCalledWith("/folders/oldest-unread", { skip: { folder: "INBOX", uid: 3 }, skips: [{ folder: "Work", uid: 7 }] });
    expect(useUiStore.getState().mobilePanelView).toBe("reading");
  });

  it("from another view, the first tap shows Mail as it was left and opens nothing (the rail)", async () => {
    api.apiPost.mockResolvedValue({ folder: "Archive", uid: 5 });
    act(() => useUiStore.setState({ viewMode: "settings", activeFolder: "INBOX", selectedMessageUid: null }));
    renderWithIntl(withQuery(<NavRail />));
    fireEvent.click(screen.getByRole("link", { name: "Mail, 12 unread" }));
    await waitFor(() => expect(useUiStore.getState().viewMode).toBe("mail"));
    const ui = useUiStore.getState();
    expect([ui.activeFolder, ui.selectedMessageUid]).toEqual(["INBOX", null]);
    expect(api.apiPost).not.toHaveBeenCalled();
  });

  it("from another view, the first tap shows the mail list and opens nothing (the phone's tab)", async () => {
    api.apiPost.mockResolvedValue({ folder: "Archive", uid: 5 });
    act(() => useUiStore.setState({ viewMode: "calendar", activeFolder: "INBOX", selectedMessageUid: null }));
    renderWithIntl(withQuery(<BottomTabBar />));
    fireEvent.click(screen.getByRole("button", { name: "Mail, 12 unread" }));
    await waitFor(() => expect(useUiStore.getState().viewMode).toBe("mail"));
    expect(useUiStore.getState().selectedMessageUid).toBeNull();
    expect(api.apiPost).not.toHaveBeenCalled();
  });

  it("with nothing left, or no unread mail, it just goes to Mail as before", async () => {
    api.apiPost.mockResolvedValue(null);
    act(() => useUiStore.setState({ activeFolder: "INBOX", selectedMessageUid: null }));
    const { unmount } = renderWithIntl(withQuery(<NavRail />));
    fireEvent.click(screen.getByRole("link", { name: "Mail, 12 unread" }));
    await waitFor(() => expect(useUiStore.getState().viewMode).toBe("mail"));
    expect(useUiStore.getState().selectedMessageUid).toBeNull();
    unmount();

    mail.unread = 0;
    api.apiPost.mockClear();
    act(() => useUiStore.setState({ viewMode: "calendar" }));
    renderWithIntl(withQuery(<NavRail />));
    fireEvent.click(screen.getByRole("link", { name: "Mail" }));
    await waitFor(() => expect(useUiStore.getState().viewMode).toBe("mail"));
    expect(api.apiPost).not.toHaveBeenCalled();
  });
});

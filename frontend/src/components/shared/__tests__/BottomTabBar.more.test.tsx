import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { useUiStore } from "@/stores/useUiStore";
import { BottomTabBar, moreBadge } from "../BottomTabBar";

/** More: the bar's 5th place when the user chose more tabs than fit, with the rest in a sheet. */

const prefs = vi.hoisted(() => ({ mobile_nav_tabs: null as string | null, mobile_compose: "fab" }));
vi.mock("@/hooks/useDisplayPreferences", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useDisplayPreferences")>()),
  useDisplayPreferences: () => ({ data: prefs }),
}));
const chat = vi.hoisted(() => ({ connected: true }));
vi.mock("@/hooks/useChat", () => ({ useChatConnected: () => chat.connected }));
vi.mock("@/hooks/useChatBadge", () => ({
  useChatUnread: () => 0,
  useMarkAllChatsRead: () => ({ mutate: vi.fn(), isPending: false }),
  useOpenNextUnreadChat: () => () => false,
  showChatList: () => useUiStore.setState({ viewMode: "chat", chatRoomId: null }),
}));
vi.mock("@/hooks/useMobileNav", () => ({ useMobileNav: () => ({ navigateTo: vi.fn() }) }));
const cal = vi.hoisted(() => ({ state: null as "now" | "soon" | null }));
vi.mock("@/components/shared/CalendarNavBadge", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/components/shared/CalendarNavBadge")>()),
  useCalendarNavBadge: () => ({ state: cal.state, label: "Calendar", items: [] }),
}));
const tasks = vi.hoisted(() => ({ changed: 0 }));
vi.mock("@/hooks/useTasks", () => ({
  useTaskLists: () => ({ data: { lists: [{ id: 1, kind: "matrix", shared: { changed: tasks.changed } }] } }),
  useSetListView: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/hooks/useBoardSeen", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useBoardSeen")>()),
  useSeeBoards: () => ({ mutate: vi.fn(), isPending: false }),
}));
vi.mock("@/hooks/useFiles", () => ({ useFilesEnabled: () => true }));
vi.mock("@/hooks/useNotebook", () => ({ useNotebookEnabled: () => false }));
vi.mock("@/hooks/useNavBadges", () => ({
  useMailUnread: () => 0,
  useMarkAllMailRead: () => ({ mutate: vi.fn(), isPending: false }),
  useOpenOldestUnread: () => async () => false,
}));

/** The owner's phone: Mail, Chat and five more, in this order. */
const SEVEN = JSON.stringify(["mail", "calendar", "tasks", "files", "contacts", "search"]);

const barLabels = () =>
  within(screen.getByRole("navigation", { name: "Bottom navigation" }))
    .getAllByRole("button")
    .map((b) => b.textContent);
const openMore = () => fireEvent.click(screen.getByTestId("bottom-bar-more"));
const sheet = () => screen.getByRole("dialog", { name: "More" });

beforeEach(() => {
  // A phone: five places on the bar.
  window.innerWidth = 390;
  prefs.mobile_nav_tabs = SEVEN;
  prefs.mobile_compose = "fab";
  chat.connected = true;
  cal.state = null;
  tasks.changed = 0;
  act(() => useUiStore.setState({ viewMode: "mail", globalSearchOpen: false }));
});
afterEach(() => {
  act(() => useUiStore.setState({ viewMode: "mail", globalSearchOpen: false }));
});

describe("More on the bottom bar", () => {
  it("fits every chosen tab on a wide screen (unfolded phone)", () => {
    window.innerWidth = 700;
    renderWithIntl(<BottomTabBar />);
    expect(barLabels()).toEqual(["Mail", "Chat", "Calendar", "Tasks", "Files", "Contacts", "Search"]);
    expect(screen.queryByTestId("bottom-bar-more")).toBeNull();
  });


  it("shows the first four chosen tabs in their order and More as the fifth", () => {
    renderWithIntl(<BottomTabBar />);
    expect(barLabels()).toEqual(["Mail", "Chat", "Calendar", "Tasks", "More"]);
    const more = screen.getByTestId("bottom-bar-more");
    expect(more.getAttribute("aria-haspopup")).toBe("dialog");
    expect(more.getAttribute("aria-expanded")).toBe("false");
  });

  it("follows the order chosen in Settings → Mobile", () => {
    prefs.mobile_nav_tabs = JSON.stringify(["mail", "files", "search", "calendar", "tasks", "contacts"]);
    renderWithIntl(<BottomTabBar />);
    expect(barLabels()).toEqual(["Mail", "Chat", "Files", "Search", "More"]);
  });

  it("opens a sheet with the rest, Search everything and Settings", () => {
    tasks.changed = 0;
    renderWithIntl(<BottomTabBar />);
    const more = screen.getByTestId("bottom-bar-more");
    more.focus();
    openMore();
    expect(more.getAttribute("aria-expanded")).toBe("true");
    // The shared Sheet's focus trap: focus moves into it.
    expect(sheet().contains(document.activeElement)).toBe(true);
    // Search is one of the rest: its entry is Search everything, not listed twice.
    expect(within(sheet()).getAllByRole("button").map((b) => b.textContent)).toEqual([
      "Files",
      "Contacts",
      "Search everything",
      "Settings",
    ]);
  });

  it("gives the products in the sheet their badges", () => {
    prefs.mobile_nav_tabs = JSON.stringify(["mail", "calendar", "files", "contacts", "tasks"]);
    tasks.changed = 4;
    renderWithIntl(<BottomTabBar />);
    openMore();
    const entry = within(sheet()).getByRole("button", { name: "Tasks, 4 changed cards" });
    expect(entry.querySelector("[data-more-count]")?.textContent).toBe("4");
  });

  it("sums the badges of what is inside it on More", () => {
    prefs.mobile_nav_tabs = JSON.stringify(["mail", "calendar", "files", "contacts", "tasks"]);
    tasks.changed = 3;
    renderWithIntl(<BottomTabBar />);
    const more = screen.getByRole("button", { name: "More, 3 unread" });
    expect(more.querySelector("[data-nav-badge]")?.textContent).toBe("3");
    expect(moreBadge([{ label: "a", unread: 3, items: [] }, undefined, { label: "b", unread: 9, items: [] }])).toEqual({ unread: 12, dot: null });
  });

  it("shows a dot on More when what is inside it shows a dot", () => {
    prefs.mobile_nav_tabs = JSON.stringify(["mail", "files", "contacts", "tasks", "calendar"]);
    cal.state = "now";
    renderWithIntl(<BottomTabBar />);
    const more = screen.getByTestId("bottom-bar-more");
    expect(more.querySelector("[data-nav-badge]")).toBeNull();
    expect(more.querySelector("[data-calendar-dot]")?.getAttribute("data-calendar-dot")).toBe("now");
    expect(moreBadge([{ label: "a", dot: "soon", items: [] }, { label: "b", dot: "now", items: [] }]).dot).toBe("now");
  });

  it("is highlighted when the view is one of its products, and the sheet marks it", () => {
    act(() => useUiStore.setState({ viewMode: "contacts" }));
    renderWithIntl(<BottomTabBar />);
    const more = screen.getByTestId("bottom-bar-more");
    expect(more.className).toContain("text-primary");
    expect(screen.getByRole("button", { name: "Calendar" }).className).not.toContain("text-primary");
    openMore();
    expect(within(sheet()).getByRole("button", { name: "Contacts" }).getAttribute("aria-current")).toBe("page");
    expect(within(sheet()).getByRole("button", { name: "Files" }).getAttribute("aria-current")).toBeNull();
  });

  it("is not highlighted for a view on the bar", () => {
    act(() => useUiStore.setState({ viewMode: "calendar" }));
    renderWithIntl(<BottomTabBar />);
    expect(screen.getByTestId("bottom-bar-more").className).not.toContain("text-primary");
  });

  it("closes the sheet and opens the product picked", async () => {
    renderWithIntl(<BottomTabBar />);
    openMore();
    fireEvent.click(within(sheet()).getByRole("button", { name: "Files" }));
    expect(useUiStore.getState().viewMode).toBe("files");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "More" })).toBeNull());
  });

  it("opens global search from Search everything", async () => {
    renderWithIntl(<BottomTabBar />);
    openMore();
    fireEvent.click(within(sheet()).getByRole("button", { name: "Search everything" }));
    expect(useUiStore.getState().globalSearchOpen).toBe(true);
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "More" })).toBeNull());
  });

  it("opens Settings from Settings, and then marks it", () => {
    renderWithIntl(<BottomTabBar />);
    openMore();
    fireEvent.click(within(sheet()).getByRole("button", { name: "Settings" }));
    expect(useUiStore.getState().viewMode).toBe("settings");
    expect(screen.getByTestId("bottom-bar-more").className).toContain("text-primary");
    openMore();
    expect(within(sheet()).getByRole("button", { name: "Settings" }).getAttribute("aria-current")).toBe("page");
  });

  it("is in Swedish too", () => {
    renderWithIntl(<BottomTabBar />, { locale: "sv" });
    expect(screen.getByTestId("bottom-bar-more").textContent).toBe("Mer");
  });
});

describe("five tabs or fewer", () => {
  it("are all on the bar, with no More", () => {
    prefs.mobile_nav_tabs = JSON.stringify(["mail", "calendar", "tasks", "files"]);
    renderWithIntl(<BottomTabBar />);
    expect(barLabels()).toEqual(["Mail", "Chat", "Calendar", "Tasks", "Files"]);
    expect(screen.queryByTestId("bottom-bar-more")).toBeNull();
  });

  it("keep the products' order for a choice saved before tabs could be ordered", () => {
    chat.connected = false;
    prefs.mobile_nav_tabs = JSON.stringify(["search", "tasks", "calendar"]);
    renderWithIntl(<BottomTabBar />);
    expect(barLabels()).toEqual(["Mail", "Calendar", "Tasks", "Search"]);
    expect(screen.queryByTestId("bottom-bar-more")).toBeNull();
  });

  it("count Compose when it is a tab: the sixth then goes under More", () => {
    prefs.mobile_nav_tabs = JSON.stringify(["mail", "calendar", "tasks", "files"]);
    prefs.mobile_compose = "tab";
    renderWithIntl(<BottomTabBar />);
    expect(barLabels()).toEqual(["Mail", "Chat", "Calendar", "Tasks", "More"]);
    openMore();
    expect(within(sheet()).getAllByRole("button").map((b) => b.textContent)).toEqual([
      "Files",
      "Compose",
      "Settings",
    ]);
  });

  it("lists Search everything in More only when Search was chosen as a tab", () => {
    prefs.mobile_nav_tabs = JSON.stringify(["mail", "calendar", "tasks", "files", "search"]);
    prefs.mobile_compose = "fab";
    renderWithIntl(<BottomTabBar />);
    openMore();
    expect(within(sheet()).getAllByRole("button").map((b) => b.textContent)).toContain("Search everything");
  });
});

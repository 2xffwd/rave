import { act, fireEvent, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createElement, type ReactElement } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { useUiStore } from "@/stores/useUiStore";
import { useComposeStore } from "@/stores/useComposeStore";
import type { Folder, FolderId } from "@/types/folder";

/**
 * Which navigation shows where: the nav rail from lg: (1024px) only; the
 * bottom tab bar on phones and in the compact desktop layout (md: below lg:),
 * where Compose is a tab and Settings sits in the folder drawer.
 */

type Layout = "phone" | "compact" | "desktop";
const layout = vi.hoisted(() => ({ current: "phone" as "phone" | "compact" | "desktop" }));

vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => layout.current === "phone" }));
vi.mock("@/hooks/useMediaQuery", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useMediaQuery")>()),
  useIsCompactDesktop: () => layout.current === "compact",
}));
const prefs = vi.hoisted(() => ({ mobile_nav_tabs: '["calendar","contacts","tasks"]' as string | null, mobile_compose: "fab" }));
vi.mock("@/hooks/useDisplayPreferences", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useDisplayPreferences")>()),
  useDisplayPreferences: () => ({ data: prefs }),
  useUpdateDisplayPreferences: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/hooks/useMobileNav", () => ({ useMobileNav: () => ({ navigateTo: vi.fn() }) }));
vi.mock("@/hooks/useReplyToOpenMessage", () => ({ useReplyToOpenMessage: () => vi.fn() }));

// FolderTree's data (as in FolderTree.i18n.test).
const folder = (name: string): Folder => ({
  id: `id-${name}` as FolderId,
  name,
  delimiter: "/",
  attributes: [],
  is_subscribed: true,
  total_count: 0,
  unread_count: 0,
  recent_messages: [],
});
vi.mock("@/hooks/useFolders", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useFolders")>()),
  useFolders: () => ({ data: { folders: [folder("INBOX")] }, isLoading: false, isError: false, refetch: vi.fn() }),
}));
vi.mock("@/hooks/useQuota", () => ({ useQuota: () => ({ data: {} }) }));
vi.mock("@/hooks/useMessages", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useMessages")>()),
  useMoveMessage: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/components/accounts/AccountSwitcher", () => ({ AccountSwitcher: () => null }));
vi.mock("@/components/mail/TagSection", () => ({ TagSection: () => null }));
vi.mock("@/components/mail/SavedSearchSection", () => ({ SavedSearchSection: () => null }));
vi.mock("@/components/shared/OutboxFolderRow", () => ({ OutboxFolderRow: () => null }));

import { NavRail } from "../NavRail";
import { BottomTabBar } from "../BottomTabBar";
import { ComposeFab } from "../ComposeFab";
import { FolderTree } from "@/components/mail/FolderTree";

/**
 * Whether the element's display classes show it in a layout: `md:` matches
 * the compact layout and desktop, `lg:` desktop only (lg: comes after md:).
 */
function shownIn(el: HTMLElement, at: Layout): boolean {
  const cls = el.className.split(/\s+/);
  let shown = !cls.includes("hidden");
  const apply = (variant: string) => {
    if (cls.includes(`${variant}:hidden`)) shown = false;
    if (cls.some((c) => /^(flex|block|grid|inline-flex)$/.test(c.slice(variant.length + 1)) && c.startsWith(`${variant}:`))) shown = true;
  };
  if (at !== "phone") apply("md");
  if (at === "desktop") apply("lg");
  return shown;
}

const withQuery = (el: ReactElement) => createElement(QueryClientProvider, { client: new QueryClient() }, el);

describe("navigation in the phone, compact desktop and desktop layouts", () => {
  beforeEach(() => {
    act(() => useUiStore.setState({ viewMode: "mail", mobilePanelView: "list", readingPane: "right", selectedMessageUid: null }));
    prefs.mobile_compose = "fab";
  });

  it("the nav rail shows on desktop only", () => {
    layout.current = "desktop";
    renderWithIntl(withQuery(<NavRail />));
    const rail = screen.getByRole("link", { name: "Settings" }).closest("div.w-14") as HTMLElement;
    expect(shownIn(rail, "desktop")).toBe(true);
    expect(shownIn(rail, "compact")).toBe(false);
    expect(shownIn(rail, "phone")).toBe(false);
  });

  it("phones: the tab bar without Compose (that is the floating button), unchanged", () => {
    layout.current = "phone";
    renderWithIntl(withQuery(<><BottomTabBar /><ComposeFab /></>));
    const bar = screen.getByRole("navigation");
    expect(shownIn(bar, "phone")).toBe(true);
    expect(Array.from(bar.querySelectorAll("button")).map((b) => b.getAttribute("aria-label"))).toEqual([
      "Mail", "Calendar", "Contacts", "Tasks",
    ]);
    expect(screen.getByRole("button", { name: "Compose" }).closest("nav")).toBeNull();
  });

  it("compact: the tab bar shows, with Compose in the middle and no floating button", () => {
    layout.current = "compact";
    act(() => useUiStore.setState({ selectedMessageUid: 7, mobilePanelView: "reading" }));
    renderWithIntl(withQuery(<><BottomTabBar /><ComposeFab /></>));
    const bar = screen.getByRole("navigation");
    expect(shownIn(bar, "compact")).toBe(true);
    expect(shownIn(bar, "desktop")).toBe(false);
    expect(Array.from(bar.querySelectorAll("button")).map((b) => b.getAttribute("aria-label"))).toEqual([
      "Mail", "Calendar", "Compose", "Contacts", "Tasks",
    ]);
    // Only the tab: no Reply or Compose floating button.
    expect(screen.queryByRole("button", { name: "Reply" })).toBeNull();
    expect(screen.getAllByRole("button", { name: "Compose" })).toHaveLength(1);
    expect(useComposeStore.getState().isOpen).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Compose" }));
    expect(useComposeStore.getState().isOpen).toBe(true);
    act(() => useComposeStore.getState().closeCompose());
  });

  it("compact with Mail as the only tab still has a bar (Mail and Compose)", () => {
    layout.current = "compact";
    prefs.mobile_nav_tabs = "[]";
    renderWithIntl(withQuery(<BottomTabBar />));
    expect(Array.from(screen.getByRole("navigation").querySelectorAll("button")).map((b) => b.getAttribute("aria-label"))).toEqual([
      "Mail", "Compose",
    ]);
    prefs.mobile_nav_tabs = '["calendar","contacts","tasks"]';
  });

  it("Settings is in the folder drawer on phones and in the compact layout, not on desktop", () => {
    layout.current = "compact";
    renderWithIntl(withQuery(<FolderTree />));
    const settings = screen.getByRole("button", { name: "Settings" });
    expect(shownIn(settings, "phone")).toBe(true);
    expect(shownIn(settings, "compact")).toBe(true);
    expect(shownIn(settings, "desktop")).toBe(false);
    fireEvent.click(settings);
    expect(useUiStore.getState().viewMode).toBe("settings");
  });
});

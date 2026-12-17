"use client";

import { useState } from "react";
import { Mail, Calendar, Users, Search, PenSquare, ListTodo, MessageCircle, FolderClosed, NotebookPen, MoreHorizontal, Settings } from "lucide-react";
import { useFilesEnabled } from "@/hooks/useFiles";
import { useNotebookEnabled } from "@/hooks/useNotebook";
import { useUiStore } from "@/stores/useUiStore";
import { useMobileNav } from "@/hooks/useMobileNav";
import { useOpenOldestUnread } from "@/hooks/useNavBadges";
import { useDisplayPreferences, orderedMobileTabs, useMaxBarTabs } from "@/hooks/useDisplayPreferences";
import { useComposeStore } from "@/stores/useComposeStore";
import { useIsCompactDesktop } from "@/hooks/useMediaQuery";
import { useIsMobile } from "@/hooks/useIsMobile";
import { cn } from "@/lib/utils";
import { useTranslations } from "@/lib/i18n";
import { useChatConnected } from "@/hooks/useChat";
import { showChatList, useOpenNextUnreadChat } from "@/hooks/useChatBadge";
import { NavBadge, useNavItemMenu, useNavUnreadLabel, type NavMenuItem } from "@/components/shared/NavBadge";
import { Sheet } from "@/components/ui/Sheet";
import { badgeText } from "@/lib/unreadBadge";
import { useChatNavBadge, useMailNavBadge } from "@/components/shared/NavMarkRead";
import { CalendarDot, useCalendarNavBadge } from "@/components/shared/CalendarNavBadge";
import { useOpenNextChangedBoard, useTasksNavBadge } from "@/components/shared/TasksNavBadge";

/** What a tab shows beyond its icon and name: its label then, unread count, dot and menu. */
interface TabExtras {
  label: string;
  unread?: number;
  dot?: "now" | "soon" | null;
  items: NavMenuItem[];
}

function tabIcon(tab: string) {
  switch (tab) {
    case "mail": return <Mail className="size-5" />;
    case "calendar": return <Calendar className="size-5" />;
    case "contacts": return <Users className="size-5" />;
    case "tasks": return <ListTodo className="size-5" />;
    case "files": return <FolderClosed className="size-5" />;
    case "notes": return <NotebookPen className="size-5" />;
    case "chat": return <MessageCircle className="size-5" />;
    case "search": return <Search className="size-5" />;
    case "compose": return <PenSquare className="size-5" />;
    default: return null;
  }
}

const TAB_LABELS = {
  mail: "mail",
  calendar: "calendar",
  contacts: "contacts",
  tasks: "tasks",
  files: "files",
  notes: "notes",
  chat: "chat",
  search: "search",
  compose: "compose",
} as const;

/** Mail first, then Chat when chat is on: their places are fixed. */
function useFixedTabs(): string[] {
  return useChatConnected() ? ["mail", "chat"] : ["mail"];
}

/** The tabs the user chose, in their order, without the compact layout's Compose. */
function useChosenTabs(): string[] {
  const { data: prefs } = useDisplayPreferences();
  const files = useFilesEnabled();
  const notes = useNotebookEnabled();
  const fixed = useFixedTabs();
  const compose = (prefs?.mobile_compose ?? "fab") === "tab";
  return [...fixed, ...orderedMobileTabs(prefs?.mobile_nav_tabs, { compose, files, notes })];
}

function insertComposeMiddle(tabs: string[]): string[] {
  const out = [...tabs];
  out.splice(Math.ceil(out.length / 2), 0, "compose");
  return out;
}

/**
 * The tabs the mobile bar shows: Mail first (then Chat), then the optional
 * ones in the order chosen in Settings → Mobile.
 * With Mail alone the bar has nothing to switch between and is not shown.
 *
 * The compact desktop layout (a foldable's inner screen, a small tablet; see
 * lib/breakpoints) has the bar instead of the nav rail and no floating button
 * (a message is always open beside the list, and the phone's button turns
 * into Reply), so Compose is always a tab there, in the middle.
 *
 * All of them, also those that go under More (see useBottomBar).
 */
export function useBottomTabs(): string[] {
  return useBottomBar().tabs;
}

/**
 * The bar's layout: up to the screen's number of tabs (useMaxBarTabs: 5 on a
 * phone, more when wider) as they are; with more, all but the last place
 * (and the compact layout's Compose) and More, whose sheet has the rest.
 */
export function useBottomBar(): { tabs: string[]; bar: string[]; more: string[] } {
  const compact = useIsCompactDesktop();
  const chosen = useChosenTabs();
  const pinCompose = compact && !chosen.includes("compose");
  const tabs = pinCompose ? insertComposeMiddle(chosen) : chosen;
  const max = useMaxBarTabs();
  if (tabs.length <= max) return { tabs, bar: tabs, more: [] };
  const room = max - 1 - (pinCompose ? 1 : 0);
  const bar = chosen.slice(0, room);
  return { tabs, bar: pinCompose ? insertComposeMiddle(bar) : bar, more: chosen.slice(room) };
}

/** A tab of the bottom bar, with its unread badge and menu when it has them. */
function Tab({
  icon,
  label,
  active,
  badge,
  onClick,
}: {
  icon: React.ReactNode;
  label: string;
  active: boolean;
  badge?: TabExtras;
  onClick: () => void;
}) {
  const itemMenu = useNavItemMenu(badge?.items);
  // The menu is a sibling, not a child: its clicks must not bubble (through the portal) to the tab.
  return (
    <>
    <button
      type="button"
      {...itemMenu.triggerProps}
      aria-label={badge?.label ?? label}
      onClick={() => {
        if (itemMenu.consumeLongPress()) return;
        onClick();
      }}
      className={tabClass(active)}
      // A long press opens the tab's menu, not the browser's.
      style={badge?.items.length ? { WebkitTouchCallout: "none", userSelect: "none" } : undefined}
    >
      <span className="relative">
        {icon}
        {badge && <NavBadge count={badge.unread ?? 0} className="ring-background" />}
        {badge && <CalendarDot state={badge.dot ?? null} bar />}
      </span>
      <span>{label}</span>
    </button>
    {itemMenu.menu}
    </>
  );
}

function tabClass(active: boolean) {
  return cn(
    "flex flex-1 flex-col items-center justify-center gap-0.5 py-2 text-[10px] font-medium transition-colors",
    active ? "text-primary" : "text-muted-foreground hover:text-foreground",
  );
}

/** What More shows for the tabs in its sheet: their unread counts summed, or the most urgent dot. */
export function moreBadge(extras: (TabExtras | undefined)[]): { unread: number; dot: "now" | "soon" | null } {
  const unread = extras.reduce((n, e) => n + Math.max(0, e?.unread ?? 0), 0);
  const dots = extras.map((e) => e?.dot ?? null);
  const dot = unread > 0 ? null : dots.includes("now") ? "now" : dots.includes("soon") ? "soon" : null;
  return { unread, dot };
}

/** An entry of the More sheet: a product (with its count), Search everything or Settings. */
function MoreEntry({
  icon,
  label,
  active = false,
  badge,
  onClick,
}: {
  icon: React.ReactNode;
  label: string;
  active?: boolean;
  badge?: TabExtras;
  onClick: () => void;
}) {
  const unread = badge?.unread ?? 0;
  return (
    <li>
      <button
        type="button"
        aria-label={badge?.label ?? label}
        aria-current={active ? "page" : undefined}
        onClick={onClick}
        className={cn(
          "flex min-h-12 w-full items-center gap-4 px-5 py-3 text-left text-sm transition-colors hover:bg-accent focus-visible:bg-accent focus-visible:outline-none",
          active ? "font-semibold text-primary" : "text-foreground",
        )}
      >
        <span className="relative shrink-0">
          {icon}
          {badge && <CalendarDot state={badge.dot ?? null} bar />}
        </span>
        <span className="flex-1 truncate">{label}</span>
        {unread > 0 && (
          <span
            aria-hidden
            data-more-count
            className="min-w-[22px] rounded-full bg-primary px-1.5 text-center text-xs font-semibold leading-[22px] tabular-nums text-primary-foreground"
          >
            {badgeText(unread)}
          </span>
        )}
      </button>
    </li>
  );
}

export function BottomTabBar() {
  const t = useTranslations("nav");
  const tabLabel = (tab: string) => (tab in TAB_LABELS ? t(TAB_LABELS[tab as keyof typeof TAB_LABELS]) : tab);
  const unreadLabel = useNavUnreadLabel();
  const viewMode = useUiStore((s) => s.viewMode);
  const setViewMode = useUiStore((s) => s.setViewMode);
  const { navigateTo } = useMobileNav();
  const isMobile = useIsMobile();
  const openCompose = useComposeStore((s) => s.openCompose);
  const [moreOpen, setMoreOpen] = useState(false);

  const { tabs: visibleTabs, bar, more } = useBottomBar();
  const mail = useMailNavBadge();
  const openOldestUnread = useOpenOldestUnread();
  const openNextUnreadChat = useOpenNextUnreadChat();
  const calendar = useCalendarNavBadge();
  const chat = useChatNavBadge();
  const tasks = useTasksNavBadge();
  const openNextChangedBoard = useOpenNextChangedBoard();
  const badges: Record<string, TabExtras | undefined> = { mail, chat, calendar: { ...calendar, dot: calendar.state }, tasks };

  const handleTab = (tab: string) => {
    switch (tab) {
      case "mail":
        // From elsewhere: the mail list. In Mail, unread mail: the oldest unread opens
        // (repeated taps work through it).
        void ((mail.unread ?? 0) > 0 ? openOldestUnread() : Promise.resolve(false)).then((opened) => {
          if (opened) return;
          setViewMode("mail");
          navigateTo("list");
        });
        break;
      case "calendar":
        setViewMode("calendar");
        break;
      case "contacts":
        setViewMode("contacts");
        break;
      case "files":
        setViewMode("files");
        break;
      case "notes":
        setViewMode("notes");
        break;
      case "tasks":
        // Changed cards on shared boards: in Tasks, the next board with changes opens (repeated taps go through them).
        if (tasks.unread > 0 && openNextChangedBoard()) break;
        setViewMode("tasks");
        break;
      case "chat":
        // From elsewhere: the chat list, no chat open (nothing read until one is picked).
        // In chat, unread chats: the one waiting longest opens (repeated taps work through them);
        // with none left, a phone goes back to the list.
        if ((chat.unread ?? 0) > 0 && openNextUnreadChat()) break;
        if (viewMode !== "chat" || isMobile) showChatList();
        break;
      case "search":
        // Everything at once (global search), as Ctrl/⌘+K.
        useUiStore.getState().setGlobalSearchOpen(true);
        break;
      case "compose":
        openCompose();
        break;
      case "settings":
        setViewMode("settings");
        break;
    }
  };

  // A tab is active when its view is shown; search and compose are actions, never active.
  const isActive = (tab: string) => tab !== "search" && tab !== "compose" && viewMode === tab;

  if (visibleTabs.length < 2) return null;

  // Search everything has an entry of its own in the sheet (only when it was chosen as a tab), so the Search tab is not listed twice.
  const moreProducts = more.filter((tab) => tab !== "search");
  const moreExtras = moreBadge(more.map((tab) => badges[tab]));
  const moreActive = more.length > 0 && (more.some(isActive) || viewMode === "settings");
  const pick = (tab: string) => {
    setMoreOpen(false);
    handleTab(tab);
  };

  return (
    <nav
      className="lg:hidden fixed bottom-0 left-0 right-0 z-20 flex items-stretch border-t border-border bg-background"
      style={{ paddingBottom: "env(safe-area-inset-bottom)" }}
      aria-label={t("bottomNavigation")}
    >
      {bar.map((tab) => (
        <Tab
          key={tab}
          icon={tabIcon(tab)}
          label={tabLabel(tab)}
          active={isActive(tab)}
          badge={badges[tab]}
          onClick={() => handleTab(tab)}
        />
      ))}
      {more.length > 0 && (
        <button
          type="button"
          aria-haspopup="dialog"
          aria-expanded={moreOpen}
          aria-label={unreadLabel(t("more"), moreExtras.unread)}
          data-testid="bottom-bar-more"
          onClick={() => setMoreOpen(true)}
          className={tabClass(moreActive)}
        >
          <span className="relative">
            <MoreHorizontal className="size-5" />
            <NavBadge count={moreExtras.unread} className="ring-background" />
            <CalendarDot state={moreExtras.dot} bar />
          </span>
          <span>{t("more")}</span>
        </button>
      )}
      <Sheet open={moreOpen} onClose={() => setMoreOpen(false)} title={t("more")} testId="bottom-bar-more-sheet">
        <ul className="py-1">
          {moreProducts.map((tab) => (
            <MoreEntry
              key={tab}
              icon={tabIcon(tab)}
              label={tabLabel(tab)}
              active={isActive(tab)}
              badge={badges[tab]}
              onClick={() => pick(tab)}
            />
          ))}
          {more.includes("search") && (
            <MoreEntry icon={<Search className="size-5" />} label={t("searchEverythingMenu")} onClick={() => pick("search")} />
          )}
          <MoreEntry
            icon={<Settings className="size-5" />}
            label={t("settings")}
            active={viewMode === "settings"}
            onClick={() => pick("settings")}
          />
        </ul>
      </Sheet>
      {mail.dialog}
      {visibleTabs.includes("chat") && chat.dialog}
      {visibleTabs.includes("tasks") && tasks.dialog}
    </nav>
  );
}

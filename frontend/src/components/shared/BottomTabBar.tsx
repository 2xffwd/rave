"use client";

import { Mail, Calendar, Users, Search, PenSquare, ListTodo, MessageCircle, FolderClosed } from "lucide-react";
import { useFilesEnabled } from "@/hooks/useFiles";
import { useUiStore } from "@/stores/useUiStore";
import { useMobileNav } from "@/hooks/useMobileNav";
import { useOpenOldestUnread } from "@/hooks/useNavBadges";
import { useDisplayPreferences, parseMobileNavTabs } from "@/hooks/useDisplayPreferences";
import { useComposeStore } from "@/stores/useComposeStore";
import { useIsCompactDesktop } from "@/hooks/useMediaQuery";
import { useIsMobile } from "@/hooks/useIsMobile";
import { cn } from "@/lib/utils";
import { useTranslations } from "@/lib/i18n";
import { useChatConnected } from "@/hooks/useChat";
import { showChatList, useOpenNextUnreadChat } from "@/hooks/useChatBadge";
import { NavBadge, useNavItemMenu, type NavMenuItem } from "@/components/shared/NavBadge";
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

const OPTIONAL_TAB_ORDER = ["calendar", "contacts", "tasks", "files", "search", "compose"] as const;

type OptionalTab = (typeof OPTIONAL_TAB_ORDER)[number];

function tabIcon(tab: string) {
  switch (tab) {
    case "mail": return <Mail className="size-5" />;
    case "calendar": return <Calendar className="size-5" />;
    case "contacts": return <Users className="size-5" />;
    case "tasks": return <ListTodo className="size-5" />;
    case "files": return <FolderClosed className="size-5" />;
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
  chat: "chat",
  search: "search",
  compose: "compose",
} as const;

/**
 * The tabs the mobile bar shows: Mail first, then the optional ones in a fixed order.
 * With Mail alone the bar has nothing to switch between and is not shown.
 *
 * The compact desktop layout (a foldable's inner screen, a small tablet; see
 * lib/breakpoints) has the bar instead of the nav rail and no floating button
 * (a message is always open beside the list, and the phone's button turns
 * into Reply), so Compose is always a tab there, in the middle.
 */
export function useBottomTabs(): string[] {
  const compact = useIsCompactDesktop();
  const { data: prefs } = useDisplayPreferences();
  const enabledTabs = parseMobileNavTabs(prefs?.mobile_nav_tabs);
  const mobileCompose = prefs?.mobile_compose ?? "fab";
  const chat = useChatConnected();
  const files = useFilesEnabled();
  const visibleTabs: string[] = chat ? ["mail", "chat"] : ["mail"];
  for (const tab of OPTIONAL_TAB_ORDER) {
    if (tab === "compose") {
      if (mobileCompose === "tab") visibleTabs.push("compose");
    } else if (tab === "files" && !files) {
      continue;
    } else if (enabledTabs.includes(tab as OptionalTab)) {
      visibleTabs.push(tab);
    }
  }
  if (compact && !visibleTabs.includes("compose")) {
    visibleTabs.splice(Math.ceil(visibleTabs.length / 2), 0, "compose");
  }
  return visibleTabs;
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
      className={cn(
        "flex flex-1 flex-col items-center justify-center gap-0.5 py-2 text-[10px] font-medium transition-colors",
        active ? "text-primary" : "text-muted-foreground hover:text-foreground",
      )}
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

export function BottomTabBar() {
  const t = useTranslations("nav");
  const tabLabel = (tab: string) => (tab in TAB_LABELS ? t(TAB_LABELS[tab as keyof typeof TAB_LABELS]) : tab);
  const viewMode = useUiStore((s) => s.viewMode);
  const setViewMode = useUiStore((s) => s.setViewMode);
  const setSearchActive = useUiStore((s) => s.setSearchActive);
  const { navigateTo } = useMobileNav();
  const isMobile = useIsMobile();
  const openCompose = useComposeStore((s) => s.openCompose);

  const visibleTabs = useBottomTabs();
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
        // Unread mail: the oldest unread opens (repeated taps work through it).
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
        setViewMode("mail");
        navigateTo("list");
        setSearchActive(true);
        break;
      case "compose":
        openCompose();
        break;
    }
  };

  const isActive = (tab: string) => {
    if (tab === "mail") return viewMode === "mail";
    if (tab === "calendar") return viewMode === "calendar";
    if (tab === "contacts") return viewMode === "contacts";
    if (tab === "tasks") return viewMode === "tasks";
    if (tab === "files") return viewMode === "files";
    if (tab === "chat") return viewMode === "chat";
    // search and compose are never highlighted as active destinations
    return false;
  };

  if (visibleTabs.length < 2) return null;

  return (
    <nav
      className="lg:hidden fixed bottom-0 left-0 right-0 z-20 flex items-stretch border-t border-border bg-background"
      style={{ paddingBottom: "env(safe-area-inset-bottom)" }}
      aria-label={t("bottomNavigation")}
    >
      {visibleTabs.map((tab) => (
        <Tab
          key={tab}
          icon={tabIcon(tab)}
          label={tabLabel(tab)}
          active={isActive(tab)}
          badge={badges[tab]}
          onClick={() => handleTab(tab)}
        />
      ))}
      {mail.dialog}
      {visibleTabs.includes("chat") && chat.dialog}
      {visibleTabs.includes("tasks") && tasks.dialog}
    </nav>
  );
}

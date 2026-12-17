"use client";

import { useCallback, type MouseEvent } from "react";
import {
  Mail,
  PenSquare,
  Users,
  Calendar,
  ListTodo,
  MessageCircle,
  Settings,
  FolderClosed,
  NotebookPen,
  Moon,
  Search,
  Sun,
} from "lucide-react";
import { Tooltip } from "radix-ui";
import { runThemeSpreadTransition } from "@/lib/motion/theme-spread";
import { cn } from "@/lib/utils";
import { useComposeStore } from "@/stores/useComposeStore";
import { useUiStore } from "@/stores/useUiStore";
import { useUpdateDisplayPreferences } from "@/hooks/useDisplayPreferences";
import { useOpenOldestUnread } from "@/hooks/useNavBadges";
import { ConnectionStatus } from "@/components/shared/ConnectionStatus";
import { useWsStatus } from "@/lib/ws-context";
import { useTranslations } from "@/lib/i18n";
import { useChatConnected } from "@/hooks/useChat";
import { showChatList, useOpenNextUnreadChat } from "@/hooks/useChatBadge";
import { NavBadge, useNavItemMenu, type NavMenuItem } from "@/components/shared/NavBadge";
import { useChatNavBadge, useMailNavBadge } from "@/components/shared/NavMarkRead";
import { CalendarDot, useCalendarNavBadge } from "@/components/shared/CalendarNavBadge";
import { useOpenNextChangedBoard, useTasksNavBadge } from "@/components/shared/TasksNavBadge";
import { useFilesEnabled } from "@/hooks/useFiles";
import { useNotebookEnabled } from "@/hooks/useNotebook";
import { DEFAULT_VIEW, viewToHash, type ViewMode } from "@/lib/urlState";

type NavButtonClickEvent = MouseEvent<Element>;

/**
 * The app's address of a product: the page with its hash route ("/mail#/files"),
 * for the rail's links, so Ctrl/Cmd-click, Shift-click and middle-click open it
 * in a new window or tab that starts right there.
 */
export function productHref(view: ViewMode): string {
  return `${process.env.NEXT_PUBLIC_BASE_PATH || ""}/mail${viewToHash({ ...DEFAULT_VIEW, viewMode: view })}`;
}

/** A click the browser should handle itself (a new window or tab, a download), not the app. */
export function isNewWindowClick(e: Pick<MouseEvent, "button" | "metaKey" | "ctrlKey" | "shiftKey" | "altKey">): boolean {
  return e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey;
}

function NavButton({
  icon,
  label,
  active,
  disabled,
  onClick,
  badge = 0,
  dot = null,
  menu,
  href,
}: {
  icon: React.ReactNode;
  label: string;
  active?: boolean;
  disabled?: boolean;
  onClick?: (event: NavButtonClickEvent) => void;
  /** Unread count on the icon (the label should say it too). */
  badge?: number;
  /** The Calendar icon's dot: a meeting in progress or starting soon. */
  dot?: "now" | "soon" | null;
  /** The icon's own menu (right-click, long press, Shift+F10). */
  menu?: NavMenuItem[];
  /**
   * A product: a link to it, so a modified or middle click opens it in a new
   * window (the browser's own handling); a plain click still runs `onClick` here.
   */
  href?: string;
}) {
  const tc = useTranslations("common");
  const tooltipLabel = disabled ? tc("comingSoon", { label }) : label;
  const shouldAnimate = useUiStore((s) => s.effectiveAnimationMode) !== "off";
  const itemMenu = useNavItemMenu(menu);
  const className = cn(
    "relative flex size-10 items-center justify-center rounded-lg transition-colors",
    disabled
      ? "cursor-not-allowed text-sidebar-foreground/30"
      : "text-sidebar-foreground/70 hover:bg-sidebar-foreground/10 active:bg-sidebar-foreground/15 hover:text-sidebar-foreground",
    active && "bg-sidebar-accent text-sidebar-foreground active:bg-sidebar-accent/80",
  );
  const content = (
    <>
      {icon}
      <NavBadge count={badge} />
      <CalendarDot state={dot} />
    </>
  );

  return (
    <Tooltip.Root>
      <Tooltip.Trigger asChild>
        {href ? (
          <a
            href={href}
            draggable={false}
            {...itemMenu.triggerProps}
            onClick={(e) => {
              // Ctrl/Cmd, Shift, Alt: the browser opens the link (new window, tab).
              if (isNewWindowClick(e)) return;
              e.preventDefault();
              if (itemMenu.consumeLongPress()) return;
              onClick?.(e);
            }}
            onKeyDown={(e) => {
              itemMenu.triggerProps.onKeyDown?.(e);
              // Space works as it did on the button (Enter follows the link's click).
              if (!e.defaultPrevented && e.key === " ") {
                e.preventDefault();
                onClick?.(e as unknown as NavButtonClickEvent);
              }
            }}
            aria-label={tooltipLabel}
            aria-current={active ? "page" : undefined}
            className={className}
          >
            {content}
          </a>
        ) : (
          <button
            type="button"
            {...itemMenu.triggerProps}
            onClick={(e) => {
              if (itemMenu.consumeLongPress()) return;
              onClick?.(e);
            }}
            aria-label={tooltipLabel}
            aria-current={active ? "page" : undefined}
            className={className}
          >
            {content}
          </button>
        )}
      </Tooltip.Trigger>
      {itemMenu.menu}
      <Tooltip.Portal>
        <Tooltip.Content
          side="right"
          sideOffset={8}
          className={cn(
            "rounded-md bg-popover px-2.5 py-1.5 text-xs font-medium text-popover-foreground shadow-md border border-border",
            shouldAnimate && "animate-in fade-in-0 zoom-in-95",
          )}
        >
          {tooltipLabel}
        </Tooltip.Content>
      </Tooltip.Portal>
    </Tooltip.Root>
  );
}

function useResolvedTheme() {
  const theme = useUiStore((s) => s.theme);
  if (theme === "system") {
    if (typeof window === "undefined") return "light";
    return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  }
  return theme;
}

const THEME_STORAGE_KEY = "rav-theme";

export function NavRail() {
  const t = useTranslations("nav");
  const { status: wsStatus, failCount: wsFailCount } = useWsStatus();
  const viewMode = useUiStore((s) => s.viewMode);
  const setViewMode = useUiStore((s) => s.setViewMode);
  const setTheme = useUiStore((s) => s.setTheme);
  const effectiveAnimationMode = useUiStore((s) => s.effectiveAnimationMode);
  const updatePrefs = useUpdateDisplayPreferences();
  const resolvedTheme = useResolvedTheme();
  // Only when chat is set up on this server and turned on (Settings → Chat).
  const chat = useChatConnected();
  const mail = useMailNavBadge();
  const openOldestUnread = useOpenOldestUnread();
  const openNextUnreadChat = useOpenNextUnreadChat();
  const calendar = useCalendarNavBadge();
  const chatBadge = useChatNavBadge();
  const tasks = useTasksNavBadge();
  const openNextChangedBoard = useOpenNextChangedBoard();
  // Files (FILES_ENABLED): only on servers that have them.
  const files = useFilesEnabled();
  // Notes (NOTES_ENABLED): likewise.
  const notes = useNotebookEnabled();

  const toggleTheme = useCallback((event: NavButtonClickEvent) => {
    const next = resolvedTheme === "dark" ? "light" : "dark";
    runThemeSpreadTransition({
      mode: effectiveAnimationMode,
      trigger: "explicit",
      origin: { x: event.clientX, y: event.clientY },
      applyTheme: () => setTheme(next),
      nextTheme: next,
    });
    localStorage.setItem(THEME_STORAGE_KEY, next);
    updatePrefs.mutate({ theme: next });
  }, [effectiveAnimationMode, resolvedTheme, setTheme, updatePrefs]);


  return (
    <Tooltip.Provider delayDuration={400}>
      {/* From lg: only; phones and the compact desktop layout have the bottom tab bar. */}
      <div className="relative hidden lg:flex h-full w-14 flex-col items-center border-r border-border bg-sidebar py-3">
        {/* Top actions */}
        <div className="flex flex-col items-center gap-1">
          {/* Global search (Ctrl/⌘+K, /): everything at once. */}
          <NavButton
            icon={<Search className="size-5" />}
            label={t("searchEverything")}
            onClick={() => useUiStore.getState().setGlobalSearchOpen(true)}
          />
          <NavButton
            icon={<Mail className="size-5" />}
            label={mail.label}
            active={viewMode === "mail"}
            href={productHref("mail")}
            onClick={() => {
              // From elsewhere: Mail as it was left. In Mail, unread mail: the oldest unread opens
              // (repeated clicks work through it).
              void ((mail.unread ?? 0) > 0 ? openOldestUnread() : Promise.resolve(false)).then((opened) => {
                if (!opened) setViewMode("mail");
              });
            }}
            badge={mail.unread}
            menu={mail.items}
          />
          {mail.dialog}
          {/* Compose - primary action, visually distinct from nav destinations */}
          <Tooltip.Root>
            <Tooltip.Trigger asChild>
              <button
                type="button"
                onClick={() => useComposeStore.getState().openCompose()}
                aria-label={t("composeNewMessage")}
                className="group my-1 flex size-10 items-center justify-center rounded-full bg-primary/15 text-primary transition-colors hover:bg-primary/25 active:bg-primary/30"
              >
                <PenSquare className="size-5" />
              </button>
            </Tooltip.Trigger>
            <Tooltip.Portal>
              <Tooltip.Content
                side="right"
                sideOffset={8}
                className={cn(
                  "rounded-md bg-popover px-2.5 py-1.5 text-xs font-medium text-popover-foreground shadow-md border border-border",
                  effectiveAnimationMode !== "off" && "animate-in fade-in-0 zoom-in-95",
                )}
              >
                {t("composeNewMessageShortcut")}
              </Tooltip.Content>
            </Tooltip.Portal>
          </Tooltip.Root>
          {/* Mail above the line; the other apps (contacts, calendar, tasks) below it. */}
          <div aria-hidden className="my-1.5 h-px w-8 bg-border" />
          <NavButton
            icon={<Users className="size-5" />}
            label={t("contacts")}
            active={viewMode === "contacts"}
            href={productHref("contacts")}
            onClick={() => setViewMode(viewMode === "contacts" ? "mail" : "contacts")}
          />
          <NavButton
            icon={<Calendar className="size-5" />}
            label={calendar.label}
            active={viewMode === "calendar"}
            href={productHref("calendar")}
            onClick={() => setViewMode(viewMode === "calendar" ? "mail" : "calendar")}
            dot={calendar.state}
            menu={calendar.items}
          />
          <NavButton
            icon={<ListTodo className="size-5" />}
            label={tasks.label}
            active={viewMode === "tasks"}
            href={productHref("tasks")}
            onClick={() => {
              // Changed cards on shared boards: in Tasks, the next board with changes opens (repeated clicks go through them).
              if (tasks.unread > 0 && openNextChangedBoard()) return;
              setViewMode(viewMode === "tasks" ? "mail" : "tasks");
            }}
            badge={tasks.unread}
            menu={tasks.items}
          />
          {tasks.dialog}
          {files && (
            <NavButton
              icon={<FolderClosed className="size-5" />}
              label={t("files")}
              active={viewMode === "files"}
              href={productHref("files")}
              onClick={() => setViewMode(viewMode === "files" ? "mail" : "files")}
            />
          )}
          {notes && (
            <NavButton
              icon={<NotebookPen className="size-5" />}
              label={t("notes")}
              active={viewMode === "notes"}
              href={productHref("notes")}
              onClick={() => setViewMode(viewMode === "notes" ? "mail" : "notes")}
            />
          )}
          {chat && (
            <NavButton
              icon={<MessageCircle className="size-5" />}
              label={chatBadge.label}
              active={viewMode === "chat"}
              href={productHref("chat")}
              onClick={() => {
                // From elsewhere: the chat list, no chat open (nothing read until one is picked).
                // In chat, unread chats: the one waiting longest opens (repeated clicks work through them).
                if (chatBadge.unread > 0 && openNextUnreadChat()) return;
                if (viewMode === "chat") setViewMode("mail");
                else showChatList();
              }}
              badge={chatBadge.unread}
              menu={chatBadge.items}
            />
          )}
          {chat && chatBadge.dialog}
        </div>

        {/* Spacer */}
        <div className="flex-1" />

        <ConnectionStatus status={wsStatus} failCount={wsFailCount} />

        {/* Bottom actions */}
        <div className="flex flex-col items-center gap-1">
          <NavButton
            icon={
              resolvedTheme === "dark" ? (
                <Sun className="size-5" />
              ) : (
                <Moon className="size-5" />
              )
            }
            label={resolvedTheme === "dark" ? t("lightMode") : t("darkMode")}
            onClick={toggleTheme}
          />
          {/* Keyboard shortcuts and sign-out live under Settings → Account. */}
          <NavButton
            icon={<Settings className="size-5" />}
            label={t("settings")}
            active={viewMode === "settings"}
            href={productHref("settings")}
            onClick={() => setViewMode(viewMode === "settings" ? "mail" : "settings")}
          />
        </div>

      </div>
    </Tooltip.Provider>
  );
}

"use client";

import { useEffect } from "react";
import { useFolders } from "@/hooks/useFolders";
import { useIdentities } from "@/hooks/useIdentities";
import { useListTitle } from "@/hooks/useFolderSources";
import { useAuthStore } from "@/stores/useAuthStore";
import { useCalendarStore } from "@/stores/useCalendarStore";
import { useUiStore, type WindowPlace } from "@/stores/useUiStore";
import { setFaviconBadge, totalUnread } from "@/lib/unreadBadge";
import { useTranslations } from "@/lib/i18n";
import { reportUnreadToApp } from "@/lib/nativeBridge";
import { useChatUnread } from "@/hooks/useChatBadge";
import { formatDayHeader, formatMonthYear, isoWeek } from "@/components/calendar/calendarUtils";

/** The most the place part of the title (before the owner) takes. */
export const TITLE_PLACE_MAX = 60;

/** `s` cut to `max` characters, ending in "…" when cut. */
export function truncateTitle(s: string, max: number): string {
  const chars = [...s];
  if (chars.length <= max) return s;
  return `${chars.slice(0, Math.max(0, max - 1)).join("").trimEnd()}…`;
}

/**
 * What the window title says is open: "Anna Berg · Chat", or the product
 * alone; the label is cut so the whole stays within TITLE_PLACE_MAX.
 */
export function titlePlace(label: string | null | undefined, product: string, max = TITLE_PLACE_MAX): string {
  const l = label?.trim();
  if (!l) return truncateTitle(product, max);
  const suffix = ` · ${product}`;
  return `${truncateTitle(l, Math.max(1, max - [...suffix].length))}${suffix}`;
}

/** The whole window title: "(3) Inbox – Anna Berg". */
export function windowTitle(unread: number, place: string, owner: string, installed = false): string {
  const title = `${unread > 0 ? `(${unread}) ` : ""}${place} – ${owner}`;
  return installed ? `${APP_NAME} · ${title}` : title;
}

/**
 * The installed app's name (manifest `name`). Chrome shows only this in a lone
 * app window's title bar, unless the page's title starts with it.
 */
export const APP_NAME = "Rave Mail";

/** Whether Rave runs as an installed app (its own window), not in a browser tab. */
export function isInstalledApp(): boolean {
  if (typeof window === "undefined" || !window.matchMedia) return false;
  return ["standalone", "window-controls-overlay", "minimal-ui"].some((m) => window.matchMedia(`(display-mode: ${m})`).matches);
}

/**
 * The open view names where it is, for the window title (the chat's name, the
 * folder, the board); null: only the product's name. Cleared when the view goes.
 */
export function useWindowPlace(view: WindowPlace["view"], label: string | null | undefined) {
  const setWindowPlace = useUiStore((s) => s.setWindowPlace);
  const l = label?.trim() || null;
  useEffect(() => {
    setWindowPlace(l ? { view, label: l } : null);
  }, [view, l, setWindowPlace]);
  useEffect(
    () => () => {
      if (useUiStore.getState().windowPlace?.view === view) setWindowPlace(null);
    },
    [view, setWindowPlace],
  );
}

/** The calendar's view and period: "December 2026", "Week 51, December 2026", "Tuesday, December 15, 2026". */
function useCalendarLabel(active: boolean): string | null {
  const date = useCalendarStore((s) => s.selectedDate);
  const mode = useCalendarStore((s) => s.viewMode);
  const t = useTranslations("calendar");
  if (!active) return null;
  if (mode === "day") return formatDayHeader(date);
  if (mode === "week") return `${t("weekNumberTitle", { week: isoWeek(date) })}, ${formatMonthYear(date)}`;
  return formatMonthYear(date);
}

/**
 * Window title: where you are and whose it is. Shows the unread count of all subscribed folders (except spam, trash, drafts and sent),
 * plus unread chat messages as the Chat icon counts them, as one number in the tab title, as a badge on the favicon and on
 * the installed app's icon (the server's push payloads count the same).
 */
export function useDocumentTitle() {
  const { data } = useFolders();
  const { data: identities } = useIdentities();
  const chatUnread = useChatUnread();
  const accountEmail = useAuthStore((s) => s.activeAccount()?.email);
  const viewMode = useUiStore((s) => s.viewMode);
  const windowPlace = useUiStore((s) => s.windowPlace);
  const listTitle = useListTitle();
  const calendarLabel = useCalendarLabel(viewMode === "calendar");
  // Also re-renders on a change of language, so the title follows it.
  const tn = useTranslations("nav");

  // "(3) Inbox – Anna Berg", "Projects · Files – Anna Berg": what is open, and whose mail
  // (the default identity's name, else the account), as the window title of the installed app.
  const owner =
    identities?.find((i) => i.is_default)?.display_name || identities?.[0]?.display_name || accountEmail || "Rave";
  const label = viewMode === "calendar" ? calendarLabel : windowPlace?.view === viewMode ? windowPlace.label : null;
  const place = viewMode === "mail" ? truncateTitle(listTitle, TITLE_PLACE_MAX) : titlePlace(label, tn(viewMode));

  useEffect(() => {
    const unread = (data ? totalUnread(data.folders) : 0) + chatUnread;
    document.title = windowTitle(unread, place, owner, isInstalledApp());
    setFaviconBadge(unread);
    // Count on the installed app's icon, where the platform supports it
    // (Windows, macOS, ChromeOS; Android only shows a dot for notifications).
    const nav = navigator as Navigator & {
      setAppBadge?: (n?: number) => Promise<void>;
      clearAppBadge?: () => Promise<void>;
    };
    if (unread > 0) nav.setAppBadge?.(unread).catch(() => {});
    else nav.clearAppBadge?.().catch(() => {});
    // The Android app badges its icon from this (only once the folders are loaded).
    if (data) reportUnreadToApp(unread);
  }, [data, chatUnread, place, owner]);
}

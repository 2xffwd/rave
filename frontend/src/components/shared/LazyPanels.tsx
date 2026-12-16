"use client";

/**
 * The calendar, contacts, tasks, settings, composer, command palette and global search, loaded on
 * first use instead of with the mail view: together they (with TipTap, cmdk
 * and the calendar code) made up much of the JavaScript the first paint
 * waited for. After the mail view has loaded they are fetched in the
 * background, so opening one is still instant.
 */

import dynamic from "next/dynamic";
import { useEffect, useState } from "react";
import { useUiStore } from "@/stores/useUiStore";
import { useComposeStore } from "@/stores/useComposeStore";

/**
 * A part of the app loaded on first use, tried again until it comes: loaded while
 * the server restarts (a proxy answering 502), the import failed once and the
 * view kept its spinner for good. Waits 1, 2, 4 … up to 15 s between tries, and
 * tries at once when the browser comes back online or the tab is shown again.
 * A chunk the server no longer has (a new version was deployed) reloads the
 * page once, so the new version's files are used.
 */
export function retryImport<T>(load: () => Promise<T>): () => Promise<T> {
  return () =>
    new Promise<T>((resolve) => {
      let wait = 1000;
      let timer: ReturnType<typeof setTimeout> | undefined;
      const again = () => {
        if (timer) clearTimeout(timer);
        timer = undefined;
        attempt();
      };
      const done = () => {
        if (typeof window === "undefined") return;
        window.removeEventListener("online", again);
        document.removeEventListener("visibilitychange", onVisible);
      };
      const onVisible = () => {
        if (document.visibilityState === "visible" && timer) again();
      };
      const attempt = () => {
        load().then(
          (v) => {
            done();
            resolve(v);
          },
          (e: unknown) => {
            const msg = String((e as Error)?.message ?? e);
            if (/Loading chunk .* failed|ChunkLoadError/.test(msg) && /404/.test(msg) && typeof window !== "undefined" && !sessionStorage.getItem("rave.chunkReload")) {
              sessionStorage.setItem("rave.chunkReload", "1");
              window.location.reload();
              return;
            }
            timer = setTimeout(again, wait);
            wait = Math.min(wait * 2, 15_000);
          },
        );
      };
      if (typeof window !== "undefined") {
        window.addEventListener("online", again);
        document.addEventListener("visibilitychange", onVisible);
      }
      attempt();
    });
}

const loadCalendar = retryImport(() => import("@/components/calendar/CalendarPanel").then((m) => m.CalendarPanel));
const loadContacts = retryImport(() => import("@/components/contacts/ContactsPanel").then((m) => m.ContactsPanel));
const loadTasks = retryImport(() => import("@/components/tasks/TasksPanel").then((m) => m.TasksPanel));
const loadFiles = retryImport(() => import("@/components/files/FilesPanel").then((m) => m.FilesPanel));
const loadNotes = retryImport(() => import("@/components/notebook/NotesPanel").then((m) => m.NotesPanel));
const loadChat = retryImport(() => import("@/components/chat/ChatPanel").then((m) => m.ChatPanel));
const loadSettings = retryImport(() => import("@/components/settings/SettingsPanel").then((m) => m.SettingsPanel));
const loadCompose = retryImport(() => import("@/components/mail/ComposeDialog").then((m) => m.ComposeDialog));
const loadPalette = retryImport(() => import("@/components/shared/CommandPalette").then((m) => m.CommandPalette));
const loadGlobalSearch = retryImport(() => import("@/components/shared/GlobalSearch").then((m) => m.GlobalSearch));

function PanelLoading() {
  return (
    <div className="flex h-full w-full items-center justify-center">
      <div className="size-6 animate-spin rounded-full border-2 border-muted border-t-primary" />
    </div>
  );
}

export const CalendarPanel = dynamic(loadCalendar, { ssr: false, loading: PanelLoading });
export const ContactsPanel = dynamic(loadContacts, { ssr: false, loading: PanelLoading });
export const TasksPanel = dynamic(loadTasks, { ssr: false, loading: PanelLoading });
export const FilesPanel = dynamic(loadFiles, { ssr: false, loading: PanelLoading });
export const NotesPanel = dynamic(loadNotes, { ssr: false, loading: PanelLoading });
export const ChatPanel = dynamic(loadChat, { ssr: false, loading: PanelLoading });
export const SettingsPanel = dynamic(loadSettings, { ssr: false, loading: PanelLoading });
const ComposeDialogImpl = dynamic(loadCompose, { ssr: false });
const CommandPaletteImpl = dynamic(loadPalette, { ssr: false });
const GlobalSearchImpl = dynamic(loadGlobalSearch, { ssr: false });

/** Mounted from its first opening on (so closing animations and state still work). */
function useOpenedOnce(open: boolean): boolean {
  const [opened, setOpened] = useState(open);
  if (open && !opened) setOpened(true);
  return opened || open;
}

export function ComposeDialog() {
  const opened = useOpenedOnce(useComposeStore((s) => s.isOpen));
  return opened ? <ComposeDialogImpl /> : null;
}

export function CommandPalette() {
  const opened = useOpenedOnce(useUiStore((s) => s.commandPaletteOpen));
  return opened ? <CommandPaletteImpl /> : null;
}

export function GlobalSearch() {
  const opened = useOpenedOnce(useUiStore((s) => s.globalSearchOpen));
  return opened ? <GlobalSearchImpl /> : null;
}

/** Fetch the lazy panels' code once the page has settled. */
export function usePreloadLazyPanels(delayMs = 4000): void {
  useEffect(() => {
    const timer = setTimeout(() => {
      for (const load of [loadCompose, loadPalette, loadGlobalSearch, loadCalendar, loadContacts, loadTasks, loadSettings]) {
        void load().catch(() => {});
      }
    }, delayMs);
    return () => clearTimeout(timer);
  }, [delayMs]);
}

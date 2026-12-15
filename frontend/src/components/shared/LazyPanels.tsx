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

const loadCalendar = () => import("@/components/calendar/CalendarPanel").then((m) => m.CalendarPanel);
const loadContacts = () => import("@/components/contacts/ContactsPanel").then((m) => m.ContactsPanel);
const loadTasks = () => import("@/components/tasks/TasksPanel").then((m) => m.TasksPanel);
const loadFiles = () => import("@/components/files/FilesPanel").then((m) => m.FilesPanel);
const loadChat = () => import("@/components/chat/ChatPanel").then((m) => m.ChatPanel);
const loadSettings = () => import("@/components/settings/SettingsPanel").then((m) => m.SettingsPanel);
const loadCompose = () => import("@/components/mail/ComposeDialog").then((m) => m.ComposeDialog);
const loadPalette = () => import("@/components/shared/CommandPalette").then((m) => m.CommandPalette);
const loadGlobalSearch = () => import("@/components/shared/GlobalSearch").then((m) => m.GlobalSearch);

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

"use client";

import type { ReactNode } from "react";
import {
  CalendarDays,
  CalendarPlus,
  Compass,
  FilePlus,
  FileSpreadsheet,
  FileText,
  FolderClosed,
  Inbox,
  Keyboard,
  ListPlus,
  ListTodo,
  Mail,
  MailOpen,
  MessageCircle,
  MessageSquarePlus,
  Moon,
  PenSquare,
  Presentation,
  Search,
  Send,
  Settings,
  Sun,
  TextSearch,
  Trash2,
  Upload,
  UserPlus,
  NotebookPen,
  CalendarCheck,
  Users,
} from "lucide-react";
import { useDemo } from "@/components/shared/DemoLocked";
import { useMailNavBadge, type NavBadgeState } from "@/components/shared/NavMarkRead";
import { useChatConnected } from "@/hooks/useChat";
import { useEditFile } from "@/hooks/useEditor";
import { useFilesEnabled } from "@/hooks/useFiles";
import { useNotebookEnabled } from "@/hooks/useNotebook";
import { useSettingsRequirements } from "@/hooks/useSettingsRequirements";
import { focusMailSearch, goToView, openSettingsTab, runViewAction } from "@/lib/crossView";
import { useTranslations } from "@/lib/i18n";
import { EN_MESSAGES } from "@/lib/i18n/messages";
import { NEW_FILE_KINDS, type NewFileType } from "@/lib/newFiles";
import { availableGroups } from "@/lib/settingsRegistry";
import type { ShortcutAction } from "@/lib/shortcuts/presets";
import { useCalendarStore } from "@/stores/useCalendarStore";
import { useChatNewStore } from "@/stores/useChatNewStore";
import { useComposeStore } from "@/stores/useComposeStore";
import { useUiStore } from "@/stores/useUiStore";

/**
 * The command palette's commands (Ctrl/⌘+P). Each one works from any view:
 * one that belongs to a product goes there first and acts once it is on
 * screen (lib/crossView). Commands this server or account cannot run (chat
 * not set up, no Files, the demo's locks) are left out.
 */

export type PaletteGroup = "create" | "actions" | "navigate" | "settings";

/** Commands with their own label and keywords in commandPalette.labels / .keywords. */
type CommandKey = keyof (typeof EN_MESSAGES)["commandPalette"]["labels"];

export interface PaletteCommand {
  id: string;
  group: PaletteGroup;
  label: string;
  /** Other words that find it, in the language shown and in English. */
  keywords: string[];
  icon: ReactNode;
  /** Its key in the shortcut set in use, if it has one. */
  shortcut?: ShortcutAction;
  run: () => void;
}

const splitKeywords = (s: string | undefined) =>
  (s ?? "")
    .split(",")
    .map((k) => k.trim())
    .filter(Boolean);

const NEW_FILE: Record<NewFileType, { key: CommandKey; action: "files.newDocument" | "files.newSpreadsheet" | "files.newPresentation"; icon: ReactNode }> = {
  document: { key: "newDocument", action: "files.newDocument", icon: <FilePlus className="size-4" /> },
  spreadsheet: { key: "newSpreadsheet", action: "files.newSpreadsheet", icon: <FileSpreadsheet className="size-4" /> },
  presentation: { key: "newPresentation", action: "files.newPresentation", icon: <Presentation className="size-4" /> },
};

function goToFolder(folder: string) {
  goToView("mail");
  useUiStore.getState().setActiveFolder(folder);
}

/** The commands available now, in the order the palette lists them. */
export function usePaletteCommands({ toggleTheme, dark }: { toggleTheme: () => void; dark: boolean }): {
  commands: PaletteCommand[];
  /** Mark all as read asks first: its dialog, rendered by the palette. */
  mailBadge: NavBadgeState;
} {
  const t = useTranslations("commandPalette");
  const files = useFilesEnabled();
  const notes = useNotebookEnabled();
  const chat = useChatConnected();
  const demo = useDemo();
  const { editorOf } = useEditFile();
  const has = useSettingsRequirements();
  const mailBadge = useMailNavBadge();
  const en = EN_MESSAGES.commandPalette;

  const commands: PaletteCommand[] = [];
  const add = (
    key: CommandKey,
    group: PaletteGroup,
    icon: ReactNode,
    run: () => void,
    shortcut?: ShortcutAction,
  ) => {
    const keywords = [...splitKeywords(t(`keywords.${key}`)), en.labels[key], ...splitKeywords(en.keywords[key])];
    commands.push({ id: key, group, label: t(`labels.${key}`), keywords, icon, shortcut, run });
  };

  // Create
  add("newMail", "create", <PenSquare className="size-4" />, () => useComposeStore.getState().openCompose(), "compose");
  add("newEvent", "create", <CalendarPlus className="size-4" />, () => {
    goToView("calendar");
    useCalendarStore.getState().openEventForm();
  });
  add("newTask", "create", <ListPlus className="size-4" />, () => void runViewAction("tasks.new"));
  add("newContact", "create", <UserPlus className="size-4" />, () => void runViewAction("contacts.new"));
  if (chat) {
    add("newChat", "create", <MessageSquarePlus className="size-4" />, () => {
      useChatNewStore.getState().open("new");
      goToView("chat");
    });
  }
  // New documents and Upload: with Files on, not in the demo (both locked there),
  // and the documents only of the kinds whose editor works here.
  if (files && !demo) {
    for (const kind of NEW_FILE_KINDS) {
      if (!editorOf(`new.${kind.ext}`)) continue;
      const c = NEW_FILE[kind.type];
      add(c.key, "create", c.icon, () => void runViewAction(c.action));
    }
    add("uploadFiles", "create", <Upload className="size-4" />, () => void runViewAction("files.upload"));
  }

  if (notes) {
    add("newNote", "create", <NotebookPen className="size-4" />, () => void runViewAction("notes.new"));
    add("todaysNote", "create", <CalendarCheck className="size-4" />, () => void runViewAction("notes.today"));
  }

  // Actions
  add("searchMail", "actions", <TextSearch className="size-4" />, () => void focusMailSearch(), "search");
  add("searchEverything", "actions", <Search className="size-4" />, () => useUiStore.getState().setGlobalSearchOpen(true), "globalSearch");
  const markAll = mailBadge.items[0];
  if (markAll && !markAll.disabled) add("markAllMailRead", "actions", <MailOpen className="size-4" />, () => markAll.onSelect());
  add("toggleTheme", "actions", dark ? <Sun className="size-4" /> : <Moon className="size-4" />, toggleTheme);
  add("keyboardShortcuts", "actions", <Keyboard className="size-4" />, () => useUiStore.getState().setShortcutsOpen(true), "help");

  // Navigate
  add("goToMail", "navigate", <Mail className="size-4" />, () => goToView("mail"), "goMail");
  add("goToInbox", "navigate", <Inbox className="size-4" />, () => goToFolder("INBOX"), "goInbox");
  add("goToSent", "navigate", <Send className="size-4" />, () => goToFolder("Sent"), "goSent");
  add("goToDrafts", "navigate", <FileText className="size-4" />, () => goToFolder("Drafts"), "goDrafts");
  add("goToTrash", "navigate", <Trash2 className="size-4" />, () => goToFolder("Trash"));
  if (chat) add("goToChat", "navigate", <MessageCircle className="size-4" />, () => goToView("chat"));
  if (files) add("goToFiles", "navigate", <FolderClosed className="size-4" />, () => goToView("files"));
  if (notes) {
    add("goToNotes", "navigate", <NotebookPen className="size-4" />, () => goToView("notes"));
    add("jumpToNote", "navigate", <Compass className="size-4" />, () => void runViewAction("notes.jump"), "noteJump");
  }
  add("goToCalendar", "navigate", <CalendarDays className="size-4" />, () => goToView("calendar"), "goCalendar");
  add("goToContacts", "navigate", <Users className="size-4" />, () => goToView("contacts"), "goContacts");
  add("goToTasks", "navigate", <ListTodo className="size-4" />, () => goToView("tasks"));
  add("goToSettings", "navigate", <Settings className="size-4" />, () => goToView("settings"));

  // Settings: each section this account has, by name.
  const settingsWords = [...splitKeywords(t("keywords.settingsSection")), ...splitKeywords(en.keywords.settingsSection)];
  const enTabs = EN_MESSAGES.settings.tabs as Record<string, string>;
  for (const group of availableGroups(has)) {
    for (const tab of group.tabs) {
      commands.push({
        id: `settings-${tab.id}`,
        group: "settings",
        label: t("settingsSection", { section: tab.label }),
        // The English name whole ("Settings › Accounts"): the filter wants the words in order.
        keywords: [group.label, ...settingsWords, en.settingsSection.replace("{section}", enTabs[tab.id] ?? tab.label)],
        icon: <Settings className="size-4" />,
        run: () => openSettingsTab(tab.id),
      });
    }
  }

  return { commands, mailBadge };
}

"use client";

import { Command } from "cmdk";
import {
  PenSquare,
  Inbox,
  Send,
  FileText,
  Trash2,
  Search,
  Moon,
  Sun,
  Settings,
  Users,
  Keyboard,
  ListTodo,
  FolderClosed,
} from "lucide-react";
import { useUiStore } from "@/stores/useUiStore";
import { useComposeStore } from "@/stores/useComposeStore";
import { useUpdateDisplayPreferences } from "@/hooks/useDisplayPreferences";
import { runThemeSpreadTransition } from "@/lib/motion/theme-spread";
import { Dialog } from "@/components/ui/Dialog";
import { useTranslations } from "@/lib/i18n";
import { useFilesEnabled } from "@/hooks/useFiles";

function useResolvedTheme() {
  const theme = useUiStore((s) => s.theme);
  if (theme === "system") {
    if (typeof window === "undefined") return "light";
    return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  }
  return theme;
}

const THEME_STORAGE_KEY = "rav-theme";

export function CommandPalette() {
  const t = useTranslations("commandPalette");
  const open = useUiStore((s) => s.commandPaletteOpen);
  const setOpen = useUiStore((s) => s.setCommandPaletteOpen);
  const setTheme = useUiStore((s) => s.setTheme);
  const effectiveAnimationMode = useUiStore((s) => s.effectiveAnimationMode);
  const updatePrefs = useUpdateDisplayPreferences();
  const resolvedTheme = useResolvedTheme();
  const files = useFilesEnabled();

  const runAndClose = (fn: () => void) => {
    fn();
    setOpen(false);
  };

  const toggleTheme = () => {
    const next = resolvedTheme === "dark" ? "light" : "dark";
    runThemeSpreadTransition({
      mode: effectiveAnimationMode,
      trigger: "explicit",
      applyTheme: () => setTheme(next),
      nextTheme: next,
    });
    localStorage.setItem(THEME_STORAGE_KEY, next);
    updatePrefs.mutate({ theme: next });
  };

  return (
    <Dialog
      open={open}
      onClose={() => setOpen(false)}
      title={t("title")}
      hideTitle
      mobile="center"
      // Top-aligned, so the list grows downwards under the search field.
      className="top-[20%] translate-y-0 overflow-hidden md:top-[20%] md:max-w-lg md:translate-y-0"
      bodyClassName="overflow-visible p-0"
      testId="command-palette-content-transition"
    >
      <Command className="flex flex-col" label={t("title")}>
        <div className="flex items-center border-b border-border px-3">
          <Search className="mr-2 size-4 shrink-0 text-muted-foreground" />
          <Command.Input
            placeholder={t("placeholder")}
            className="flex-1 bg-transparent py-3 text-sm outline-none placeholder:text-muted-foreground/50"
          />
        </div>
        <Command.List className="max-h-[min(480px,55vh)] overflow-y-auto p-2">
          <Command.Empty className="px-3 py-6 text-center text-sm text-muted-foreground">
            {t("noResults")}
          </Command.Empty>

          <Command.Group heading={t("actions")} className="[&_[cmdk-group-heading]]:px-2 [&_[cmdk-group-heading]]:py-1.5 [&_[cmdk-group-heading]]:text-xs [&_[cmdk-group-heading]]:font-medium [&_[cmdk-group-heading]]:text-muted-foreground">
            <CommandItem
              icon={<PenSquare className="size-4" />}
              onSelect={() => runAndClose(() => useComposeStore.getState().openCompose())}
            >
              {t("composeNewEmail")}
            </CommandItem>
            <CommandItem
              icon={<Search className="size-4" />}
              onSelect={() =>
                runAndClose(() => {
                  setTimeout(() => {
                    (document.querySelector("[data-search-input]") as HTMLElement)?.focus();
                  }, 0);
                })
              }
            >
              {t("searchEmails")}
            </CommandItem>
            <CommandItem
              icon={resolvedTheme === "dark" ? <Sun className="size-4" /> : <Moon className="size-4" />}
              onSelect={() => runAndClose(toggleTheme)}
            >
              {t("toggleDarkMode")}
            </CommandItem>
            <CommandItem
              icon={<Keyboard className="size-4" />}
              onSelect={() =>
                runAndClose(() => useUiStore.getState().setShortcutsOpen(true))
              }
            >
              {t("keyboardShortcuts")}
            </CommandItem>
          </Command.Group>

          <Command.Group heading={t("navigate")} className="[&_[cmdk-group-heading]]:px-2 [&_[cmdk-group-heading]]:py-1.5 [&_[cmdk-group-heading]]:text-xs [&_[cmdk-group-heading]]:font-medium [&_[cmdk-group-heading]]:text-muted-foreground">
            <CommandItem
              icon={<Inbox className="size-4" />}
              onSelect={() =>
                runAndClose(() => {
                  useUiStore.getState().setViewMode("mail");
                  useUiStore.getState().setActiveFolder("INBOX");
                })
              }
            >
              {t("goToInbox")}
            </CommandItem>
            <CommandItem
              icon={<Send className="size-4" />}
              onSelect={() =>
                runAndClose(() => {
                  useUiStore.getState().setViewMode("mail");
                  useUiStore.getState().setActiveFolder("Sent");
                })
              }
            >
              {t("goToSent")}
            </CommandItem>
            <CommandItem
              icon={<FileText className="size-4" />}
              onSelect={() =>
                runAndClose(() => {
                  useUiStore.getState().setViewMode("mail");
                  useUiStore.getState().setActiveFolder("Drafts");
                })
              }
            >
              {t("goToDrafts")}
            </CommandItem>
            <CommandItem
              icon={<Trash2 className="size-4" />}
              onSelect={() =>
                runAndClose(() => {
                  useUiStore.getState().setViewMode("mail");
                  useUiStore.getState().setActiveFolder("Trash");
                })
              }
            >
              {t("goToTrash")}
            </CommandItem>
            <CommandItem
              icon={<Settings className="size-4" />}
              onSelect={() =>
                runAndClose(() => useUiStore.getState().setViewMode("settings"))
              }
            >
              {t("openSettings")}
            </CommandItem>
            <CommandItem
              icon={<Users className="size-4" />}
              onSelect={() =>
                runAndClose(() => useUiStore.getState().setViewMode("contacts"))
              }
            >
              {t("openContacts")}
            </CommandItem>
            <CommandItem
              icon={<ListTodo className="size-4" />}
              onSelect={() =>
                runAndClose(() => useUiStore.getState().setViewMode("tasks"))
              }
            >
              {t("openTasks")}
            </CommandItem>
            {files && (
              <CommandItem
                icon={<FolderClosed className="size-4" />}
                onSelect={() => runAndClose(() => useUiStore.getState().setViewMode("files"))}
              >
                {t("openFiles")}
              </CommandItem>
            )}
          </Command.Group>
        </Command.List>
      </Command>
    </Dialog>
  );
}

function CommandItem({
  children,
  icon,
  onSelect,
}: {
  children: React.ReactNode;
  icon: React.ReactNode;
  onSelect: () => void;
}) {
  return (
    <Command.Item
      onSelect={onSelect}
      className="flex cursor-pointer items-center gap-3 rounded-lg px-3 py-2 text-sm text-foreground aria-selected:bg-accent aria-selected:text-accent-foreground"
    >
      <span className="text-muted-foreground">{icon}</span>
      {children}
    </Command.Item>
  );
}

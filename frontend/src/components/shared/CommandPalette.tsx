"use client";

import { useState } from "react";
import { Command } from "cmdk";
import { Search } from "lucide-react";
import { useUiStore } from "@/stores/useUiStore";
import { useUpdateDisplayPreferences } from "@/hooks/useDisplayPreferences";
import { runThemeSpreadTransition } from "@/lib/motion/theme-spread";
import { Dialog } from "@/components/ui/Dialog";
import { useTranslations } from "@/lib/i18n";
import { shortcutHint, useShortcutBindings } from "@/lib/shortcuts/useShortcutBindings";
import { usePaletteCommands, type PaletteCommand, type PaletteGroup } from "./paletteCommands";

function useResolvedTheme() {
  const theme = useUiStore((s) => s.theme);
  if (theme === "system") {
    if (typeof window === "undefined") return "light";
    return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  }
  return theme;
}

const THEME_STORAGE_KEY = "rav-theme";

const GROUPS: PaletteGroup[] = ["create", "actions", "navigate", "settings"];

const GROUP_CLASS =
  "[&_[cmdk-group-heading]]:px-2 [&_[cmdk-group-heading]]:py-1.5 [&_[cmdk-group-heading]]:text-xs [&_[cmdk-group-heading]]:font-medium [&_[cmdk-group-heading]]:text-muted-foreground";

/**
 * The command palette (Ctrl/⌘+P): every command works from any view (see
 * paletteCommands), with its key in the shortcut set in use. Settings
 * sections show up once something is typed.
 */
export function CommandPalette() {
  const t = useTranslations("commandPalette");
  const open = useUiStore((s) => s.commandPaletteOpen);
  const setOpen = useUiStore((s) => s.setCommandPaletteOpen);
  const setTheme = useUiStore((s) => s.setTheme);
  const effectiveAnimationMode = useUiStore((s) => s.effectiveAnimationMode);
  const updatePrefs = useUpdateDisplayPreferences();
  const resolvedTheme = useResolvedTheme();
  const bindings = useShortcutBindings();
  const [search, setSearch] = useState("");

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

  const { commands, mailBadge } = usePaletteCommands({ toggleTheme, dark: resolvedTheme === "dark" });

  const close = () => {
    setOpen(false);
    setSearch("");
  };

  // Closed first: a command may open a dialog of its own or put the focus in a field.
  const run = (command: PaletteCommand) => {
    close();
    command.run();
  };

  return (
    <>
      <Dialog
        open={open}
        onClose={close}
        title={t("title")}
        hideTitle
        mobile="center"
        // Top-aligned, so the list grows downwards under the search field.
        className="top-[20%] translate-y-0 overflow-hidden md:top-[20%] md:max-w-lg md:translate-y-0"
        bodyClassName="overflow-visible p-0"
        testId="command-palette-content-transition"
      >
        <Command
          className="flex flex-col"
          label={t("title")}
          onKeyDown={(e) => {
            // The key that opened it closes it (and does not print the page).
            if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "p") {
              e.preventDefault();
              close();
            }
          }}
        >
          <div className="flex items-center border-b border-border px-3">
            <Search className="mr-2 size-4 shrink-0 text-muted-foreground" />
            <Command.Input
              value={search}
              onValueChange={setSearch}
              placeholder={t("placeholder")}
              className="flex-1 bg-transparent py-3 text-sm outline-none placeholder:text-muted-foreground/50"
            />
          </div>
          <Command.List className="max-h-[min(480px,55vh)] overflow-y-auto p-2">
            <Command.Empty className="px-3 py-6 text-center text-sm text-muted-foreground">{t("noResults")}</Command.Empty>

            {GROUPS.map((group) => {
              // The settings sections only for a search: the list stays short.
              if (group === "settings" && !search.trim()) return null;
              const items = commands.filter((c) => c.group === group);
              if (items.length === 0) return null;
              return (
                <Command.Group key={group} heading={t(`groups.${group}`)} className={GROUP_CLASS}>
                  {items.map((command) => (
                    <CommandItem
                      key={command.id}
                      command={command}
                      shortcut={command.shortcut ? shortcutHint(bindings, command.shortcut) : null}
                      onSelect={() => run(command)}
                    />
                  ))}
                </Command.Group>
              );
            })}
          </Command.List>
        </Command>
      </Dialog>
      {mailBadge.dialog}
    </>
  );
}

function CommandItem({ command, shortcut, onSelect }: { command: PaletteCommand; shortcut: string | null; onSelect: () => void }) {
  return (
    <Command.Item
      value={command.label}
      keywords={command.keywords}
      onSelect={onSelect}
      data-testid={`command-${command.id}`}
      className="flex cursor-pointer items-center gap-3 rounded-lg px-3 py-2 text-sm text-foreground aria-selected:bg-accent aria-selected:text-accent-foreground"
    >
      <span className="text-muted-foreground">{command.icon}</span>
      <span className="min-w-0 flex-1 truncate">{command.label}</span>
      {shortcut && (
        <kbd className="shrink-0 rounded border border-border bg-muted px-1.5 py-0.5 font-sans text-[11px] text-muted-foreground" aria-hidden>
          {shortcut}
        </kbd>
      )}
    </Command.Item>
  );
}

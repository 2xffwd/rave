"use client";

import { useState, type ComponentType } from "react";
import {
  Activity,
  Bell,
  BookOpen,
  BookUser,
  Bot,
  CalendarDays,
  ChevronRight,
  CircleUser,
  FileText,
  Filter,
  Info,
  KeyRound,
  Palette,
  PenLine,
  Plane,
  Inbox,
  Search,
  Shield,
  Smartphone,
  Tags,
  Users,
  X,
  MessageCircle,
  NotebookPen,
  Webhook,
} from "lucide-react";
import { cn } from "@/lib/utils";
import { useTranslations } from "@/lib/i18n";
import {
  availableGroups,
  searchSettings,
  settingsTab,
  type SettingsEntry,
  type SettingsRequirement,
  type SettingsTabId,
} from "@/lib/settingsRegistry";

export const TAB_ICONS: Record<SettingsTabId, ComponentType<{ className?: string }>> = {
  appearance: Palette,
  reading: BookOpen,
  composing: PenLine,
  mobile: Smartphone,
  search: Search,
  notifications: Bell,
  accounts: Inbox,
  templates: FileText,
  tags: Tags,
  filters: Filter,
  vacation: Plane,
  calendars: CalendarDays,
  contacts: BookUser,
  chat: MessageCircle,
  notes: NotebookPen,
  signin: CircleUser,
  security: Shield,
  agents: Bot,
  webhooks: Webhook,
  pgp: KeyRound,
  status: Activity,
  users: Users,
  about: Info,
};

/**
 * The settings navigation: a search field over the grouped tabs. Typing shows
 * matching settings instead ("Tab › Setting"); arrows move, Enter opens one,
 * Escape clears. "sidebar" is the desktop column, "page" the phone's start page.
 */
export function SettingsNav({
  variant,
  activeTab,
  has,
  onSelectTab,
  onChoose,
}: {
  variant: "sidebar" | "page";
  activeTab: string;
  has: (r: SettingsRequirement) => boolean;
  onSelectTab: (tab: SettingsTabId) => void;
  onChoose: (entry: SettingsEntry) => void;
}) {
  // Also re-renders the labels (from the registry) on a change of language.
  const t = useTranslations("settings.panel");
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const results = searchSettings(query, has);
  const groups = availableGroups(has);
  const listId = `settings-results-${variant}`;

  const choose = (entry: SettingsEntry) => {
    setQuery("");
    setActive(0);
    onChoose(entry);
  };

  const onKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "ArrowDown" && results.length > 0) {
      e.preventDefault();
      setActive((i) => (i + 1) % results.length);
    } else if (e.key === "ArrowUp" && results.length > 0) {
      e.preventDefault();
      setActive((i) => (i - 1 + results.length) % results.length);
    } else if (e.key === "Enter" && results.length > 0) {
      e.preventDefault();
      choose(results[Math.min(active, results.length - 1)]);
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      if (query) {
        setQuery("");
        setActive(0);
      } else {
        e.currentTarget.blur();
      }
    }
  };

  const page = variant === "page";

  return (
    <div className={cn("flex min-h-0 flex-col", page ? "gap-6" : "gap-3")}>
      <div className="relative">
        <Search className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
        <input
          type="search"
          data-settings-search
          value={query}
          onChange={(e) => {
            setQuery(e.target.value);
            setActive(0);
          }}
          onKeyDown={onKeyDown}
          placeholder={t("searchPlaceholder")}
          aria-label={t("searchPlaceholder")}
          role="combobox"
          aria-expanded={query.length > 0}
          aria-controls={listId}
          aria-activedescendant={results.length > 0 ? `${listId}-${Math.min(active, results.length - 1)}` : undefined}
          className={cn(
            "w-full rounded-md border border-border bg-background pl-8 pr-8 text-sm placeholder:text-muted-foreground focus:outline-none focus:ring-2 focus:ring-primary/50 [&::-webkit-search-cancel-button]:hidden",
            page ? "py-2.5" : "py-1.5",
          )}
        />
        {query && (
          <button
            type="button"
            aria-label={t("clearSearch")}
            onClick={() => setQuery("")}
            className="absolute right-1.5 top-1/2 -translate-y-1/2 rounded p-1 text-muted-foreground hover:text-foreground"
          >
            <X className="size-3.5" />
          </button>
        )}
      </div>

      {query ? (
        <ul id={listId} role="listbox" aria-label={t("matching")} className={cn(page && "divide-y divide-border rounded-lg border border-border")}>
          {results.length === 0 && <li className="px-2 py-3 text-sm text-muted-foreground">{t("noMatch", { query })}</li>}
          {results.map((entry, i) => (
            <li
              key={`${entry.tab}-${entry.key}`}
              id={`${listId}-${i}`}
              role="option"
              aria-selected={i === active}
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => choose(entry)}
              onMouseEnter={() => setActive(i)}
              className={cn(
                "cursor-pointer rounded-md px-2 py-2",
                page && "rounded-none px-4 py-3",
                i === active ? "bg-accent text-accent-foreground" : "hover:bg-accent/60",
              )}
            >
              <div className="text-sm">
                <span className="text-muted-foreground">{settingsTab(entry.tab)?.label} › </span>
                <span className="font-medium">{entry.label}</span>
              </div>
              {entry.description && <div className="truncate text-xs text-muted-foreground">{entry.description}</div>}
            </li>
          ))}
        </ul>
      ) : (
        <nav aria-label={t("title")} className={cn("flex flex-col", page ? "gap-6" : "gap-4")}>
          {groups.map((group) => (
            <div key={group.id}>
              <div
                className={cn(
                  "text-xs font-medium uppercase tracking-wide text-muted-foreground",
                  page ? "mb-2 px-1" : "mb-1 px-2",
                )}
              >
                {group.label}
              </div>
              <ul className={cn(page && "divide-y divide-border rounded-lg border border-border bg-card/40")}>
                {group.tabs.map((tab) => {
                  const Icon = TAB_ICONS[tab.id];
                  const selected = !page && activeTab === tab.id;
                  return (
                    <li key={tab.id}>
                      <button
                        type="button"
                        onClick={() => onSelectTab(tab.id)}
                        aria-current={selected ? "page" : undefined}
                        className={cn(
                          "flex w-full items-center gap-3 text-left text-sm transition-colors",
                          page
                            ? "px-4 py-3 active:bg-accent"
                            : "rounded-md px-2 py-1.5 hover:bg-accent hover:text-foreground",
                          selected ? "bg-accent font-medium text-foreground" : !page && "text-muted-foreground",
                        )}
                      >
                        <Icon className="size-4 shrink-0" />
                        <span className="flex-1">{tab.label}</span>
                        {page && <ChevronRight className="size-4 text-muted-foreground" />}
                      </button>
                    </li>
                  );
                })}
              </ul>
            </div>
          ))}
        </nav>
      )}
    </div>
  );
}

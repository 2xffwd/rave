"use client";

import { useEffect, useId, useMemo, useRef, useState, type ReactNode } from "react";
import { keepPreviousData, useQuery } from "@tanstack/react-query";
import { Calendar, ChevronLeft, Command, FileText, Folder, ListTodo, Loader2, Mail, MessageCircle, NotebookPen, Search, User } from "lucide-react";
import { Dialog } from "@/components/ui/Dialog";
import { Highlighted } from "@/components/mail/Highlighted";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import { chatIsOn, useChatRooms, useChatState } from "@/hooks/useChat";
import { useIsMobile } from "@/hooks/useIsMobile";
import {
  fetchGlobalSearch,
  GLOBAL_SEARCH_KINDS,
  GLOBAL_SEARCH_MIN_CHARS,
  hasShowAll,
  hitUrl,
  nameMatches,
  openHit,
  showAllIn,
  type GlobalHit,
  type GlobalSearchGroup,
  type GlobalSearchKind,
} from "@/lib/globalSearch";
import { matchRanges, searchTermPattern } from "@/lib/highlight";
import { formatDate, formatDateTime, formatListDate } from "@/lib/i18n/format";
import { useTranslations } from "@/lib/i18n";
import { shortcutHint, useShortcutBindings } from "@/lib/shortcuts/useShortcutBindings";
import { cn } from "@/lib/utils";
import { useUiStore } from "@/stores/useUiStore";

/** Quick jumps of each kind shown at most. */
const MAX_JUMPS = 3;

const KIND_ICON: Record<GlobalSearchKind, typeof Mail> = {
  mail: Mail,
  chat: MessageCircle,
  files: FileText,
  notes: NotebookPen,
  contacts: User,
  calendar: Calendar,
  tasks: ListTodo,
};

/** One choice of the list: what it shows and what Enter (or a click) does. */
interface Row {
  key: string;
  icon: ReactNode;
  primary: ReactNode;
  secondary?: ReactNode;
  aside?: ReactNode;
  /** Open it; `newWindow` from Ctrl/⌘+Enter or a Ctrl/⌘-click. */
  run: (newWindow: boolean) => void;
  testId?: string;
}

interface Section {
  key: string;
  label: string;
  /** Shown beside the label: the group took too long, or failed. */
  note?: string;
  rows: Row[];
}

/**
 * Global search (issue #116): a search box over everything, opened with
 * Ctrl/⌘+K, `/` or the search button of the rail. Results are grouped by
 * product (the best few each, and "Show all in …" for the product's own
 * search), with quick jumps above them: chats and folders whose names
 * match. Commands (New mail, Settings sections, …) are the command palette's
 * (Ctrl/⌘+P), which the footer opens. The arrow keys move through all of
 * them, Enter opens, Ctrl/⌘+Enter opens in a new window. A full-screen sheet
 * on a phone.
 */
export function GlobalSearch() {
  const open = useUiStore((s) => s.globalSearchOpen);
  const setOpen = useUiStore((s) => s.setGlobalSearchOpen);
  // Unmounted when closed: every opening starts with an empty field.
  if (!open) return null;
  return <GlobalSearchDialog onClose={() => setOpen(false)} />;
}

function GlobalSearchDialog({ onClose }: { onClose: () => void }) {
  const t = useTranslations("globalSearch");
  const isMobile = useIsMobile();
  const inputRef = useRef<HTMLInputElement>(null);
  const listId = useId();
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const typed = query.trim();
  const q = useDebouncedValue(typed, 200);
  const enabled = q.length >= GLOBAL_SEARCH_MIN_CHARS;
  const { data, isFetching } = useQuery({
    queryKey: ["globalSearch", q],
    queryFn: ({ signal }) => fetchGlobalSearch(q, signal),
    enabled,
    retry: false,
    staleTime: 30_000,
    placeholderData: keepPreviousData,
  });
  const result = enabled && typed.length >= GLOBAL_SEARCH_MIN_CHARS ? data : undefined;
  const { data: chatState } = useChatState();
  const chatOn = chatIsOn(chatState);
  const { data: rooms } = useChatRooms(chatOn);
  const paletteKey = shortcutHint(useShortcutBindings(), "commandPalette");

  const sections = useSections({ typed, result, chatOn, rooms: rooms?.rooms ?? [] });
  const rows = useMemo(() => sections.flatMap((s) => s.rows), [sections]);
  const current = rows.length === 0 ? -1 : Math.min(active, rows.length - 1);
  const optionId = (i: number) => `${listId}-o${i}`;

  useEffect(() => {
    if (current < 0) return;
    document.getElementById(optionId(current))?.scrollIntoView?.({ block: "nearest" });
    // optionId only depends on listId, which is stable.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [current]);

  const run = (row: Row, newWindow: boolean) => {
    onClose();
    row.run(newWindow);
  };

  // The commands live in the command palette: from here, the footer's link or its key.
  const openCommands = () => {
    onClose();
    useUiStore.getState().setCommandPaletteOpen(true);
  };

  const onKeyDown = (e: React.KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (rows.length === 0) return;
      const step = e.key === "ArrowDown" ? 1 : -1;
      setActive((current + step + rows.length) % rows.length);
    } else if (e.key === "Home" && e.ctrlKey && rows.length > 0) {
      e.preventDefault();
      setActive(0);
    } else if (e.key === "End" && e.ctrlKey && rows.length > 0) {
      e.preventDefault();
      setActive(rows.length - 1);
    } else if (e.key === "Enter") {
      e.preventDefault();
      if (current >= 0) run(rows[current], e.ctrlKey || e.metaKey);
    } else if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "k") {
      // The key that opened it closes it.
      e.preventDefault();
      onClose();
    } else if (paletteKey && (e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "p") {
      // The command palette's key goes on to it (and does not print the page).
      e.preventDefault();
      openCommands();
    }
  };

  const loading = enabled && isFetching;
  const nothing = typed.length >= GLOBAL_SEARCH_MIN_CHARS && !!result && !loading && rows.length === 0;
  let index = 0;

  return (
    <Dialog
      open
      onClose={onClose}
      title={t("title")}
      hideTitle
      showClose={false}
      mobile="full"
      initialFocus={inputRef}
      // Near the top, so the list grows downwards under the field; from lg: at the rail, by its search button.
      className="md:top-[12vh] md:max-h-[76vh] md:max-w-[640px] md:translate-y-0 lg:left-16 lg:top-2 lg:translate-x-0"
      bodyClassName="flex min-h-0 flex-1 flex-col overflow-hidden p-0"
      testId="global-search"
    >
      <div className="flex items-center gap-2 border-b border-border px-3">
        {isMobile ? (
          <button
            type="button"
            onClick={onClose}
            aria-label={t("close")}
            className="-ml-1 flex size-10 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-accent"
          >
            <ChevronLeft className="size-5" />
          </button>
        ) : (
          <Search className="size-4 shrink-0 text-muted-foreground" aria-hidden />
        )}
        <input
          ref={inputRef}
          type="text"
          value={query}
          onChange={(e) => {
            setQuery(e.target.value);
            setActive(0);
          }}
          onKeyDown={onKeyDown}
          placeholder={t("placeholder")}
          aria-label={t("title")}
          role="combobox"
          aria-autocomplete="list"
          aria-expanded={rows.length > 0}
          aria-controls={listId}
          aria-activedescendant={current >= 0 ? optionId(current) : undefined}
          autoComplete="off"
          autoCorrect="off"
          spellCheck={false}
          enterKeyHint="search"
          className="min-w-0 flex-1 bg-transparent py-3.5 text-base outline-none placeholder:text-muted-foreground/60 md:text-sm"
          data-testid="global-search-input"
        />
        {loading && <Loader2 className="size-4 shrink-0 animate-spin text-muted-foreground" aria-label={t("searching")} />}
      </div>

      <div
        id={listId}
        role="listbox"
        aria-label={t("title")}
        className="min-h-0 flex-1 overflow-y-auto overscroll-contain p-1.5 md:max-h-[min(560px,62vh)]"
      >
        {sections.map((section) => {
          const headingId = `${listId}-${section.key}`;
          return (
            <div key={section.key} role="group" aria-labelledby={headingId} className="pb-1" data-testid={`global-search-group-${section.key}`}>
              <div id={headingId} className="flex items-baseline gap-2 px-2.5 pb-1 pt-2 text-xs font-semibold text-muted-foreground">
                <span>{section.label}</span>
                {section.note && <span className="font-normal text-muted-foreground/80">{section.note}</span>}
              </div>
              {section.rows.map((row) => {
                const i = index++;
                const selected = i === current;
                return (
                  <div
                    key={row.key}
                    id={optionId(i)}
                    role="option"
                    aria-selected={selected}
                    data-testid={row.testId}
                    onMouseMove={() => {
                      if (!selected) setActive(i);
                    }}
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={(e) => run(row, e.ctrlKey || e.metaKey)}
                    className={cn(
                      "flex cursor-pointer items-center gap-3 rounded-lg px-2.5 py-2 text-sm text-foreground",
                      selected && "bg-accent text-accent-foreground",
                    )}
                  >
                    <span className="shrink-0 text-muted-foreground" aria-hidden>
                      {row.icon}
                    </span>
                    <span className="min-w-0 flex-1">
                      <span className="block truncate">{row.primary}</span>
                      {row.secondary && <span className="block truncate text-xs text-muted-foreground">{row.secondary}</span>}
                    </span>
                    {row.aside && <span className="shrink-0 text-xs text-muted-foreground">{row.aside}</span>}
                  </div>
                );
              })}
            </div>
          );
        })}
        {typed.length < GLOBAL_SEARCH_MIN_CHARS && <p className="px-3 py-4 text-center text-sm text-muted-foreground">{t("hint")}</p>}
        {nothing && (
          <p className="px-3 py-6 text-center text-sm text-muted-foreground" data-testid="global-search-empty">
            {t("noResults", { query: typed })}
          </p>
        )}
      </div>
      <p className="sr-only" aria-live="polite">
        {loading ? t("searching") : result ? t("results", { count: rows.length }) : ""}
      </p>
      <div className="flex items-center gap-3 border-t border-border px-3 py-2 text-xs text-muted-foreground">
        <span className="hidden min-w-0 flex-1 md:block">{t("keys")}</span>
        <button
          type="button"
          onClick={openCommands}
          className="ml-auto flex shrink-0 items-center gap-1.5 rounded px-1.5 py-1 hover:bg-accent hover:text-foreground"
          data-testid="global-search-commands"
        >
          <Command className="size-3.5" aria-hidden />
          {paletteKey ? t("commandsKey", { key: paletteKey }) : t("commands")}
        </button>
      </div>
    </Dialog>
  );
}

/** A text with the search terms marked (names, titles: the server marks only mail and chat). */
function Marked({ text, pattern }: { text: string; pattern: RegExp | null }) {
  return <Highlighted text={text} ranges={matchRanges(text, pattern)} />;
}

function useSections({
  typed,
  result,
  chatOn,
  rooms,
}: {
  typed: string;
  result: { groups: GlobalSearchGroup[] } | undefined;
  chatOn: boolean;
  rooms: { id: string; name: string | null; direct: boolean }[];
}): Section[] {
  const t = useTranslations("globalSearch");
  const tn = useTranslations("nav");
  const pattern = useMemo(() => searchTermPattern(typed), [typed]);
  const mark = (text: string) => <Marked text={text} pattern={pattern} />;

  const sections: Section[] = [];

  // Quick jumps: chats and folders by name.
  const jumps: Row[] = [];
  if (typed) {
    if (chatOn) {
      for (const room of rooms.filter((r) => r.name && nameMatches(r.name, typed)).slice(0, MAX_JUMPS)) {
        jumps.push({
          key: `room-${room.id}`,
          icon: <MessageCircle className="size-4" />,
          primary: mark(room.name ?? ""),
          secondary: t("openChat"),
          run: (newWindow) => {
            if (newWindow) {
              window.open(`${process.env.NEXT_PUBLIC_BASE_PATH || ""}/mail#/chat/${encodeURIComponent(room.id)}`, "_blank", "noopener");
              return;
            }
            const ui = useUiStore.getState();
            ui.setChatRoom(room.id);
            ui.setViewMode("chat");
          },
          testId: "global-search-room",
        });
      }
    }
    const files = result?.groups.find((g) => g.kind === "files");
    if (files?.kind === "files") {
      for (const folder of files.items.filter((f) => f.kind === "folder").slice(0, MAX_JUMPS)) {
        const hit: GlobalHit = { kind: "files", item: folder };
        jumps.push({
          key: `folder-${folder.id}`,
          icon: <Folder className="size-4" />,
          primary: mark(folder.name),
          secondary: folder.path ? `${t("openFolder")} · ${folder.path}` : t("openFolder"),
          run: (newWindow) => openOrNewWindow(hit, newWindow),
          testId: "global-search-folder",
        });
      }
    }
  }
  if (jumps.length > 0) sections.push({ key: "jumps", label: t("jumps"), rows: jumps });

  for (const kind of GLOBAL_SEARCH_KINDS) {
    const group = result?.groups.find((g) => g.kind === kind);
    if (!group || group.status === "off") continue;
    if (kind === "chat" && !chatOn) continue;
    const hits = groupHits(group);
    const failed = group.status === "timeout" || group.status === "error";
    if (hits.length === 0 && !failed) continue;
    const Icon = KIND_ICON[kind];
    const rows: Row[] = hits.map((hit, i) => ({
      key: `${kind}-${i}`,
      icon: hit.kind === "files" && hit.item.kind === "folder" ? <Folder className="size-4" /> : <Icon className="size-4" />,
      ...describe(hit),
      run: (newWindow: boolean) => openOrNewWindow(hit, newWindow),
      testId: `global-search-hit-${kind}`,
    }));
    if (hasShowAll(kind)) {
      rows.push({
        key: `${kind}-all`,
        icon: <Search className="size-4" />,
        primary: <span className="text-primary">{t("showAll", { product: tn(NAV_LABEL[kind]) })}</span>,
        run: () => showAllIn(kind, typed),
        testId: `global-search-show-all-${kind}`,
      });
    }
    sections.push({
      key: kind,
      label: tn(NAV_LABEL[kind]),
      note: group.status === "timeout" ? t("timeout") : group.status === "error" ? t("error") : undefined,
      rows,
    });
  }
  return sections;

  /** What a hit's row shows. */
  function describe(hit: GlobalHit): Pick<Row, "primary" | "secondary" | "aside"> {
    switch (hit.kind) {
      case "mail": {
        const m = hit.item;
        return {
          primary: <Highlighted text={m.subject || t("noSubject")} ranges={m.highlights.subject} />,
          secondary: <Highlighted text={m.from_name || m.from_address} ranges={m.from_name ? m.highlights.from_name : m.highlights.from_address} />,
          aside: formatListDate(new Date(m.date_epoch * 1000)),
        };
      }
      case "chat": {
        const c = hit.item;
        const who = c.own ? t("you") : c.sender_name || c.sender;
        return {
          primary: <Highlighted text={c.file_snippet || c.snippet || c.filename || ""} ranges={c.file_snippet ? c.file_highlights : c.snippet ? c.snippet_highlights : c.filename_highlights} />,
          secondary: c.room_name && c.room_name !== who ? `${c.room_name} · ${who}` : who,
          aside: formatListDate(new Date(c.ts)),
        };
      }
      case "files": {
        const f = hit.item;
        // A match in the file's text: the words around it, as mail shows an attachment's.
        const secondary = f.snippet ? <Highlighted text={f.snippet} ranges={f.snippet_highlights ?? []} /> : f.path || undefined;
        return { primary: mark(f.name), secondary, aside: formatListDate(new Date(f.modified_at * 1000)) };
      }
      case "notes": {
        const n = hit.item;
        // A match in the text: the words around it; else where the note is.
        const secondary = n.snippet ? <Highlighted text={n.snippet} ranges={n.snippet_highlights ?? []} /> : n.path || undefined;
        const primary = n.icon ? (
          <>
            <span className="mr-1" aria-hidden>
              {n.icon}
            </span>
            {mark(n.title)}
          </>
        ) : (
          mark(n.title)
        );
        return { primary, secondary, aside: formatListDate(new Date(n.modified_at * 1000)) };
      }
      case "contacts": {
        const c = hit.item;
        return { primary: mark(c.name || c.email), secondary: c.name ? mark(c.email) : c.company || undefined };
      }
      case "calendar": {
        const e = hit.item;
        const when = e.recurrence_rule ? t("repeats") : e.all_day ? formatDate(`${e.start_time.slice(0, 10)}T00:00:00`) : formatDateTime(e.start_time);
        return { primary: mark(e.title), secondary: e.location ? mark(e.location) : undefined, aside: when };
      }
      case "tasks": {
        const x = hit.item;
        return {
          primary: <span className={cn(x.completed && "text-muted-foreground line-through")}>{mark(x.title)}</span>,
          secondary: [x.list_name, x.completed ? t("done") : null].filter(Boolean).join(" · ") || undefined,
          aside: x.due ? formatDate(x.due_all_day ? `${x.due}T00:00:00` : x.due) : undefined,
        };
      }
    }
  }
}

/** The nav label of each product (Mail, Chat, Files, Notes, Contacts, Calendar, Tasks). */
const NAV_LABEL: Record<GlobalSearchKind, "mail" | "chat" | "files" | "notes" | "contacts" | "calendar" | "tasks"> = {
  mail: "mail",
  chat: "chat",
  files: "files",
  notes: "notes",
  contacts: "contacts",
  calendar: "calendar",
  tasks: "tasks",
};

/** A group's hits; folders are quick jumps instead of Files hits. */
function groupHits(group: GlobalSearchGroup): GlobalHit[] {
  switch (group.kind) {
    case "mail":
      return group.items.map((item) => ({ kind: "mail", item }));
    case "chat":
      return group.items.map((item) => ({ kind: "chat", item }));
    case "files":
      return group.items.filter((f) => f.kind !== "folder").map((item) => ({ kind: "files", item }));
    case "notes":
      return group.items.map((item) => ({ kind: "notes", item }));
    case "contacts":
      return group.items.map((item) => ({ kind: "contacts", item }));
    case "calendar":
      return group.items.map((item) => ({ kind: "calendar", item }));
    case "tasks":
      return group.items.map((item) => ({ kind: "tasks", item }));
  }
}

function openOrNewWindow(hit: GlobalHit, newWindow: boolean) {
  const url = newWindow ? hitUrl(hit) : null;
  if (url) window.open(url, "_blank", "noopener");
  else openHit(hit);
}

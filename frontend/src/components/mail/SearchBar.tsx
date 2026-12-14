"use client";

import { useCallback, useEffect, useId, useRef, useState } from "react";
import { Bookmark, BookmarkCheck, Clock, HelpCircle, ListFilter, Search, X } from "lucide-react";
import { Chip } from "@/components/ui/Chip";
import { useUiStore } from "@/stores/useUiStore";
import { useIsMobile } from "@/hooks/useIsMobile";
import { useForgetSearch, useRecentSearches, useRememberSearch } from "@/hooks/useRecentSearches";
import { useDeleteSavedSearch, useSaveSearch, useSavedSearches } from "@/hooks/useSavedSearches";
import { useAutocomplete } from "@/hooks/useAutocomplete";
import { useFolders } from "@/hooks/useFolders";
import { useQuery } from "@tanstack/react-query";
import { apiGet } from "@/lib/api";
import { decodeImapUtf7 } from "@/lib/imapUtf7";
import { MiniCalendar } from "./MiniCalendar";
import { CreateFilterDialog } from "./CreateFilterDialog";
import { searchToFilter, sourceFromSearch, type FilterSource } from "@/lib/filterFromSearch";
import {
  getFilterLabel,
  isValidCommittedSearch,
  normalizeSearchQuery,
  parseSearchQuery,
  removeFilterFromQuery,
} from "@/lib/search-parser";
import { translate, useTranslations } from "@/lib/i18n";

/** The operators are syntax (always English); their descriptions are search.tip.<desc>. */
const SEARCH_TIPS = [
  { operator: "from:", example: "from:alice@example.com", desc: "from" },
  { operator: "to:", example: "to:bob@example.com", desc: "to" },
  { operator: "cc:", example: "cc:alice@example.com", desc: "cc" },
  { operator: "subject:", example: 'subject:"meeting notes"', desc: "subject" },
  { operator: "in: / folder:", example: "in:Sent", desc: "folder" },
  { operator: "date:", example: "date:2022  or  date:2022-06", desc: "date" },
  { operator: "after:", example: "after:2024-01-01  or  after:last-week", desc: "after" },
  { operator: "before:", example: "before:2023  or  before:yesterday", desc: "before" },
  { operator: "has:attachment", example: "has:attachment", desc: "attachment" },
  { operator: "filename:", example: "filename:offert", desc: "filename" },
  { operator: "has:invite", example: "has:invite", desc: "invite" },
  { operator: "is:", example: "is:unread  /  is:flagged  /  is:read", desc: "is" },
  { operator: "tag:", example: 'tag:work  or  tag:"to do"', desc: "tag" },
  { operator: "-operator:", example: "-from:newsletter@  /  -tag:work  /  -is:read", desc: "negate" },
] as const;

/** A Date as YYYY-MM-DD in local time. */
function isoDay(d: Date): string {
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
}

/** Values offered after after:/before: (relative words the server knows, and a few dates) and date:. */
function dateSuggestions(op: string): { key: string; label: string; sub?: string; insert: string }[] {
  const now = new Date();
  const y = now.getFullYear();
  const m = now.getMonth();
  const month = (yy: number, mm: number) => `${yy}-${String(mm + 1).padStart(2, "0")}`;
  const t = translate("search.dateSuggestion");
  const tt = translate("time");
  if (op === "date") {
    const lastMonth = new Date(y, m - 1, 1);
    return [
      { key: "today", label: tt("today"), sub: isoDay(now), insert: isoDay(now) },
      { key: "month", label: t("thisMonth"), sub: month(y, m), insert: month(y, m) },
      { key: "lastmonth", label: t("lastMonth"), sub: month(lastMonth.getFullYear(), lastMonth.getMonth()), insert: month(lastMonth.getFullYear(), lastMonth.getMonth()) },
      { key: "year", label: t("thisYear"), sub: String(y), insert: String(y) },
      { key: "lastyear", label: t("lastYear"), sub: String(y - 1), insert: String(y - 1) },
    ];
  }
  return [
    { key: "today", label: tt("today"), sub: "today", insert: "today" },
    { key: "yesterday", label: tt("yesterday"), sub: "yesterday", insert: "yesterday" },
    { key: "week", label: t("weekAgo"), sub: "last-week", insert: "last-week" },
    { key: "month", label: t("monthAgo"), sub: "last-month", insert: "last-month" },
    { key: "monthstart", label: t("monthStart"), sub: isoDay(new Date(y, m, 1)), insert: isoDay(new Date(y, m, 1)) },
    { key: "yearstart", label: t("yearStart"), sub: `${y}-01-01`, insert: `${y}-01-01` },
    { key: "lastyearstart", label: t("lastYearStart"), sub: `${y - 1}-01-01`, insert: `${y - 1}-01-01` },
  ];
}

/**
 * `embedded`: inside the phone header (no own border or padding).
 * `autoFocus`: focus the field when shown (the phone search button opens it).
 */
export function SearchBar({ embedded = false, autoFocus = false }: { embedded?: boolean; autoFocus?: boolean } = {}) {
  const searchQuery = useUiStore((s) => s.searchQuery);
  const searchActive = useUiStore((s) => s.searchActive);
  const setSearchQuery = useUiStore((s) => s.setSearchQuery);
  const setSearchActive = useUiStore((s) => s.setSearchActive);
  const clearSearch = useUiStore((s) => s.clearSearch);
  const searchResultCount = useUiStore((s) => s.searchResultCount);

  const t = useTranslations("search");
  const isMobile = useIsMobile();
  const [inputValue, setInputValue] = useState(searchQuery);
  const [showTips, setShowTips] = useState(false);
  const inputRef = useRef<HTMLInputElement>(null);
  const tipsButtonRef = useRef<HTMLButtonElement>(null);
  const tipsRef = useRef<HTMLDivElement>(null);
  const tipsId = useId();
  const recentId = useId();
  const [focused, setFocused] = useState(false);
  const [highlight, setHighlight] = useState(-1);
  const { data: recentSearches } = useRecentSearches();
  const rememberSearch = useRememberSearch();
  const forgetSearch = useForgetSearch();
  const { data: savedSearches } = useSavedSearches();
  const saveSearch = useSaveSearch();
  const deleteSavedSearch = useDeleteSavedSearch();
  const savedMatch = searchActive ? savedSearches?.find((s) => s.query === searchQuery) : undefined;
  // "Create filter": the editor with the search's operators as conditions.
  const [filterSource, setFilterSource] = useState<FilterSource | null>(null);
  const filterable = searchActive && !!searchQuery && searchToFilter(searchQuery).conditions.length > 0;
  const debounceRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const cancelDebounce = useCallback(() => {
    if (debounceRef.current) {
      clearTimeout(debounceRef.current);
      debounceRef.current = null;
    }
  }, []);

  // Parse the current query for filter chips
  const parsed = parseSearchQuery(inputValue);

  // Latest searches under the field: all of them in an empty field, else those
  // containing what is typed.
  const typed = inputValue.trim().toLowerCase();
  const recentShown = (recentSearches ?? [])
    .filter((q) => !typed || (q.toLowerCase().includes(typed) && q.toLowerCase() !== typed))
    .slice(0, 10);

  // Typing a value for from:/to:/cc: suggests people (who you write to first),
  // and for in:/folder: your folders. The suggestion replaces the word being typed.
  const opMatch = /(^|\s)(-?)(from|to|cc|in|folder|after|before|date):("?)([^\s"]*)$/i.exec(inputValue);
  const op = opMatch ? opMatch[3].toLowerCase() : null;
  const opValue = opMatch ? opMatch[5] : "";
  const isPersonOp = op === "from" || op === "to" || op === "cc";
  const { results: people } = useAutocomplete(isPersonOp ? opValue : "", 120, "recent");
  const { data: everyone } = useQuery({
    queryKey: ["contacts-all-for-autocomplete"],
    queryFn: () =>
      apiGet<{ suggestions: { email: string; name: string; last_sent?: number; last_received?: number }[] }>(
        "/contacts/autocomplete/all",
      ),
    staleTime: 5 * 60 * 1000,
    enabled: isPersonOp && focused,
  });
  const { data: folderData } = useFolders();
  const opItems: { key: string; label: string; sub?: string; insert: string }[] | null = (() => {
    if (!op || !focused || showTips) return null;
    if (isPersonOp) {
      if (opValue.length >= 2) {
        return people.slice(0, 8).map((r) => ({
          key: r.item.email,
          label: r.item.name || r.item.email,
          sub: r.item.name ? r.item.email : undefined,
          insert: r.item.email,
        }));
      }
      return [...(everyone?.suggestions ?? [])]
        .filter((s) => (s.last_sent ?? 0) > 0 || (s.last_received ?? 0) > 0)
        .sort((a, b) => (b.last_sent ?? 0) - (a.last_sent ?? 0) || (b.last_received ?? 0) - (a.last_received ?? 0))
        .slice(0, 8)
        .map((s) => ({ key: s.email, label: s.name || s.email, sub: s.name ? s.email : undefined, insert: s.email }));
    }
    if (op === "after" || op === "before" || op === "date") {
      const lower = opValue.toLowerCase();
      return dateSuggestions(op).filter((d) => !lower || d.insert.toLowerCase().startsWith(lower) || d.label.toLowerCase().includes(lower));
    }
    const lower = opValue.toLowerCase();
    return (folderData?.folders ?? [])
      .filter((f) => f.name.toLowerCase().includes(lower) || decodeImapUtf7(f.name).toLowerCase().includes(lower))
      .slice(0, 10)
      .map((f) => ({ key: f.name, label: decodeImapUtf7(f.name), insert: f.name }));
  })();
  const isDateOp = op === "after" || op === "before" || op === "date";
  const showOps = !!opItems && (opItems.length > 0 || isDateOp);
  const showRecent = focused && !showTips && !showOps && recentShown.length > 0;

  // Debounce input changes before updating the store
  const updateValue = useCallback(
    (value: string) => {
      const normalizedValue = normalizeSearchQuery(value);

      setInputValue(value);
      setHighlight(-1);
      cancelDebounce();

      if (normalizedValue === "") {
        clearSearch();
        return;
      }

      debounceRef.current = setTimeout(() => {
        if (!isValidCommittedSearch(normalizedValue)) {
          return;
        }

        setSearchQuery(normalizedValue);
        setSearchActive(true);
      }, 400);
    },
    [cancelDebounce, clearSearch, setSearchActive, setSearchQuery],
  );
  const handleChange = useCallback(
    (e: React.ChangeEvent<HTMLInputElement>) => updateValue(e.target.value),
    [updateValue],
  );

  /** Put a suggested value in place of the operator value being typed. */
  const applyOp = useCallback(
    (insert: string) => {
      if (!opMatch) return;
      const quoted = /\s/.test(insert) ? `"${insert}"` : insert;
      const start = opMatch.index + opMatch[1].length;
      const next = `${inputValue.slice(0, start)}${opMatch[2]}${opMatch[3]}:${quoted} `;
      updateValue(next);
      setHighlight(-1);
      inputRef.current?.focus();
    },
    [inputValue, opMatch, updateValue],
  );

  // Run a search from the recent list.
  const applyRecent = useCallback(
    (query: string) => {
      cancelDebounce();
      setInputValue(query);
      setHighlight(-1);
      if (isValidCommittedSearch(query)) {
        setSearchQuery(query);
        setSearchActive(true);
        rememberSearch(query);
      }
      inputRef.current?.blur();
    },
    [cancelDebounce, rememberSearch, setSearchActive, setSearchQuery],
  );

  // Handle Enter to commit and blur, Escape to clear; arrows walk the recent list
  const handleKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLInputElement>) => {
      if (showOps && opItems && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
        e.preventDefault();
        const n = opItems.length;
        setHighlight((h) => (e.key === "ArrowDown" ? (h + 1) % n : h <= 0 ? n - 1 : h - 1));
        return;
      }
      if (showOps && opItems && (e.key === "Enter" || e.key === "Tab") && highlight >= 0 && opItems[highlight]) {
        e.preventDefault();
        applyOp(opItems[highlight].insert);
        return;
      }
      if (showRecent && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
        e.preventDefault();
        const n = recentShown.length;
        setHighlight((h) => (e.key === "ArrowDown" ? (h + 1) % n : h <= 0 ? n - 1 : h - 1));
        return;
      }
      if (e.key === "Enter" && showRecent && highlight >= 0 && recentShown[highlight]) {
        e.preventDefault();
        applyRecent(recentShown[highlight]);
        return;
      }
      if (e.key === "Delete" && showRecent && highlight >= 0 && recentShown[highlight]) {
        e.preventDefault();
        forgetSearch(recentShown[highlight]);
        setHighlight((h) => Math.min(h, recentShown.length - 2));
        return;
      }
      if (e.key === "Enter") {
        const normalizedValue = normalizeSearchQuery(inputValue);
        if (isValidCommittedSearch(normalizedValue)) {
          setSearchQuery(normalizedValue);
          setSearchActive(true);
          rememberSearch(normalizedValue);
        }
        inputRef.current?.blur();
      } else if (e.key === "Escape" && showRecent && highlight >= 0) {
        e.preventDefault();
        setHighlight(-1);
      } else if (e.key === "Escape") {
        // Handled here: the blur below would otherwise let the app's Escape
        // shortcut (back to list) run on the same key press and close the
        // open message, and the list came back at its newest message.
        e.preventDefault();
        setInputValue("");
        cancelDebounce();
        clearSearch();
        setShowTips(false);
        inputRef.current?.blur();
      }
    },
    [applyOp, applyRecent, cancelDebounce, clearSearch, forgetSearch, highlight, inputValue, opItems, recentShown, rememberSearch, setSearchActive, setSearchQuery, showOps, showRecent],
  );

  // Clear button handler
  const handleClear = useCallback(() => {
    setInputValue("");
    cancelDebounce();
    clearSearch();
    inputRef.current?.focus();
  }, [cancelDebounce, clearSearch]);

  // Cancel debounce on blur to avoid unexpected state updates
  const handleBlur = useCallback(() => {
    cancelDebounce();
    setFocused(false);
    setHighlight(-1);
  }, [cancelDebounce]);

  // Remove a filter chip
  const handleRemoveFilter = useCallback(
    (filterRaw: string) => {
      const newQuery = removeFilterFromQuery(inputValue, filterRaw);
      const normalizedQuery = normalizeSearchQuery(newQuery);

      setInputValue(newQuery);
      cancelDebounce();

      if (normalizedQuery === "") {
        clearSearch();
        return;
      }

      if (isValidCommittedSearch(normalizedQuery)) {
        setSearchQuery(normalizedQuery);
        setSearchActive(true);
      }
    },
    [cancelDebounce, clearSearch, inputValue, setSearchActive, setSearchQuery],
  );

  // Insert a tip operator into the input
  const handleTipClick = useCallback(
    (operator: string) => {
      const newValue = inputValue ? `${inputValue} ${operator}` : operator;
      setInputValue(newValue);
      setShowTips(false);
      inputRef.current?.focus();
    },
    [inputValue],
  );

  // Ctrl/⌘+K (and the search key of the shortcut set) focus this field through
  // useKeyboardShortcuts, which finds it by data-search-input.

  // On mobile, focus search input 230ms after becoming active (after panel slide completes)
  useEffect(() => {
    if (!searchActive) return;
    const t = setTimeout(() => inputRef.current?.focus(), 230);
    return () => clearTimeout(t);
  }, [searchActive]);

  // Dismiss tips popover on outside click or Escape
  useEffect(() => {
    if (!showTips) return;

    const handleOutsideClick = (e: MouseEvent | TouchEvent) => {
      const target = e.target as Node;
      if (
        tipsRef.current &&
        !tipsRef.current.contains(target) &&
        tipsButtonRef.current &&
        !tipsButtonRef.current.contains(target)
      ) {
        setShowTips(false);
      }
    };

    const handleEscape = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setShowTips(false);
        tipsButtonRef.current?.focus();
      }
    };

    document.addEventListener("mousedown", handleOutsideClick);
    document.addEventListener("touchstart", handleOutsideClick);
    document.addEventListener("keydown", handleEscape);
    return () => {
      document.removeEventListener("mousedown", handleOutsideClick);
      document.removeEventListener("touchstart", handleOutsideClick);
      document.removeEventListener("keydown", handleEscape);
    };
  }, [showTips]);

  // Cleanup pending debounce on unmount
  useEffect(() => {
    return () => cancelDebounce();
  }, [cancelDebounce]);

  // Sync input value when the Zustand store is cleared externally (e.g. pressing
  // Escape or clicking the clear button).  This is an intentional synchronisation
  // between external state and local component state.
  useEffect(() => {
    if (!searchActive && searchQuery === "") {
      setInputValue(""); // eslint-disable-line react-hooks/set-state-in-effect -- syncing external store -> local state
    }
  }, [searchActive, searchQuery]);

  // A saved search run from the folder list sets the query from outside.
  useEffect(() => {
    if (searchActive && searchQuery && normalizeSearchQuery(inputValue) !== searchQuery) {
      setInputValue(searchQuery); // eslint-disable-line react-hooks/set-state-in-effect -- syncing external store -> local state
    }
    // Only when the store changes; typing must not be overwritten.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [searchQuery, searchActive]);

  useEffect(() => {
    if (autoFocus) inputRef.current?.focus();
  }, [autoFocus]);

  return (
    <div className={embedded ? "flex min-w-0 flex-1 flex-col" : "flex shrink-0 flex-col border-b border-border"}>
      <div className={embedded ? "flex items-center gap-2" : "flex items-center gap-2 px-3 py-1.5"}>
        <div className="relative flex flex-1 items-center">
          <Search className="pointer-events-none absolute left-2 size-4 text-muted-foreground" />
          <input
            ref={inputRef}
            type="text"
            name="mail-search"
            value={inputValue}
            onChange={handleChange}
            onKeyDown={handleKeyDown}
            onBlur={handleBlur}
            onFocus={() => setFocused(true)}
            role="combobox"
            aria-expanded={showRecent || showOps}
            aria-controls={recentId}
            aria-autocomplete="list"
            aria-activedescendant={(showRecent || showOps) && highlight >= 0 ? `${recentId}-${highlight}` : undefined}
            autoComplete="off"
            placeholder={isMobile ? t("placeholder") : t("placeholderShortcut")}
            data-search-input
            className="h-8 w-full rounded-md border border-border bg-background py-1 pl-8 pr-24 text-sm placeholder:text-muted-foreground focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary"
          />
          <div className="absolute right-2 flex items-center gap-1">
            {searchActive && searchQuery && (
              <button
                type="button"
                onClick={() =>
                  savedMatch ? deleteSavedSearch.mutate(savedMatch.id) : saveSearch.mutate({ query: searchQuery })
                }
                aria-label={savedMatch ? t("removeSaved") : t("save")}
                title={savedMatch ? t("savedAs", { name: savedMatch.name }) : t("saveHint")}
                className="touch-expand flex size-4 items-center justify-center rounded-sm text-muted-foreground hover:text-foreground"
              >
                {savedMatch ? <BookmarkCheck className="size-3.5 text-primary" /> : <Bookmark className="size-3.5" />}
              </button>
            )}
            {searchActive && searchQuery && (
              <button
                type="button"
                onClick={() => setFilterSource(sourceFromSearch(searchQuery))}
                disabled={!filterable}
                aria-label={t("createFilter")}
                title={filterable ? t("createFilterHint") : t("createFilterNone")}
                className="touch-expand flex size-4 items-center justify-center rounded-sm text-muted-foreground hover:text-foreground disabled:opacity-40"
              >
                <ListFilter className="size-3.5" />
              </button>
            )}
            {inputValue && (
              <button
                type="button"
                onClick={handleClear}
                aria-label={t("clear")}
                className="touch-expand flex size-4 items-center justify-center rounded-sm text-muted-foreground hover:text-foreground"
              >
                <X className="size-3.5" />
              </button>
            )}
            <button
              ref={tipsButtonRef}
              type="button"
              onClick={() => setShowTips((prev) => !prev)}
              onKeyDown={(e) => {
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  setShowTips((prev) => !prev);
                } else if (e.key === "Escape" && showTips) {
                  e.preventDefault();
                  e.stopPropagation();
                  setShowTips(false);
                }
              }}
              aria-expanded={showTips}
              aria-controls={tipsId}
              aria-label={t("tips")}
              className="touch-expand flex size-4 items-center justify-center rounded-sm text-muted-foreground hover:text-foreground"
            >
              <HelpCircle className="size-3.5" />
            </button>
          </div>

          {/* Latest searches (kept on the server). mousedown + preventDefault keeps the focus in the field. */}
          {showOps && opItems && (
            <div
              id={recentId}
              role="listbox"
              aria-label={isPersonOp ? t("people") : op === "in" || op === "folder" ? t("folders") : t("dates")}
              className="absolute left-0 top-full z-50 mt-1 w-full overflow-hidden rounded-md border border-border bg-popover py-1 shadow-md"
            >
              {opItems.map((item, i) => (
                <div
                  key={item.key}
                  id={`${recentId}-${i}`}
                  role="option"
                  aria-selected={i === highlight}
                  onMouseDown={(e) => {
                    e.preventDefault();
                    applyOp(item.insert);
                  }}
                  onMouseEnter={() => setHighlight(i)}
                  className={`flex cursor-pointer flex-col px-2.5 py-1.5 text-sm ${i === highlight ? "bg-accent" : ""}`}
                >
                  <span className="truncate">{item.label}</span>
                  {item.sub && <span className="truncate text-xs text-muted-foreground">{item.sub}</span>}
                </div>
              ))}
              {isDateOp && (
                <div className={opItems.length > 0 ? "mt-1 border-t border-border" : undefined}>
                  <MiniCalendar selected={opValue} onPick={(day) => applyOp(day)} />
                </div>
              )}
            </div>
          )}
          {showRecent && (
            <div
              id={recentId}
              role="listbox"
              aria-label={t("recent")}
              className="absolute left-0 top-full z-50 mt-1 w-full overflow-hidden rounded-md border border-border bg-popover py-1 shadow-md"
            >
              {recentShown.map((q, i) => (
                <div
                  key={q}
                  id={`${recentId}-${i}`}
                  role="option"
                  aria-selected={i === highlight}
                  onMouseDown={(e) => {
                    e.preventDefault();
                    applyRecent(q);
                  }}
                  onMouseEnter={() => setHighlight(i)}
                  className={`group flex cursor-pointer items-center gap-2 px-2.5 py-1.5 text-sm ${i === highlight ? "bg-accent" : ""}`}
                >
                  <Clock className="size-3.5 shrink-0 text-muted-foreground" />
                  <span className="min-w-0 flex-1 truncate">{q}</span>
                  <button
                    type="button"
                    tabIndex={-1}
                    aria-label={t("removeRecent", { query: q })}
                    onMouseDown={(e) => {
                      e.preventDefault();
                      e.stopPropagation();
                      forgetSearch(q);
                    }}
                    className="flex size-5 shrink-0 items-center justify-center rounded-sm text-muted-foreground opacity-60 hover:bg-muted-foreground/20 hover:text-foreground group-hover:opacity-100"
                  >
                    <X className="size-3.5" />
                  </button>
                </div>
              ))}
              {!typed && (
                <button
                  type="button"
                  tabIndex={-1}
                  onMouseDown={(e) => {
                    e.preventDefault();
                    forgetSearch();
                  }}
                  className="mt-1 w-full border-t border-border px-2.5 pt-1.5 pb-0.5 text-left text-xs text-muted-foreground hover:text-foreground"
                >
                  {t("clearRecent")}
                </button>
              )}
            </div>
          )}

          {/* Search tips popover */}
          {showTips && (
            <div
              ref={tipsRef}
              id={tipsId}
              role="dialog"
              aria-label={t("operators")}
              className="absolute left-0 top-full z-50 mt-1 w-full rounded-md border border-border bg-popover p-2 shadow-md"
            >
              <p className="mb-1.5 text-xs font-medium text-foreground">
                {t("operators")}
              </p>
              <div className="space-y-1">
                {SEARCH_TIPS.map((tip) => (
                  <button
                    key={tip.operator}
                    type="button"
                    onClick={() => handleTipClick(tip.operator)}
                    className="flex w-full items-center gap-2 rounded px-1.5 py-1 text-left text-xs transition-colors hover:bg-accent active:bg-accent/70"
                  >
                    <code className="shrink-0 rounded bg-muted px-1 py-0.5 font-mono text-[11px] text-primary">
                      {tip.operator}
                    </code>
                    <span className="min-w-0 flex-1 truncate text-muted-foreground">
                      {t(`tip.${tip.desc}`)}
                    </span>
                  </button>
                ))}
              </div>
              {filterable && (
                <button
                  type="button"
                  onClick={() => {
                    setShowTips(false);
                    setFilterSource(sourceFromSearch(searchQuery));
                  }}
                  className="mt-1.5 flex w-full items-center gap-2 border-t border-border px-1.5 pt-1.5 text-left text-xs text-primary hover:underline"
                >
                  <ListFilter className="size-3.5" />
                  {t("createFilterHint")}
                </button>
              )}
            </div>
          )}
        </div>
        {searchActive && searchResultCount != null && (
          <span className="shrink-0 text-xs text-muted-foreground">
            {t("resultCount", { count: searchResultCount })}
          </span>
        )}
      </div>

      {filterSource && <CreateFilterDialog source={filterSource} onClose={() => setFilterSource(null)} />}

      {/* Filter chips */}
      {parsed.filters.length > 0 && inputValue && (
        <div className="flex flex-wrap gap-1 px-3 pb-1.5">
          {parsed.filters.map((filter, idx) => (
            <Chip
              key={`${filter.operator}-${idx}`}
              variant={filter.negated ? "destructive" : "default"}
              onRemove={() => handleRemoveFilter(filter.raw)}
              removeLabel={t("removeFilter", { operator: filter.operator })}
            >
              {getFilterLabel(filter)}
            </Chip>
          ))}
        </div>
      )}
    </div>
  );
}

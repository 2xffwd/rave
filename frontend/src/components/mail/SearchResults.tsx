"use client";

import { formatListDate } from "@/lib/i18n/format";
import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";
import { AnimatePresence } from "framer-motion";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import { ArrowDown, ArrowUp, Loader2, Paperclip, SearchX, Star } from "lucide-react";
import { Chip } from "@/components/ui/Chip";
import { TagChips } from "./TagChips";
import { Highlighted } from "./Highlighted";
import { cn } from "@/lib/utils";
import { useUiStore } from "@/stores/useUiStore";
import { useSearch } from "@/hooks/useSearch";
import { useMessage, useUpdateFlags } from "@/hooks/useMessages";
import { useIsMobile } from "@/hooks/useIsMobile";
import { messageSelectionKey, type MessageSelectionKey } from "@/lib/messageSelection";
import { showListAvatars } from "@/lib/senderImages";
import type { AnimationMode } from "@/lib/motion/config";
import { useRememberSearch } from "@/hooks/useRecentSearches";
import {
  getFilterLabel,
  isValidCommittedSearch,
  normalizeSearchQuery,
  parseSearchQuery,
  removeFilterFromQuery,
} from "@/lib/search-parser";
import type { SearchResultItem, ThreadMessage } from "@/types/message";
import { useTranslations } from "@/lib/i18n";
import { formatFolderName } from "./FolderTree";
import { SearchQuickFilterChips } from "./QuickFilterChips";
import { ChatSearchSection } from "@/components/chat/ChatSearchSection";
import { AvatarSelectToggle } from "./SenderAvatar";
import { RowCheckbox } from "./MessageListItem";
import { BulkActionBar } from "./BulkActionBar";
import { SelectAllCheckbox } from "./SelectAllCheckbox";
import { SelectAllMatchingBanner } from "./SelectAllMatchingBanner";
import { ConversationSubRow, newestFirst } from "./ConversationSubRow";
import { conversationRowKey, useConversationRowsStore, type ListRowRef } from "@/stores/useConversationRowsStore";

/**
 * A line of the results: a hit, or (under the hit it belongs to) a message of
 * the open message's conversation, when the open message is not a hit itself.
 */
type ResultLine =
  | { kind: "hit"; key: string; result: SearchResultItem; expanded: boolean }
  | { kind: "sub"; key: string; message: ThreadMessage; hit: boolean };

/** Where a message is, as conversationRowKey. */
const keyOf = (m: { folder_name: string; uid: number }) => conversationRowKey(m.folder_name, m.uid);

/** Search results span folders: each hit's selection key carries its folder. */
const resultKey = (result: SearchResultItem): MessageSelectionKey => messageSelectionKey(result, true);

const formatDate = (dateStr: string) => formatListDate(dateStr);

/** Stands for the file name in the translated label, so the name can be marked. */
const NAME_SLOT = "\u0000";

function AttachmentLabel({
  label,
  name,
  ranges,
}: {
  label: string;
  name: string;
  ranges?: readonly (readonly [number, number])[] | null;
}) {
  const at = label.indexOf(NAME_SLOT);
  if (at < 0) return <>{label}</>;
  return (
    <>
      {label.slice(0, at)}
      <Highlighted text={name} ranges={ranges} />
      {label.slice(at + NAME_SLOT.length)}
    </>
  );
}

function SearchResultRow({
  result,
  isSelected,
  onClick,
  isBulkSelected,
  onBulkToggle,
  showAvatar,
  mobile,
  animationMode,
}: {
  result: SearchResultItem;
  isSelected: boolean;
  onClick: (e: React.MouseEvent | React.KeyboardEvent) => void;
  isBulkSelected: boolean;
  onBulkToggle: (result: SearchResultItem, shift: boolean) => void;
  showAvatar: boolean;
  mobile: boolean;
  animationMode: AnimationMode;
}) {
  const tm = useTranslations("mailList");
  const ts = useTranslations("search");
  const tagDescriptionId = useId();
  const tagNames = result.tags?.map((tag) => tag.name).join(", ");
  const sender = result.from_name || result.from_address;
  // Older cached responses have no highlights.
  const hl = result.highlights;
  const senderRanges = result.from_name ? hl?.from_name : hl?.from_address;
  const formattedDate = formatDate(result.date);
  const isUnread = !result.flags.includes("\\Seen");
  // Kept here so a click shows at once; follows the results when they reload.
  const flaggedInResult = result.flags.includes("\\Flagged");
  const [isFlagged, setIsFlagged] = useState(flaggedInResult);
  const [shownFlagged, setShownFlagged] = useState(flaggedInResult);
  if (shownFlagged !== flaggedInResult) {
    setShownFlagged(flaggedInResult);
    setIsFlagged(flaggedInResult);
  }
  const updateFlags = useUpdateFlags();
  const toggleStar = (e: React.MouseEvent | React.KeyboardEvent) => {
    e.stopPropagation();
    e.preventDefault();
    const add = !isFlagged;
    setIsFlagged(add);
    updateFlags.mutate(
      { folder: result.folder_name, uid: result.uid, flags: ["\\Flagged"], add },
      { onError: () => setIsFlagged(!add) },
    );
  };
  const toggleBulk = (shift: boolean) => onBulkToggle(result, shift);
  // How to select more than one, on hover (no tooltips on a phone).
  const selectHint = mobile ? undefined : tm("selectHint");

  // A div with the button role: the selection circle or box inside is a button.
  return (
    <div
      role="button"
      aria-describedby={tagNames ? tagDescriptionId : undefined}
      tabIndex={0}
      onClick={onClick}
      onKeyDown={(e) => {
        if (e.target !== e.currentTarget || (e.key !== "Enter" && e.key !== " ")) return;
        e.preventDefault();
        onClick(e);
      }}
      // Shift-click would otherwise select the text between the two rows.
      onMouseDown={(e) => {
        if (e.shiftKey) e.preventDefault();
      }}
      data-search-result-folder={result.folder_name}
      data-search-result-uid={result.uid}
      data-bulk-selected={isBulkSelected ? "true" : undefined}
      className={cn(
        "group/row flex w-full cursor-pointer items-start gap-2 border-b border-border px-3 py-2 text-left outline-none transition-colors focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring",
        "hover:bg-accent active:bg-accent/70",
        isUnread ? "bg-background" : "bg-transparent",
        isSelected && "bg-accent hover:bg-accent active:bg-accent/70",
      )}
    >
      {/* Selection: the sender's circle when list circles are on, else a box. */}
      {showAvatar ? (
        <AvatarSelectToggle
          name={result.from_name}
          address={result.from_address}
          selected={isBulkSelected}
          onToggle={toggleBulk}
          animationMode={animationMode}
          title={selectHint}
          className={mobile ? "mt-0.5 size-10 text-base" : "mt-0.5 size-9 text-sm"}
          checkClassName={mobile ? undefined : "size-4"}
        />
      ) : (
        <span className="mt-1 flex">
          <RowCheckbox selected={isBulkSelected} onToggle={toggleBulk} title={selectHint} />
        </span>
      )}
      <div className="flex min-w-0 flex-1 flex-col gap-0.5">
        {/* Top row: unread dot, sender, folder badge, date */}
        <div className="flex items-center gap-2">
          <span
            className={cn(
              "size-1.5 shrink-0 rounded-full",
              isUnread ? "bg-primary" : "bg-transparent",
            )}
          />
          <span className={cn(
            "min-w-0 flex-1 truncate text-sm",
            isUnread ? "font-semibold" : "font-medium",
            "text-foreground",
          )}>
            <Highlighted text={sender} ranges={senderRanges} />
          </span>
          <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-[10px] font-medium text-muted-foreground">
            {formatFolderName(result.folder_name)}
          </span>
          <span className={cn("shrink-0 text-xs", "text-muted-foreground")}>
            {formattedDate}
          </span>
          {/* The row is a button, so the star is a span with the button role. */}
          <span
            role="button"
            tabIndex={0}
            aria-label={isFlagged ? tm("unstar") : tm("star")}
            onClick={toggleStar}
            onKeyDown={(e) => {
              if (e.key === "Enter" || e.key === " ") toggleStar(e);
            }}
            className="flex size-5 shrink-0 items-center justify-center rounded-sm hover:bg-muted-foreground/20"
          >
            <Star className={cn("size-3.5", isFlagged ? "fill-amber-400 text-amber-400" : "text-muted-foreground/40")} />
          </span>
        </div>

        {/* Subject + attachment */}
        <div className="flex items-center gap-2 pl-3.5">
          <span className={cn(
            "min-w-0 flex-1 truncate text-sm",
            isUnread ? "font-medium" : "font-normal",
            "text-foreground",
          )}>
            {result.subject ? <Highlighted text={result.subject} ranges={hl?.subject} /> : tm("noSubject")}
          </span>
          {result.has_attachments && (
            <Paperclip className="size-3.5 shrink-0 text-muted-foreground" />
          )}
        </div>

        <TagChips tags={result.tags} className="ml-3.5" describedByRow />
        {tagNames && <span hidden id={tagDescriptionId}>{tagNames}</span>}

        {/* Snippet */}
        {result.snippet && !result.attachment_match?.snippet && (
          <p className="truncate pl-3.5 text-xs text-muted-foreground" data-testid="search-snippet">
            <Highlighted text={result.snippet} ranges={hl?.snippet} />
          </p>
        )}

        {/* Where in the attachments it matched. The snippet is text from an
            untrusted file: rendered as text (the terms in <mark>), never as HTML. */}
        {result.attachment_match && (
          <p className="flex min-w-0 items-center gap-1 pl-3.5 text-xs text-muted-foreground" data-testid="attachment-match">
            <Paperclip className="size-3 shrink-0" aria-hidden />
            <span className="shrink-0 font-medium">
              <AttachmentLabel
                label={ts("matchInAttachment", { name: NAME_SLOT })}
                name={result.attachment_match.name}
                ranges={result.attachment_match.name_highlights}
              />
            </span>
            {result.attachment_match.snippet && (
              <span className="min-w-0 truncate">
                –{" "}
                <Highlighted
                  text={result.attachment_match.snippet}
                  ranges={result.attachment_match.snippet_highlights}
                />
              </span>
            )}
          </p>
        )}
      </div>
    </div>
  );
}

/** Results useSearch asks for first: a search that fills them may have more. */
const SEARCH_FIRST_PAGE = 200;

export function SearchResults() {
  const t = useTranslations("search");
  const searchQuery = useUiStore((s) => s.searchQuery);
  const setSearchQuery = useUiStore((s) => s.setSearchQuery);
  const setSearchActive = useUiStore((s) => s.setSearchActive);
  const setActiveFolder = useUiStore((s) => s.setActiveFolder);
  const selectMessage = useUiStore((s) => s.selectMessage);
  const activeFolder = useUiStore((s) => s.activeFolder);
  const selectedMessageUid = useUiStore((s) => s.selectedMessageUid);
  const listCursorUid = useUiStore((s) => s.listCursorUid);
  const searchSortOrder = useUiStore((s) => s.searchSortOrder);
  const setSearchSortOrder = useUiStore((s) => s.setSearchSortOrder);
  const setSearchResultCount = useUiStore((s) => s.setSearchResultCount);
  const selectedMessageUids = useUiStore((s) => s.selectedMessageUids);
  const toggleBulkSelect = useUiStore((s) => s.toggleBulkSelect);
  const selectAllMessages = useUiStore((s) => s.selectAllMessages);
  const clearBulkSelection = useUiStore((s) => s.clearBulkSelection);
  const effectiveAnimationMode = useUiStore((s) => s.effectiveAnimationMode);
  const isMobile = useIsMobile();
  const listAvatarsPhone = useUiStore((s) => s.listAvatarsPhone);
  const listAvatarsWide = useUiStore((s) => s.listAvatarsWide);
  const showAvatars = showListAvatars({ list_avatars_phone: listAvatarsPhone, list_avatars_wide: listAvatarsWide }, isMobile);
  const listTransition = {
    initial: { opacity: 0, y: 6 },
    animate: {
      opacity: 1,
      y: 0,
      transition: { duration: 0.22, ease: [0.2, 0, 0, 1] as const },
    },
    exit: {
      opacity: 0,
      y: 3,
      transition: { duration: 0.14, ease: [0.2, 0, 0, 1] as const },
    },
  };

  const itemTransition = {
    initial: { opacity: 0, x: 6 },
    animate: {
      opacity: 1,
      x: 0,
      transition: { duration: 0.18, ease: [0.2, 0, 0, 1] as const },
    },
    exit: {
      opacity: 0,
      x: -3,
      transition: { duration: 0.1, ease: [0.2, 0, 0, 1] as const },
    },
  };

  const normalizedSearchQuery = normalizeSearchQuery(searchQuery);
  const hasValidCommittedSearch = isValidCommittedSearch(normalizedSearchQuery);

  const {
    data,
    isLoading,
    isError,
    isFetchingNextPage,
    hasNextPage,
    serverHitsMerged,
    fetchNextPage,
  } = useSearch(searchQuery, undefined, searchSortOrder);

  // Parse filters for display in the results header
  const parsed = parseSearchQuery(normalizedSearchQuery);

  const handleRemoveFilter = useCallback(
    (filterRaw: string) => {
      const nextQuery = normalizeSearchQuery(removeFilterFromQuery(searchQuery, filterRaw));
      const hasValidNextQuery = isValidCommittedSearch(nextQuery);
      setSearchQuery(hasValidNextQuery ? nextQuery : "");
      setSearchActive(hasValidNextQuery);
    },
    [searchQuery, setSearchQuery, setSearchActive],
  );

  const scrollRef = useRef<HTMLDivElement>(null);
  const sentinelRef = useRef<HTMLDivElement>(null);
  const prevSelectionKeyRef = useRef<string | null>(null);

  const results = useMemo(() => data?.pages.flatMap((p) => p.results) ?? [], [data?.pages]);
  const totalCount = data?.pages[0]?.total_count ?? 0;

  // Sync result count to the store so sibling components (e.g. SearchBar) can
  // read it without subscribing to the full query cache.
  useEffect(() => {
    setSearchResultCount(hasValidCommittedSearch ? totalCount : null);
    return () => setSearchResultCount(null);
  }, [totalCount, hasValidCommittedSearch, setSearchResultCount]);

  // ----- The open message's conversation under its hit -----
  // A message opened from the thread view that is not a hit itself (an older
  // message, a reply in Sent) is shown under the hit of its conversation the
  // user came from (on a reload, the conversation's newest hit): the hit
  // expands into the conversation's messages, the open one highlighted. The
  // others that are no hits are subdued. Derived from the open message, as in
  // the folder list: opening a hit folds it away again. Search results carry
  // no thread counts, so there is no badge to expand a hit by hand.
  // The open message's details are the reading pane's query (from its cache;
  // after Escape the message under the cursor, open just before), which lists
  // its conversation: nothing more is loaded and nothing is marked read.
  const openUid = selectedMessageUid ?? listCursorUid;
  const openKey = openUid == null ? null : conversationRowKey(activeFolder, openUid);
  const openDetailQuery = useMessage(openUid == null ? "" : activeFolder, openUid ?? 0);
  const openDetail =
    openDetailQuery.data && openDetailQuery.data.uid === openUid && openDetailQuery.data.folder_name === activeFolder
      ? openDetailQuery.data
      : null;
  const hitKeys = useMemo(() => new Set(results.map(keyOf)), [results]);
  const openIsHit = openKey !== null && hitKeys.has(openKey);
  // The hit last open: the one a jump in the thread view came from.
  const [cameFrom, setCameFrom] = useState<string | null>(null);
  if (openIsHit && openKey !== cameFrom) setCameFrom(openKey);
  // The last conversation seen, kept while the next message of it loads (a
  // jump from one of its messages to another), so the hit stays expanded.
  const detailThread = openDetail?.thread ?? null;
  const [lastThread, setLastThread] = useState<ThreadMessage[] | null>(null);
  if (detailThread && detailThread !== lastThread) setLastThread(detailThread);
  const thread = useMemo(() => {
    const t = detailThread ?? lastThread;
    return t && openKey && t.some((m) => keyOf(m) === openKey) ? t : null;
  }, [detailThread, lastThread, openKey]);
  const expandedHit = useMemo(() => {
    if (openIsHit || !thread) return null;
    const inThread = new Set(thread.map(keyOf));
    const hits = results.filter((r) => inThread.has(keyOf(r)));
    if (hits.length === 0) return null;
    return hits.find((r) => keyOf(r) === cameFrom) ?? hits.reduce((a, b) => (b.date_epoch > a.date_epoch ? b : a));
  }, [openIsHit, thread, results, cameFrom]);

  const lines = useMemo<ResultLine[]>(() => {
    const out: ResultLine[] = [];
    for (const result of results) {
      const expanded = result === expandedHit;
      const key = `${result.folder_name}-${result.uid}`;
      out.push({ kind: "hit", key, result, expanded });
      if (!expanded || !thread) continue;
      for (const m of newestFirst(thread)) {
        out.push({ kind: "sub", key: `sub:${key}:${m.folder_name}:${m.uid}`, message: m, hit: hitKeys.has(keyOf(m)) });
      }
    }
    return out;
  }, [results, expandedHit, thread, hitKeys]);

  // The line shown as open (or under the cursor): the message's sub-row, else its hit.
  const highlightIdx = useMemo(() => {
    if (openKey === null) return -1;
    const sub = lines.findIndex((l) => l.kind === "sub" && keyOf(l.message) === openKey);
    return sub >= 0 ? sub : lines.findIndex((l) => l.kind === "hit" && keyOf(l.result) === openKey);
  }, [lines, openKey]);
  const highlightIsSub = lines[highlightIdx]?.kind === "sub";

  // What j / k step through (useKeyboardShortcuts): the lines on screen, an
  // expanded hit's conversation instead of the hit (which is one of its messages).
  const setSearchOrder = useConversationRowsStore((s) => s.setSearchOrder);
  useEffect(() => {
    const order: ListRowRef[] = [];
    let at = -1;
    lines.forEach((line, i) => {
      if (line.kind === "hit" && line.expanded) return;
      const m = line.kind === "hit" ? line.result : line.message;
      if (i === highlightIdx) at = order.length;
      order.push({ folder: m.folder_name, uid: m.uid });
    });
    setSearchOrder(order, at);
  }, [lines, highlightIdx, setSearchOrder]);
  useEffect(() => () => setSearchOrder(null), [setSearchOrder]);

  // Scroll the open line into view: the open hit, or the open message's line
  // in its expanded hit (once more when that turns up, its conversation loaded).
  useEffect(() => {
    if (selectedMessageUid == null || results.length === 0) return;

    const selectionKey = `${activeFolder}:${selectedMessageUid}|${highlightIsSub ? "sub" : "hit"}`;
    if (selectionKey === prevSelectionKeyRef.current) return;

    const scrollEl = scrollRef.current;
    if (!scrollEl) return;

    const selectedRow = highlightIsSub
      ? Array.from(scrollEl.querySelectorAll<HTMLElement>("[data-search-sub-row]")).find(
          (el) => el.dataset.searchSubRow === `${activeFolder}:${selectedMessageUid}`,
        )
      : (scrollEl.querySelector(
          `[data-search-result-folder="${activeFolder}"][data-search-result-uid="${selectedMessageUid}"]`,
        ) as HTMLElement | null);
    if (!selectedRow) return;

    prevSelectionKeyRef.current = selectionKey;

    const scrollRect = scrollEl.getBoundingClientRect();
    const rowRect = selectedRow.getBoundingClientRect();
    const rowTop = rowRect.top - scrollRect.top + scrollEl.scrollTop;
    const rowBottom = rowTop + rowRect.height;
    const viewTop = scrollEl.scrollTop;
    const viewBottom = viewTop + scrollEl.clientHeight;
    const buffer = rowRect.height * 3;

    if (rowTop < viewTop + buffer) {
      scrollEl.scrollTop = Math.max(0, rowTop - buffer);
    } else if (rowBottom > viewBottom - buffer) {
      scrollEl.scrollTop = rowBottom - scrollEl.clientHeight + buffer;
    }
  }, [selectedMessageUid, activeFolder, results.length, highlightIsSub]);

  // rootMargin "30%" is 30% of the scroll container's visible height —
  // constant regardless of total content length, adapts to device size.
  useEffect(() => {
    const sentinel = sentinelRef.current;
    if (!sentinel || !hasNextPage) return;
    const observer = new IntersectionObserver(
      (entries) => { if (entries[0]?.isIntersecting) fetchNextPage(); },
      { root: scrollRef.current, rootMargin: "30%" },
    );
    observer.observe(sentinel);
    return () => observer.disconnect();
  }, [hasNextPage, fetchNextPage]);

  const rememberSearch = useRememberSearch();
  // Anchor for Shift-click range selection.
  const anchorKeyRef = useRef<MessageSelectionKey | null>(null);

  /**
   * Open a hit, or a message of an expanded hit's conversation (in its own
   * folder); a selection stays, as in a folder (its keys carry each hit's folder).
   */
  const openResult = useCallback(
    (result: { folder_name: string; uid: number }) => {
      rememberSearch(searchQuery);
      setActiveFolder(result.folder_name);
      if (selectedMessageUids.length > 0) selectAllMessages(selectedMessageUids);
      selectMessage(result.uid);
    },
    [rememberSearch, searchQuery, setActiveFolder, selectMessage, selectAllMessages, selectedMessageUids],
  );
  const subRowHeight = isMobile ? 52 : 36;
  const notAHit = t("notAHit");

  // As in the message list: Ctrl/⌘-click toggles a hit, Shift-click selects the
  // range from the last clicked or toggled one, a plain click opens it.
  const handleResultClick = useCallback(
    (result: SearchResultItem, e: React.MouseEvent | React.KeyboardEvent) => {
      const key = resultKey(result);
      if (e.metaKey || e.ctrlKey) {
        // Starting a selection while reading a hit takes that one in too.
        const open = results.find((r) => r.folder_name === activeFolder && r.uid === selectedMessageUid);
        const openKey = open ? resultKey(open) : null;
        if (selectedMessageUids.length === 0 && openKey != null && openKey !== key) {
          selectAllMessages([openKey, key]);
        } else {
          toggleBulkSelect(key);
        }
        anchorKeyRef.current = key;
        return;
      }
      if (e.shiftKey && anchorKeyRef.current != null) {
        const keys = results.map(resultKey);
        const a = keys.indexOf(anchorKeyRef.current);
        const b = keys.indexOf(key);
        if (a !== -1 && b !== -1) {
          selectAllMessages(keys.slice(Math.min(a, b), Math.max(a, b) + 1));
          return;
        }
      }
      anchorKeyRef.current = key;
      openResult(result);
    },
    [results, activeFolder, selectedMessageUid, selectedMessageUids, selectAllMessages, toggleBulkSelect, openResult],
  );

  // The circle or box: toggles the hit, or with Shift adds the range from the
  // last toggled (or clicked) one.
  const handleBulkToggle = useCallback(
    (result: SearchResultItem, shift: boolean) => {
      const key = resultKey(result);
      const anchor = anchorKeyRef.current;
      anchorKeyRef.current = key;
      if (shift && anchor != null && anchor !== key) {
        const keys = results.map(resultKey);
        const a = keys.indexOf(anchor);
        const b = keys.indexOf(key);
        if (a !== -1 && b !== -1) {
          const range = keys.slice(Math.min(a, b), Math.max(a, b) + 1);
          selectAllMessages([...selectedMessageUids, ...range.filter((k) => !selectedMessageUids.includes(k))]);
          return;
        }
      }
      toggleBulkSelect(key);
    },
    [results, selectedMessageUids, selectAllMessages, toggleBulkSelect],
  );

  // Select all takes the loaded results.
  const selectedSet = useMemo(() => new Set(selectedMessageUids), [selectedMessageUids]);
  const allSelected = results.length > 0 && results.every((r) => selectedSet.has(resultKey(r)));
  const someSelected = selectedMessageUids.length > 0 && !allSelected;
  const handleSelectAllToggle = useCallback(() => {
    if (allSelected) clearBulkSelection();
    else selectAllMessages(results.map(resultKey));
  }, [allSelected, results, clearBulkSelection, selectAllMessages]);
  // Wider layouts: the count and sort row turns into the selection bar in
  // place, as the list's header does (phones use the top app bar).
  const desktopSelecting = !isMobile && selectedMessageUids.length > 0;

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      {/* Quick filters: their operators in the query */}
      {hasValidCommittedSearch && <SearchQuickFilterChips />}

      {/* The chat messages that match the same query */}
      {hasValidCommittedSearch && <ChatSearchSection query={normalizedSearchQuery} />}

      {/* Loading state (initial load only) */}
      {isLoading && (
        <div className="flex flex-1 items-center justify-center">
          <Loader2 className="size-6 animate-spin text-muted-foreground" />
        </div>
      )}

      {/* Error state */}
      {isError && (
        <div className="flex flex-1 flex-col items-center justify-center gap-2 px-4 text-center">
          <p className="text-sm text-muted-foreground">
            {t("loadFailed")}
          </p>
        </div>
      )}

      {/* Empty state */}
      {!isLoading && !isError && hasValidCommittedSearch && results.length === 0 && (
        <div className="flex flex-1 flex-col items-center justify-center gap-3 px-4 text-center">
          <SearchX className="size-10 text-muted-foreground/40" strokeWidth={1.25} />
          <div>
            <p className="text-sm font-medium text-muted-foreground">{t("noResults")}</p>
            <p className="mt-0.5 text-xs text-muted-foreground/70">{t("noResultsHint")}</p>
          </div>
        </div>
      )}

      {/* Results list with infinite scroll */}
      {!isLoading && !isError && hasValidCommittedSearch && (
        <>
          {/* Result count header */}
          {results.length > 0 && (
            <div
              data-testid="search-results-header"
              data-selecting={desktopSelecting ? "true" : undefined}
              className={cn("shrink-0 border-b border-border px-3 py-1", desktopSelecting && "bg-muted/50")}
            >
              <div className="flex h-6 items-center justify-between gap-2">
                <div className={cn("flex min-w-0 items-center gap-2", desktopSelecting && "flex-1")}>
                  <span className="hidden md:flex">
                    <SelectAllCheckbox
                      allSelected={allSelected}
                      someSelected={someSelected}
                      empty={results.length === 0}
                      onToggle={handleSelectAllToggle}
                    />
                  </span>
                  {desktopSelecting ? (
                    <BulkActionBar />
                  ) : (
                    <span className="truncate text-xs text-muted-foreground">
                      {results.length < totalCount
                        ? t("showingOf", { shown: results.length, total: totalCount })
                        : t("resultCount", { count: totalCount })}
                    </span>
                  )}
                </div>
                {!desktopSelecting && (
                <button
                  type="button"
                  onClick={() => setSearchSortOrder(searchSortOrder === "date_desc" ? "date_asc" : "date_desc")}
                  className="flex items-center gap-1 rounded px-1.5 py-0.5 text-xs text-muted-foreground transition-colors hover:bg-accent active:bg-accent/70 hover:text-foreground"
                  title={searchSortOrder === "date_desc" ? t("newestFirst") : t("oldestFirst")}
                >
                  {searchSortOrder === "date_desc" ? (
                    <ArrowDown className="size-3" />
                  ) : (
                    <ArrowUp className="size-3" />
                  )}
                  {t("date")}
                </button>
                )}
              </div>
              {parsed.filters.length > 0 && (
                <div className="mt-1 flex flex-wrap gap-1">
                  {parsed.filters.map((filter, idx) => (
                    <Chip
                      key={`${filter.operator}-${idx}`}
                      onRemove={() => handleRemoveFilter(filter.raw)}
                      removeLabel={t("removeFilter", { operator: filter.operator })}
                    >
                      {getFilterLabel(filter)}
                    </Chip>
                  ))}
                </div>
              )}
            </div>
          )}

          {/* "Select all N matching": the first page only holds part of a large search.
              Not with the IMAP server's extra hits in the list: the set would leave them out. */}
          {results.length > 0 && (
            <SelectAllMatchingBanner
              loaded={results.length}
              allLoadedSelected={allSelected}
              more={!serverHitsMerged && (!!hasNextPage || results.length >= SEARCH_FIRST_PAGE)}
            />
          )}

          <AnimatePresence initial={false}>
            {results.length > 0 && (
              <AnimatedDiv
                key="search-results-list"
                ref={scrollRef}
                data-testid="search-results-list-transition"
                variants={listTransition}
                initial={listTransition.initial}
                animate={listTransition.animate}
                exit={listTransition.exit}
                className="min-h-0 flex-1 overflow-y-auto"
              >
                <AnimatePresence initial={false}>
                  {lines.map((line, i) => {
                    if (line.kind === "sub") {
                      const highlighted = i === highlightIdx;
                      return (
                        <AnimatedDiv
                          key={line.key}
                          data-testid="search-results-item-transition"
                          data-search-sub-row={`${line.message.folder_name}:${line.message.uid}`}
                          variants={itemTransition}
                          initial={itemTransition.initial}
                          animate={itemTransition.animate}
                          exit={itemTransition.exit}
                          style={{ height: subRowHeight }}
                        >
                          <ConversationSubRow
                            message={line.message}
                            activeFolder={activeFolder}
                            showFolder
                            isSelected={highlighted && selectedMessageUid !== null}
                            isCursor={highlighted && selectedMessageUid === null && listCursorUid !== null}
                            density="comfortable"
                            mobile={isMobile}
                            subdued={!line.hit}
                            title={line.hit ? undefined : notAHit}
                            onOpen={openResult}
                          />
                        </AnimatedDiv>
                      );
                    }
                    const result = line.result;
                    return (
                    <AnimatedDiv
                      key={line.key}
                      data-testid="search-results-item-transition"
                      variants={itemTransition}
                      initial={itemTransition.initial}
                      animate={itemTransition.animate}
                      exit={itemTransition.exit}
                      className={
                        activeFolder === result.folder_name && listCursorUid === result.uid
                          ? "ring-2 ring-inset ring-primary/50"
                          : undefined
                      }
                    >
                      <SearchResultRow
                        result={result}
                        isSelected={
                          activeFolder === result.folder_name &&
                          selectedMessageUid === result.uid
                        }
                        onClick={(e) => handleResultClick(result, e)}
                        isBulkSelected={selectedSet.has(resultKey(result))}
                        onBulkToggle={handleBulkToggle}
                        showAvatar={showAvatars}
                        mobile={isMobile}
                        animationMode={effectiveAnimationMode}
                      />
                    </AnimatedDiv>
                    );
                  })}
                </AnimatePresence>
                <div ref={sentinelRef} className="h-px" />
                {isFetchingNextPage && (
                  <div className="flex justify-center py-3">
                    <Loader2 className="size-4 animate-spin text-muted-foreground" />
                  </div>
                )}
              </AnimatedDiv>
            )}
          </AnimatePresence>
        </>
      )}
    </div>
  );
}

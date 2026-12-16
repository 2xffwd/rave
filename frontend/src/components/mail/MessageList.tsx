"use client";

import { isPhoneLayout } from "@/lib/layout";
import { showListAvatars } from "@/lib/senderImages";
import { setSenderImageLookupsPaused } from "@/hooks/useSenderImage";
import { recallDraft } from "@/lib/recentDrafts";
import { useRef, useCallback, useEffect, useMemo, useState, useLayoutEffect } from "react";
import { toast } from "sonner";
import { useVirtualizer } from "@tanstack/react-virtual";
import { AnimatePresence } from "framer-motion";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import { PenLine, PanelBottom, PanelRight, Inbox, Tag, RefreshCw } from "lucide-react";
import { useMessages, useMessage, useMessageByMessageId, useRefreshFolder } from "@/hooks/useMessages";
import { usePullToRefresh } from "@/hooks/usePullToRefresh";
import { useSnoozedFolder, useSnoozeTimes } from "@/hooks/useSnooze";
import { mutedKey, useMutedMessages } from "@/hooks/useMute";
import { useFollowUps } from "@/hooks/useFollowUps";
import { useTags, useTagMessages } from "@/hooks/useTags";
import { useGetDraftAttachments, useOutboxList } from "@/hooks/useCompose";
import { extractHeader, buildReplyQuoteHtml, buildReplyQuoteText } from "@/lib/email-utils";
import { createFadeSlideVariants, type MotionVariants } from "@/lib/motion/variants";
import type { AnimationMode } from "@/lib/motion/config";
import { ANIMATION_MODES } from "@/lib/motion/config";
import { messageSelectionKey, type MessageSelectionKey } from "@/lib/messageSelection";
import { useUiStore } from "@/stores/useUiStore";
import { useIsMobile } from "@/hooks/useIsMobile";
import { useLayoutPrefs } from "@/hooks/useLayoutPrefs";
import { useComposeStore } from "@/stores/useComposeStore";
import { MessageListItem, messageRowHeight } from "./MessageListItem";
import { ConversationSubRow, newestFirst } from "./ConversationSubRow";
import type { MessageHeader, ThreadMessage } from "@/types/message";
import { useConversationThreads } from "@/hooks/useConversationThreads";
import { conversationRowKey, useConversationRowsStore, type ListRowRef } from "@/stores/useConversationRowsStore";
import { SnoozeSheet } from "./SnoozeSheet";
import { useRowSwipe } from "@/hooks/useSwipeActions";
import { formatFolderName, isDraftsFolder } from "./FolderTree";
import { useListScope, useListTitle } from "@/hooks/useFolderSources";
import { QuickFilterChips } from "@/components/mail/QuickFilterChips";
import { BulkActionBar } from "./BulkActionBar";
import { SelectAllCheckbox } from "./SelectAllCheckbox";
import { SelectAllMatchingBanner } from "./SelectAllMatchingBanner";
import { EmptyFolderButton, EmptyFolderDialog } from "./EmptyFolderDialog";
import { useFolders } from "@/hooks/useFolders";
import { mixesAccounts, useMailSourcesState } from "@/hooks/useMailSources";
import { emptiableKind } from "@/lib/swipe";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { useTranslations } from "@/lib/i18n";

/** Faster than this (about 50 rows a second) the list looks up no sender images. */
const FAST_SCROLL_PX_PER_MS = 3;

/** At most this many pages are loaded to find the open message's row (50 rows each). */
const SEEK_PAGES = 20;

/** Pre-computed fade-slide variants keyed by animation mode — avoids per-render allocation. */
const ROW_MOTION_VARIANTS_BY_MODE: Record<AnimationMode, MotionVariants> = Object.fromEntries(
  ANIMATION_MODES.map((mode) => [mode, createFadeSlideVariants(mode, "y")]),
) as Record<AnimationMode, MotionVariants>;

/**
 * A line of the list: a message's (or conversation's) row, a message of an
 * expanded conversation under it, or the line shown while an expanded
 * conversation's messages load.
 */
type DisplayRow =
  | { kind: "message"; key: MessageSelectionKey; message: MessageHeader; expanded: boolean }
  | { kind: "sub"; key: string; parent: MessageHeader; message: ThreadMessage }
  | { kind: "loading"; key: string; parent: MessageHeader };

function SkeletonRows({ count, height, compact }: { count: number; height: number; compact: boolean }) {
  return (
    <div className="flex flex-col">
      {Array.from({ length: count }).map((_, i) => (
        <div
          key={i}
          className="flex items-center gap-3 border-b border-border px-3"
          style={{ height }}
        >
          <div className="h-2 w-2 animate-pulse rounded-full bg-muted shrink-0" />
          {compact ? (
            <>
              <div className="h-2.5 w-20 animate-pulse rounded bg-muted shrink-0" />
              <div className="h-2.5 flex-1 animate-pulse rounded bg-muted" />
              <div className="h-2.5 w-10 animate-pulse rounded bg-muted shrink-0" />
            </>
          ) : (
            <div className="flex flex-1 flex-col gap-1.5">
              <div className="flex items-center gap-2">
                <div className="h-2.5 w-24 animate-pulse rounded bg-muted" />
                <div className="h-2.5 flex-1 animate-pulse rounded bg-muted" />
                <div className="h-2.5 w-10 animate-pulse rounded bg-muted" />
              </div>
              <div className="h-2 w-3/4 animate-pulse rounded bg-muted/60" />
            </div>
          )}
        </div>
      ))}
    </div>
  );
}


/** Parse the draft UUID from a Message-ID header value like `<uuid@draft>`. */
function parseDraftUuid(rawHeaders: string): string | null {
  const match = rawHeaders.match(/Message-ID:\s*<([^@\s>]+)@draft>/i);
  return match ? match[1] : null;
}

/** Turns the reading pane off, or back on where it was (Settings → Reading). */
function ToggleReadingPaneButton() {
  const position = useUiStore((s) => s.readingPane);
  const last = useUiStore((s) => s.lastReadingPane);
  const { setReadingPane } = useLayoutPrefs();
  const t = useTranslations("mailList");
  const visible = position !== "off";
  const Icon = (visible ? position : last) === "bottom" ? PanelBottom : PanelRight;

  return (
    <button
      type="button"
      aria-label={visible ? t("hideReadingPane") : t("showReadingPane")}
      onClick={() => {
        if (!visible) {
          setReadingPane(last);
          return;
        }
        // Hiding the pane closes the open message, so the list takes the width
        // (with the pane off, an open message would fill the view instead).
        useUiStore.getState().closeMessage();
        setReadingPane("off");
      }}
      className={cn(
        "hidden md:flex size-6 items-center justify-center rounded transition-colors hover:bg-accent active:bg-accent/70",
        !visible && "text-primary",
      )}
    >
      <Icon className="size-3.5" />
    </button>
  );
}

export function MessageList() {
  const t = useTranslations("mailList");
  const tc = useTranslations("common");
  const activeFolder = useUiStore((s) => s.activeFolder);
  const activeYear = useUiStore((s) => s.activeYear);
  const activeSource = useUiStore((s) => s.activeSource);
  const listFilters = useUiStore((s) => s.listFilters);
  const scope = useListScope();
  const listTitle = useListTitle();
  const snoozedFolder = useSnoozedFolder();
  const snoozeTimes = useSnoozeTimes();
  const mutedMessages = useMutedMessages();
  const followUps = useFollowUps();
  // Drafts scheduled with "Send later": shown as scheduled and not opened for
  // editing, so the message can't be sent a second time from Drafts.
  const { data: outboxData } = useOutboxList();
  const inDrafts = isDraftsFolder(activeFolder);
  // The trash and the spam folder can be emptied in one go. The count is the
  // whole folder's, from the folder list: emptying takes all of it.
  const { data: foldersData } = useFolders();
  const activeFolderEntry = foldersData?.folders.find((f) => f.name === activeFolder);
  const emptyKind = activeFolderEntry ? emptiableKind(activeFolderEntry, foldersData?.folders) : null;
  const folderTotal = activeFolderEntry?.total_count ?? 0;
  const [emptyOpen, setEmptyOpen] = useState(false);
  const scheduledDrafts = useMemo(() => {
    const out = new Map<number, Date>();
    if (!inDrafts) return out;
    for (const e of outboxData?.entries ?? []) {
      if (e.scheduled && e.state !== "failed" && e.draft_uid != null) out.set(e.draft_uid, new Date(e.send_after));
    }
    return out;
  }, [inDrafts, outboxData]);
  const activeTagId = useUiStore((s) => s.activeTagId);
  const density = useUiStore((s) => s.density);
  const selectedMessageUid = useUiStore((s) => s.selectedMessageUid);
  const selectMessage = useUiStore((s) => s.selectMessage);
  const listCursorUid = useUiStore((s) => s.listCursorUid);
  const selectedMessageUids = useUiStore((s) => s.selectedMessageUids);
  const bulkSelectMode = useUiStore((s) => s.bulkSelectMode);
  // On a phone selection mode lasts while something is selected (the top bar is the selection bar).
  const phoneSelecting = selectedMessageUids.length > 0;
  const keyboardNav = useUiStore((s) => s.keyboardNav);
  const effectiveAnimationMode = useUiStore((s) => s.effectiveAnimationMode);
  const toggleBulkSelect = useUiStore((s) => s.toggleBulkSelect);
  const selectAllMessages = useUiStore((s) => s.selectAllMessages);
  const clearBulkSelection = useUiStore((s) => s.clearBulkSelection);
  const shouldAnimateRows = effectiveAnimationMode !== "off";

  const folderQuery = useMessages(activeFolder, scope);
  const tagQuery = useTagMessages(activeTagId);
  const { data: tagsData } = useTags();

  // Select the right data source based on whether a tag filter is active.
  const isTagView = !!activeTagId;
  const data = isTagView ? undefined : folderQuery.data;
  // isPending, not isLoading: the folder query waits (disabled) for the folder list after a
  // reload, and isLoading is false then, which showed "No messages" for a moment.
  const isLoading = isTagView ? tagQuery.isLoading : folderQuery.isPending;
  const isFetching = isTagView ? tagQuery.isFetching : folderQuery.isFetching;
  const isError = isTagView ? tagQuery.isError : folderQuery.isError;
  const refetch = isTagView ? tagQuery.refetch : folderQuery.refetch;
  const fetchNextPage = folderQuery.fetchNextPage;
  const hasNextPage = isTagView ? false : folderQuery.hasNextPage;
  const isFetchingNextPage = isTagView ? false : folderQuery.isFetchingNextPage;

  // Flatten all pages into a single array of messages.
  const folderMessages = useMemo(() => data?.pages.flatMap((page) => page.messages) ?? [], [data]);
  const tagData = tagQuery.data;
  const messages = useMemo(
    () => (isTagView ? (tagData?.messages ?? []) : folderMessages),
    [isTagView, tagData, folderMessages],
  );
  // Account colour dots only where the rows come from more than one account.
  const mailSources = useMailSourcesState();
  const accountDots = useMemo(() => mixesAccounts(messages, mailSources), [messages, mailSources]);
  const totalCount = isTagView
    ? (tagQuery.data?.total_count ?? 0)
    : (data?.pages[0]?.total_count ?? 0);
  const isSyncing = data?.pages[0]?.syncing ?? false;

  // Opening a folder shows its newest message, like a desktop client. Only once per
  // folder visit (closing the message keeps the pane empty), not on phones (it would
  // leave the list), and not in Drafts (a draft opens in the composer). The message
  // stays unread until the user picks it.
  const isMobile = useIsMobile();
  const listAvatarsPhone = useUiStore((s) => s.listAvatarsPhone);
  const listAvatarsWide = useUiStore((s) => s.listAvatarsWide);
  const showAvatars = showListAvatars({ list_avatars_phone: listAvatarsPhone, list_avatars_wide: listAvatarsWide }, isMobile);
  const autoOpenMessage = useUiStore((s) => s.autoOpenMessage);
  const autoOpenedFor = useRef<string | null>(null);
  // While a new folder (or year, account, filter) loads, the list still shows the
  // previous one's rows (keepPreviousData): wait for the new rows, or the visit is
  // spent on a message of the folder left behind.
  const showingPrevious = !isTagView && folderQuery.isPlaceholderData;
  const newestUid = showingPrevious ? undefined : messages[0]?.uid;
  useEffect(() => {
    // useIsMobile is false during the first render, so read the layout directly.
    const phone = isMobile || isPhoneLayout();
    if (isTagView || phone || newestUid === undefined) return;
    const visit = `${activeFolder}\n${activeYear ?? ""}\n${activeSource ?? ""}\n${listFilters.join(",")}`;
    if (autoOpenedFor.current === visit) return;
    autoOpenedFor.current = visit;
    // Not without a reading pane: the message would cover the list.
    // Nor over a message the user has open or just closed (the list comes back
    // at it after a search, not at the newest).
    const { selectedMessageUid: current, listCursorUid: cursor, readingPane, bulkSelectMode: bulk } = useUiStore.getState();
    if (current !== null || cursor !== null || readingPane === "off" || bulk) return;
    if (isDraftsFolder(activeFolder)) return;
    autoOpenMessage(newestUid);
  }, [activeFolder, activeYear, activeSource, listFilters, newestUid, isTagView, isMobile, autoOpenMessage]);

  // Swipe actions on the phone's rows (Settings → Mobile).
  const { swipe, snoozeTarget, closeSnooze, pickSnooze } = useRowSwipe(isMobile, effectiveAnimationMode === "off");

  // Resolve tag name for header display.
  const activeTagName = tagsData?.tags.find((t) => t.id === activeTagId)?.name;

  // ----- Draft open state machine -----
  // Step 1: click draft → fetch message detail → extract UUID + In-Reply-To → trigger step 2.
  // Step 2: wait for attachments + original message (if reply) → build quote → open compose.
  const openDraft = useComposeStore((s) => s.openDraft);
  const [pendingDraft, setPendingDraft] = useState<{ folder: string; uid: number } | null>(null);
  const [pendingDraftUuid, setPendingDraftUuid] = useState<string | null>(null);
  // Message-ID of the original message being replied to, set in step 1, cleared in step 2.
  const [pendingInReplyToId, setPendingInReplyToId] = useState<string | null>(null);
  // Holds the fetched detail between step 1 and step 2.
  const pendingDetailRef = useRef<import("@/types/message").MessageDetail | null>(null);

  const messageDetail = useMessage(pendingDraft?.folder ?? "", pendingDraft?.uid ?? 0);
  const draftAttachments = useGetDraftAttachments(pendingDraftUuid);
  // Fetch the original message being replied to so we can reconstruct the quote on reopen.
  const originalMessage = useMessageByMessageId(pendingInReplyToId);

  // Step 1: message detail arrives - save to ref, extract UUID + reply context.
  // The eslint-disable-line comments below are NOT stale - the lint step's
  // "unused eslint-disable directive" report for react-hooks/set-state-in-effect
  // on this block is a false positive. Removing them makes the linter fail
  // for real. Do not delete them based on that report.
  useEffect(() => {
    if (!pendingDraft || !messageDetail.data) return;
    const detail = messageDetail.data;
    pendingDetailRef.current = detail;
    setPendingDraft(null); // eslint-disable-line react-hooks/set-state-in-effect
    const uuid = parseDraftUuid(detail.raw_headers);
    if (uuid) {
      const inReplyTo = extractHeader(detail.raw_headers, "In-Reply-To");
      setPendingInReplyToId(inReplyTo || null); // eslint-disable-line react-hooks/set-state-in-effect
      setPendingDraftUuid(uuid); // eslint-disable-line react-hooks/set-state-in-effect -- triggers step 2
    } else {
      // No UUID (not saved via our API) - open with what we have, no quote.
      pendingDetailRef.current = null;
      openDraft({
        id: detail.uid.toString(),
        to: detail.to_addresses.map((a) => a.address).join(", "),
        cc: detail.cc_addresses.map((a) => a.address).join(", "),
        bcc: extractHeader(detail.raw_headers, "Bcc") ?? "",
        subject: detail.subject,
        body: detail.html ?? detail.text ?? "",
        inReplyTo: null,
        references: null,
        attachments: [],
        isHtml: !!detail.html,
      });
    }
  }, [pendingDraft, messageDetail.data, openDraft]);

  // Step 2: wait for attachments + original message (if reply), then open compose.
  // Same false-positive "unused eslint-disable directive" note as step 1 above
  // applies to the eslint-disable-line comments in this block.
  useEffect(() => {
    if (!pendingDraftUuid || draftAttachments.isPending) return;
    // If waiting on the original message for quote reconstruction, hold off.
    if (pendingInReplyToId && originalMessage.isPending) return;

    const uuid = pendingDraftUuid;
    const detail = pendingDetailRef.current;
    if (!detail) return;
    pendingDetailRef.current = null;
    setPendingDraftUuid(null); // eslint-disable-line react-hooks/set-state-in-effect
    setPendingInReplyToId(null); // eslint-disable-line react-hooks/set-state-in-effect

    const orig = originalMessage.data ?? null;
    const hasOrigHtml = !!(orig?.html && orig.html.trim());
    // Saved in this tab moments ago: newer than what the server returned.
    const local = recallDraft(uuid);

    openDraft({
      id: uuid,
      to: local?.to ?? detail.to_addresses.map((a) => a.address).join(", "),
      cc: local?.cc ?? detail.cc_addresses.map((a) => a.address).join(", "),
      bcc: local?.bcc ?? extractHeader(detail.raw_headers, "Bcc") ?? "",
      subject: local?.subject ?? detail.subject,
      body: local?.body ?? detail.html ?? detail.text ?? "",
      inReplyTo: extractHeader(detail.raw_headers, "In-Reply-To") || null,
      references: extractHeader(detail.raw_headers, "References") || null,
      attachments: (draftAttachments.data?.attachments ?? []).map((a) => ({
        id: a.id,
        filename: a.filename,
        contentType: a.content_type,
        size: a.size,
        // Shown in the draft's text: an inline image, not a listed attachment.
        inline: (local?.body ?? detail.html ?? "").includes(`/attachments/${a.id}/content`),
      })),
      isHtml: local?.isHtml ?? !!detail.html,
      source: { folder: detail.folder_name, uid: detail.uid },
      fromAddress: detail.from_address,
      quotedHtml: orig && hasOrigHtml
        ? buildReplyQuoteHtml(orig.html!, orig.from_address, orig.date)
        : null,
      quotedText: orig ? buildReplyQuoteText(orig.text, orig.from_address, orig.date) : null,
    });
  }, [
    pendingDraftUuid,
    draftAttachments.isPending,
    draftAttachments.data,
    pendingInReplyToId,
    originalMessage.isPending,
    originalMessage.data,
    openDraft,
  ]);

  const parentRef = useRef<HTMLDivElement>(null);
  const refreshFolder = useRefreshFolder();
  const { pull, refreshing, ready } = usePullToRefresh(
    parentRef,
    () => (isTagView ? refetch() : refreshFolder(activeFolder)),
    isMobile && !isLoading && !isError && messages.length > 0,
  );
  const rowHeight = messageRowHeight(density, isMobile);
  // An expanded conversation's messages are one line each.
  const subRowHeight = density === "compact" ? 28 : isMobile ? 52 : 36;
  // The row last scrolled into view, as "open|cursor" (see below).
  const scrolledToRef = useRef<string | null>(null);

  useEffect(() => () => setSenderImageLookupsPaused(false), []);

  // Another folder or tag starts at its newest message: the list element stays
  // mounted (the previous list is shown until the new one arrives), so it kept
  // the scroll position of the folder before.
  const listLocation = activeTagId ?? activeFolder;
  useLayoutEffect(() => {
    if (parentRef.current) parentRef.current.scrollTop = 0;
    // Back at the top, a message scrolled to before (opened again from the
    // thread view after a visit to another folder) is scrolled to again.
    scrolledToRef.current = null;
    // Conversations expanded by hand belong to the list they were expanded in.
    useConversationRowsStore.getState().resetExpanded();
  }, [listLocation, activeYear, activeSource, listFilters]);

  // Scroll the virtualizer to keep the open message (or the cursor's row once
  // it is closed) visible with a 3-row buffer so the user can preview upcoming
  // messages. Runs when either changes (keyboard nav, Escape), and when the list
  // mounts again after a search was cleared, not on every render. A row not
  // loaded yet (a search result further down the folder, a reply in Sent opened
  // from the thread view) is scrolled to when its page arrives; the pages up to
  // it are loaded below.
  const scrollTargetUid = selectedMessageUid ?? listCursorUid;
  const scrollKey = `${activeFolder}|${selectedMessageUid ?? ""}|${listCursorUid ?? ""}`;
  // The open message's details (the reading pane's query, so from its cache;
  // after Escape the message under the list's cursor, opened just before):
  // in conversation view the list has a row per conversation, the newest
  // message of it in this folder, so an older message of the conversation
  // (opened from the thread view) is shown by that row, expanded.
  const conversationView = useUiStore((s) => s.conversationView);
  // In conversation view the server counts a folder's conversations, not its
  // messages (a change of the setting resets the lists, so the count is never
  // the other kind). A tag's list has a row per message.
  const countsConversations = conversationView && !isTagView;
  const openDetailQuery = useMessage(isTagView ? "" : activeFolder, scrollTargetUid ?? 0);
  const openDetail =
    openDetailQuery.data && openDetailQuery.data.uid === scrollTargetUid && openDetailQuery.data.folder_name === activeFolder
      ? openDetailQuery.data
      : null;
  const exactIdx = useMemo(
    () => (scrollTargetUid == null ? -1 : messages.findIndex((m) => m.uid === scrollTargetUid && m.folder_name === activeFolder)),
    [messages, scrollTargetUid, activeFolder],
  );
  // The open message's own row can still turn up in a later page: the list is
  // newest first, so not once the loaded rows are older than the message.
  const lastLoadedDate = messages[messages.length - 1]?.date;
  const targetDate = Date.parse(openDetail?.date ?? "");
  const lastDate = Date.parse(lastLoadedDate ?? "");
  const pastTarget = !Number.isNaN(targetDate) && !Number.isNaN(lastDate) && lastDate < targetDate;
  const ownRowMayFollow = showingPrevious || (hasNextPage && !pastTarget);
  const targetIdx = useMemo(() => {
    // The conversation's row stands for the message only when it has no row
    // of its own: one further down (a separate conversation in the list) is
    // looked for first, else the row already open would keep the highlight.
    if (exactIdx >= 0 || !conversationView || !openDetail) return exactIdx;
    const inThread = new Set(
      (openDetail.thread ?? []).filter((m) => m.folder_name === activeFolder).map((m) => m.uid),
    );
    const idx = messages.findIndex((m) => m.folder_name === activeFolder && inThread.has(m.uid));
    if (idx < 0) return -1;
    // A row that holds all of the conversation's messages here holds this one;
    // otherwise only once its own row can no longer follow.
    return messages[idx].thread_count >= inThread.size || !ownRowMayFollow ? idx : -1;
  }, [exactIdx, messages, activeFolder, conversationView, openDetail, ownRowMayFollow]);

  // ----- Expanded conversations (conversation view, not in a tag's list) -----
  // The rules are in useConversationRowsStore: expanded by hand with a row's
  // count badge, or by itself for the open message's conversation when its
  // row stands for it (no row of its own: an older message opened from the
  // thread view). That one collapses again when another conversation is
  // opened, as it follows the open message.
  const canExpand = conversationView && !isTagView;
  const expandedByHand = useConversationRowsStore((s) => s.expanded);
  const folded = useConversationRowsStore((s) => s.folded);
  const openKey = scrollTargetUid == null ? null : conversationRowKey(activeFolder, scrollTargetUid);
  const standingRow = canExpand && exactIdx < 0 && targetIdx >= 0 ? messages[targetIdx] : null;
  const standingKey = standingRow ? conversationRowKey(standingRow.folder_name, standingRow.uid) : null;
  const autoExpandedKey =
    standingKey && !(folded && folded.row === standingKey && folded.open === openKey) ? standingKey : null;
  const expandedRows = useMemo(() => {
    if (!canExpand) return [];
    const keys = new Set(expandedByHand);
    if (autoExpandedKey) keys.add(autoExpandedKey);
    return messages.filter((m) => keys.has(conversationRowKey(m.folder_name, m.uid)));
  }, [canExpand, expandedByHand, autoExpandedKey, messages]);
  const threads = useConversationThreads(expandedRows);

  // The list's lines: the rows, each expanded conversation's messages under it.
  const rows = useMemo<DisplayRow[]>(() => {
    const expandedKeys = new Set(expandedRows.map((m) => conversationRowKey(m.folder_name, m.uid)));
    const out: DisplayRow[] = [];
    for (const message of messages) {
      const key = messageSelectionKey(message, isTagView);
      const rowKey = conversationRowKey(message.folder_name, message.uid);
      const expanded = expandedKeys.has(rowKey);
      out.push({ kind: "message", key, message, expanded });
      if (!expanded) continue;
      // The open message's thread is there at once (the reading pane's);
      // another conversation's is loaded.
      const ownsOpen =
        openDetail?.thread?.some((m) => m.folder_name === message.folder_name && m.uid === message.uid) ?? false;
      const thread = threads.get(rowKey) ?? (ownsOpen ? openDetail?.thread : undefined);
      if (!thread) {
        out.push({ kind: "loading", key: `loading:${key}`, parent: message });
        continue;
      }
      for (const m of newestFirst(thread)) {
        out.push({ kind: "sub", key: `sub:${key}:${m.folder_name}:${m.uid}`, parent: message, message: m });
      }
    }
    return out;
  }, [messages, expandedRows, threads, openDetail, isTagView]);

  const sizeOf = useCallback(
    (row: DisplayRow | undefined) => row && row.kind !== "message"
      ? subRowHeight
      : messageRowHeight(density, isMobile),
    [density, isMobile, subRowHeight],
  );
  // Where each line starts (conversation sub-rows are shorter than message rows).
  const rowStarts = useMemo(() => {
    const starts: number[] = [];
    let top = 0;
    for (const row of rows) {
      starts.push(top);
      top += sizeOf(row);
    }
    return starts;
  }, [rows, sizeOf]);

  // The line shown as open (or under the cursor): the message's sub-row in
  // its expanded conversation, else its own row, else its conversation's.
  const highlightIdx = useMemo(() => {
    if (scrollTargetUid == null) return -1;
    const sub = rows.findIndex(
      (r) => r.kind === "sub" && r.message.folder_name === activeFolder && r.message.uid === scrollTargetUid,
    );
    if (sub >= 0) return sub;
    if (targetIdx < 0) return -1;
    const target = messages[targetIdx];
    return rows.findIndex((r) => r.kind === "message" && r.message === target);
  }, [rows, scrollTargetUid, activeFolder, targetIdx, messages]);
  const highlightIsSub = rows[highlightIdx]?.kind === "sub";

  // What j / k step through (useKeyboardShortcuts): the rows, an expanded
  // conversation's messages in this folder instead of its row (those in other
  // folders are a click away; stepping onto them would leave the folder).
  const setOrder = useConversationRowsStore((s) => s.setOrder);
  useEffect(() => {
    if (!canExpand || showingPrevious) {
      setOrder(null);
      return;
    }
    const order: ListRowRef[] = [];
    let at = -1;
    rows.forEach((row, i) => {
      if (row.kind === "loading") return;
      if (row.kind === "message") {
        const subs = row.expanded
          ? rows.filter(
              (r): r is Extract<DisplayRow, { kind: "sub" }> =>
                r.kind === "sub" && r.parent === row.message && r.message.folder_name === activeFolder,
            )
          : [];
        const ownSub = subs.some((r) => r.message.uid === row.message.uid);
        if (subs.length > 0 && ownSub) return;
      } else if (row.message.folder_name !== activeFolder) {
        return;
      }
      if (i === highlightIdx) at = order.length;
      order.push({ folder: row.message.folder_name, uid: row.message.uid });
    });
    // The line standing for the open message, when it is not in the order itself.
    if (at < 0 && highlightIdx >= 0) {
      const row = rows[highlightIdx];
      if (row.kind === "message") at = order.findIndex((r) => r.folder === row.message.folder_name && r.uid === row.message.uid);
    }
    setOrder(order, at);
  }, [rows, canExpand, showingPrevious, activeFolder, highlightIdx, setOrder]);
  useEffect(() => () => setOrder(null), [setOrder]);

  // Expand or collapse a conversation with its row's count badge. Reads the
  // state when called, so the memoized rows keep the same callback.
  const expansionRef = useRef({ autoExpandedKey, standingKey, openKey });
  useEffect(() => {
    expansionRef.current = { autoExpandedKey, standingKey, openKey };
  });
  const toggleConversation = useCallback((message: MessageHeader) => {
    const key = conversationRowKey(message.folder_name, message.uid);
    const { autoExpandedKey, standingKey, openKey } = expansionRef.current;
    const store = useConversationRowsStore.getState();
    const byHand = store.expanded.includes(key);
    if (byHand || key === autoExpandedKey) {
      if (byHand) store.toggleExpanded(key);
      // The open message's conversation stays collapsed while it is open.
      if (key === standingKey && openKey) store.setFolded({ row: key, open: openKey });
      return;
    }
    if (store.folded?.row === key) store.setFolded(null);
    store.toggleExpanded(key);
  }, []);

  // A message of an expanded conversation: opened in its own folder (a reply
  // in Sent switches the list to Sent), as the thread view does.
  const showingPreviousRef = useRef(showingPrevious);
  useEffect(() => {
    showingPreviousRef.current = showingPrevious;
  });
  const openSubRow = useCallback((m: ThreadMessage) => {
    if (showingPreviousRef.current) return;
    const ui = useUiStore.getState();
    if (m.folder_name !== ui.activeFolder) ui.setActiveFolder(m.folder_name);
    ui.selectMessage(m.uid);
  }, []);

  // Refresh the virtualizer's estimates when the rows or their layout change.
  // eslint-disable-next-line react-hooks/exhaustive-deps -- Changing sizeOf invalidates the virtualizer's size estimates.
  const rowKeyAt = useCallback((i: number) => String(rows[i]?.key ?? i), [rows, sizeOf]);
  const lastScrollRef = useRef<{ offset: number; at: number } | null>(null);
  // eslint-disable-next-line react-hooks/incompatible-library -- useVirtualizer is designed for this usage
  const virtualizer = useVirtualizer({
    count: rows.length,
    getScrollElement: () => parentRef.current,
    estimateSize: (i) => sizeOf(rows[i]),
    getItemKey: rowKeyAt,
    overscan: 10,
    // A fast scroll (wheel flicks, the scrollbar dragged) looks up no sender
    // images for the rows flying past; the rows shown when it settles are.
    onChange: (instance) => {
      const offset = instance.scrollOffset ?? 0;
      const at = performance.now();
      const last = lastScrollRef.current;
      if (!instance.isScrolling) {
        lastScrollRef.current = null;
        setSenderImageLookupsPaused(false);
        return;
      }
      lastScrollRef.current = { offset, at };
      if (last && at > last.at && Math.abs(offset - last.offset) / (at - last.at) > FAST_SCROLL_PX_PER_MS) {
        setSenderImageLookupsPaused(true);
      }
    },
  });

  // Scroll the open line into view (see above). Once more when it turns into
  // a sub-row (the conversation's messages arrived after its row was shown).
  useEffect(() => {
    const key = `${scrollKey}|${highlightIsSub ? "sub" : "row"}`;
    if (scrollTargetUid == null || key === scrolledToRef.current) return;

    const idx = highlightIdx;
    if (idx < 0) return;

    const scrollEl = parentRef.current;
    if (!scrollEl) return;
    scrolledToRef.current = key;

    const itemTop = rowStarts[idx];
    const itemBottom = itemTop + sizeOf(rows[idx]);
    const viewTop = scrollEl.scrollTop;
    const viewBottom = viewTop + scrollEl.clientHeight;
    const buffer = rowHeight * 3;

    if (itemTop < viewTop + buffer) {
      scrollEl.scrollTop = Math.max(0, itemTop - buffer);
    } else if (itemBottom > viewBottom - buffer) {
      scrollEl.scrollTop = itemBottom - scrollEl.clientHeight + buffer;
    }
  }, [scrollTargetUid, scrollKey, highlightIdx, highlightIsSub, rowStarts, rows, sizeOf, rowHeight]);

  // The open message is not among the loaded rows (it is older than the first
  // page: a reply in Sent opened from the thread view, a search result): load
  // the next pages until its row is there. Not past the message's date (the
  // list is newest first, so it is not in this list), and not more than
  // SEEK_PAGES pages for one message.
  const seekRef = useRef<{ key: string; pages: number } | null>(null);
  useEffect(() => {
    if (scrollTargetUid == null || isTagView || showingPrevious || targetIdx >= 0 || pastTarget) return;
    if (!hasNextPage || isFetchingNextPage || scrolledToRef.current?.startsWith(`${scrollKey}|`)) return;
    // Its date tells where to stop.
    if (openDetailQuery.isLoading) return;
    if (seekRef.current?.key !== scrollKey) seekRef.current = { key: scrollKey, pages: 0 };
    if (seekRef.current.pages >= SEEK_PAGES) return;
    seekRef.current.pages += 1;
    void fetchNextPage();
  }, [
    scrollTargetUid,
    scrollKey,
    targetIdx,
    pastTarget,
    lastLoadedDate, // a page arrived: look on
    isTagView,
    showingPrevious,
    hasNextPage,
    isFetchingNextPage,
    openDetailQuery.isLoading,
    fetchNextPage,
  ]);

  // Fetch next page when scrolling near the bottom.
  const virtualItems = virtualizer.getVirtualItems();
  const rowMotionVariants = ROW_MOTION_VARIANTS_BY_MODE[effectiveAnimationMode];
  const prevVisibleUidsRef = useRef<Set<DisplayRow["key"]>>(new Set());

  const changedVisibleDelays = new Map<DisplayRow["key"], number>();
  if (shouldAnimateRows) {
    const previous = prevVisibleUidsRef.current;
    let changedVisibleIndex = 0;
    for (const item of virtualItems) {
      const row = rows[item.index];
      if (!row) continue;
      const key = row.key;
      if (!previous.has(key)) {
        const boundedIndex = Math.min(changedVisibleIndex, 6);
        changedVisibleDelays.set(key, boundedIndex * 0.03);
        changedVisibleIndex += 1;
      }
    }
  }

  useEffect(() => {
    const nextVisible = new Set<DisplayRow["key"]>();
    for (const item of virtualItems) {
      const row = rows[item.index];
      if (row) nextVisible.add(row.key);
    }
    prevVisibleUidsRef.current = nextVisible;
  }, [rows, virtualItems]);

  const lastItem = virtualItems[virtualItems.length - 1];
  const lastItemIndex = lastItem?.index;

  useEffect(() => {
    if (lastItemIndex == null) return;
    if (lastItemIndex >= rows.length - 10 && hasNextPage && !isFetchingNextPage) {
      fetchNextPage();
    }
  }, [lastItemIndex, rows.length, hasNextPage, isFetchingNextPage, fetchNextPage]);

  // Anchor UID for shift-click range selection.
  const anchorUidRef = useRef<MessageSelectionKey | null>(null);

  const handleClick = useCallback(
    (message: MessageHeader, e: React.MouseEvent) => {
      if (showingPrevious) return;
      const key = messageSelectionKey(message, isTagView);
      const openKey = selectedMessageUid === null ? null : messageSelectionKey({ uid: selectedMessageUid, folder_name: activeFolder }, isTagView);
      const isMod = e.metaKey || e.ctrlKey;
      const isShift = e.shiftKey;

      if (isMod) {
        // Cmd/Ctrl+click: toggle this message in bulk selection.
        // If entering bulk mode while reading a message, include the read message too.
        if (selectedMessageUids.length === 0 && openKey != null && openKey !== key) {
          selectAllMessages([openKey, key]);
        } else {
          toggleBulkSelect(key);
        }
        anchorUidRef.current = key;
        return;
      }

      if (isShift && anchorUidRef.current != null) {
        // Shift+click: select range from anchor to clicked message.
        const uids = messages.map((m) => messageSelectionKey(m, isTagView));
        const anchorIdx = uids.indexOf(anchorUidRef.current);
        const clickedIdx = uids.indexOf(key);
        if (anchorIdx !== -1 && clickedIdx !== -1) {
          const start = Math.min(anchorIdx, clickedIdx);
          const end = Math.max(anchorIdx, clickedIdx);
          selectAllMessages(uids.slice(start, end + 1));
        }
        return;
      }

      // Plain click: open the message. A selection stays (and selection mode with it),
      // so one can read a selected message to check it and go back to the list.
      if (isTagView) selectMessage(message.uid, message.folder_name);
      else selectMessage(message.uid);
      anchorUidRef.current = key;
    },
    [selectMessage, toggleBulkSelect, selectAllMessages, messages, selectedMessageUid, selectedMessageUids, activeFolder, isTagView, showingPrevious],
  );

  // The row's checkbox or circle: toggles it, or with Shift adds the range from
  // the last toggled (or clicked) row. Reads the list and the selection when
  // called, so the memoized rows keep the same callback.
  const messagesRef = useRef(messages);
  useEffect(() => {
    messagesRef.current = messages;
  });
  const handleBulkToggle = useCallback(
    (message: MessageHeader, shift: boolean) => {
      if (showingPrevious) return;
      const key = messageSelectionKey(message, isTagView);
      const anchor = anchorUidRef.current;
      anchorUidRef.current = key;
      if (shift && anchor != null && anchor !== key) {
        const uids = messagesRef.current.map((m) => messageSelectionKey(m, isTagView));
        const a = uids.indexOf(anchor);
        const b = uids.indexOf(key);
        if (a !== -1 && b !== -1) {
          const range = uids.slice(Math.min(a, b), Math.max(a, b) + 1);
          const current = useUiStore.getState().selectedMessageUids;
          selectAllMessages([...current, ...range.filter((u) => !current.includes(u))]);
          return;
        }
      }
      toggleBulkSelect(key);
    },
    [selectAllMessages, toggleBulkSelect, showingPrevious, isTagView],
  );

  // A row's click: one function per message for as long as the list is shown,
  // so the memoized rows are not all drawn again on every scroll step.
  const openRow = (message: MessageHeader, e: React.MouseEvent) => {
    if (showingPrevious) return;
    const isDraftMessage = message.flags.includes("\\Draft");
    const scheduledFor = message.folder_name === activeFolder ? scheduledDrafts.get(message.uid) : undefined;
    if (isDraftMessage && scheduledFor) {
      toast.info(t("scheduledInOutbox"));
      if (isMobile) useUiStore.getState().setMobilePanelView("sidebar");
      useUiStore.getState().setOutboxOpen(true);
    } else if (isDraftMessage) {
      setPendingDraft({ folder: message.folder_name, uid: message.uid });
    } else {
      handleClick(message, e);
    }
  };
  const openRowRef = useRef(openRow);
  useEffect(() => {
    openRowRef.current = openRow;
  });
  const rowClicks = useMemo(() => new WeakMap<MessageHeader, (e: React.MouseEvent) => void>(), []);
  const rowClick = (message: MessageHeader) => {
    let click = rowClicks.get(message);
    if (!click) {
      click = (e: React.MouseEvent) => openRowRef.current(message, e);
      rowClicks.set(message, click);
    }
    return click;
  };

  const allUids = messages.map((m) => messageSelectionKey(m, isTagView));
  const allSelected =
    allUids.length > 0 && allUids.every((key) => selectedMessageUids.includes(key));
  const someSelected = selectedMessageUids.length > 0 && !allSelected;
  // Wider layouts: the header row turns into the selection bar in place (phones
  // use the top app bar), so nothing below it moves.
  const desktopSelecting = !isMobile && selectedMessageUids.length > 0;

  const handleSelectAllToggle = useCallback(() => {
    if (allSelected) {
      clearBulkSelection();
    } else {
      selectAllMessages(allUids);
    }
  }, [allSelected, allUids, clearBulkSelection, selectAllMessages]);

  return (
    <div className="flex h-full flex-col">
      {/* Header bar (phones show the folder name and count in the top bar instead).
          While messages are selected it is the selection bar, at the same height. */}
      <div
        data-testid="list-header"
        data-selecting={desktopSelecting ? "true" : undefined}
        className={cn(
          "hidden h-10 shrink-0 items-center justify-between gap-2 border-b border-border px-4 md:flex",
          desktopSelecting && "bg-muted/50",
        )}
      >
        <div className={cn("flex items-center gap-2", desktopSelecting && "min-w-0 flex-1")}>
          {/* Select all checkbox */}
          {!isLoading && !isError && (
            <SelectAllCheckbox
              allSelected={allSelected}
              someSelected={someSelected}
              empty={messages.length === 0}
              disabled={showingPrevious}
              onToggle={handleSelectAllToggle}
            />
          )}
          {desktopSelecting ? (
            <BulkActionBar />
          ) : (
            <h2 className="truncate text-sm font-semibold">
              {isTagView ? t("tagTitle", { name: activeTagName ?? "…" }) : listTitle}
            </h2>
          )}
        </div>
        {!desktopSelecting && (
        <div className="flex shrink-0 items-center gap-1.5">
          <span className="text-xs text-muted-foreground">
            {isLoading && !data
              ? "\u2026"
              : t(countsConversations ? "conversationCount" : "messageCount", { count: totalCount })}
          </span>
          <button
            type="button"
            aria-label={tc("refresh")}
            onClick={() => (isTagView ? refetch() : refreshFolder(activeFolder))}
            disabled={isFetching}
            className="hidden md:flex size-6 items-center justify-center rounded transition-colors hover:bg-accent disabled:opacity-50"
          >
            <RefreshCw className={cn("size-3.5", (isFetching || isSyncing) && "animate-spin", isSyncing && "text-primary")} />
          </button>
          <ToggleReadingPaneButton />
        </div>
        )}
      </div>

      {/* "Select all N matching" once the loaded rows are all selected (not on a tag's list) */}
      {!isTagView && !showingPrevious && (
        <SelectAllMatchingBanner
          loaded={messages.length}
          allLoadedSelected={allSelected}
          more={!!hasNextPage || totalCount > messages.length}
        />
      )}

      {/* Quick filters (not on a tag's list) */}
      {!isTagView && (
        <QuickFilterChips
          trailing={
            // Not while a year, an account or a quick filter narrows the list:
            // the button would empty more than is shown (the folder's menu still can).
            emptyKind && folderTotal > 0 && activeYear === null && activeSource === null && listFilters.length === 0 ? (
              <EmptyFolderButton folder={activeFolder} kind={emptyKind} onOpen={() => setEmptyOpen(true)} />
            ) : undefined
          }
        />
      )}

      {/* Empty trash / spam: its button is at the end of the quick filter row */}
      {!isTagView && emptyKind && (
        <EmptyFolderDialog
          folder={activeFolder}
          label={formatFolderName(activeFolder)}
          total={folderTotal}
          open={emptyOpen}
          onOpenChange={setEmptyOpen}
        />
      )}

      {/* Non-blocking refetch indicator */}
      <div className="relative h-0">
        {isFetching && !isLoading && messages.length > 0 && (
          <div className="absolute inset-x-0 top-0 h-0.5 animate-pulse bg-primary/30" />
        )}
      </div>

      {/* Loading state (true initial load only) */}
      {isLoading && !data && (
        <SkeletonRows count={8} height={rowHeight} compact={density === "compact"} />
      )}

      {/* Error state */}
      {isError && (
        <div className="flex flex-1 flex-col items-center justify-center gap-3 px-4 py-8 text-center">
          <p className="text-sm text-muted-foreground">
            {t("loadFailed")}
          </p>
          <Button variant="outline" size="sm" onClick={() => refetch()}>
            {tc("retry")}
          </Button>
        </div>
      )}

      {/* Empty state */}
      {!isLoading && !isError && messages.length === 0 && (
        <div className="flex flex-1 flex-col items-center justify-center gap-3 text-center">
          {isTagView ? (
            <Tag className="size-10 text-muted-foreground/40" strokeWidth={1.25} />
          ) : (
            <Inbox className="size-10 text-muted-foreground/40" strokeWidth={1.25} />
          )}
          <p className="text-sm font-medium text-muted-foreground">
            {isTagView ? t("emptyTag") : listFilters.length > 0 ? t("emptyFiltered") : t("emptyFolder")}
          </p>
          {!isTagView && listFilters.length > 0 ? (
            <Button variant="outline" size="sm" onClick={() => useUiStore.getState().setListFilters([])}>
              {t("clearFilters")}
            </Button>
          ) : (isTagView || activeFolder === "INBOX") && (
            <button
              type="button"
              onClick={() => useComposeStore.getState().openCompose()}
              className="inline-flex items-center gap-2 rounded-lg bg-primary px-4 py-2 text-sm font-medium text-primary-foreground hover:bg-primary/90"
            >
              <PenLine className="size-4" />
              {t("compose")}
            </button>
          )}
        </div>
      )}

      {/* Pull-to-refresh indicator (phones) */}
      {(pull > 0 || refreshing) && (
        <div className="flex shrink-0 items-end justify-center overflow-hidden" style={{ height: pull }}>
          <RefreshCw
            className={cn("mb-2 size-5 text-muted-foreground", (ready || refreshing) && "text-primary", refreshing && "animate-spin")}
            style={refreshing ? undefined : { transform: `rotate(${pull * 4}deg)` }}
          />
        </div>
      )}

      {/* Scrollable virtualized message list */}
      {!isLoading && !isError && messages.length > 0 && (
        <div
          ref={parentRef}
          className="flex-1 overflow-y-auto overscroll-y-contain"
          onMouseMove={keyboardNav ? () => useUiStore.getState().setKeyboardNav(false) : undefined}
        >
          <div
            style={{
              height: virtualizer.getTotalSize(),
              width: "100%",
              position: "relative",
            }}
          >
            <AnimatePresence initial={false}>
              {virtualItems.map((virtualRow) => {
                const row = rows[virtualRow.index];
                if (!row) return null;
                const key = row.key;
                const highlighted = virtualRow.index === highlightIdx;
                const isOpen = highlighted && selectedMessageUid !== null;
                const isCursor = highlighted && selectedMessageUid === null && listCursorUid !== null;
                const staggerDelay = changedVisibleDelays.get(key) ?? 0;
                const animateValue = {
                  ...rowMotionVariants.animate,
                  transition: {
                    ...(rowMotionVariants.animate as { transition?: object }).transition,
                    delay: staggerDelay,
                  },
                };
                const position = {
                  position: "absolute",
                  top: virtualRow.start,
                  left: 0,
                  width: "100%",
                  height: virtualRow.size,
                } as const;

                if (row.kind !== "message") {
                  return (
                    <AnimatedDiv
                      key={key}
                      data-testid="message-list-row-transition"
                      data-sub-row={row.kind === "sub" ? `${row.message.folder_name}:${row.message.uid}` : "loading"}
                      data-row-cursor={isCursor ? "true" : undefined}
                      variants={rowMotionVariants}
                      initial={rowMotionVariants.initial}
                      animate={animateValue}
                      exit={rowMotionVariants.exit}
                      exposeMotionProps={false}
                      style={position}
                    >
                      {row.kind === "sub" ? (
                        <ConversationSubRow
                          message={row.message}
                          activeFolder={activeFolder}
                          isSelected={isOpen}
                          isCursor={isCursor}
                          density={density}
                          mobile={isMobile}
                          suppressHover={keyboardNav}
                          onOpen={openSubRow}
                        />
                      ) : (
                        <div className="flex h-full items-center border-b border-border/60 bg-muted/30 pl-12 text-xs text-muted-foreground">
                          {t("conversationLoading")}
                        </div>
                      )}
                    </AnimatedDiv>
                  );
                }

                const message = row.message;
                const isDraftMessage = message.flags.includes("\\Draft");
                const isActiveFolder = message.folder_name === activeFolder;

                return (
                  <AnimatedDiv
                    key={key}
                    data-testid="message-list-row-transition"
                    data-row-uid={String(message.uid)}
                    data-row-cursor={isCursor ? "true" : undefined}
                    className={isCursor ? "ring-2 ring-inset ring-primary/50" : undefined}
                    data-row-changed={changedVisibleDelays.has(key) ? "true" : "false"}
                    data-row-stagger-delay={String(staggerDelay)}
                    variants={rowMotionVariants}
                    initial={rowMotionVariants.initial}
                    animate={animateValue}
                    exit={rowMotionVariants.exit}
                    exposeMotionProps={false}
                    data-motion-props={JSON.stringify({
                      initial: rowMotionVariants.initial,
                      animate: animateValue,
                      exit: rowMotionVariants.exit,
                    })}
                    style={position}
                  >
                    <MessageListItem
                      message={message}
                      isSelected={isOpen}
                      density={density}
                      onClick={rowClick(message)}
                      mobile={isMobile}
                      snoozedUntil={message.folder_name === snoozedFolder ? snoozeTimes.get(message.uid) : undefined}
                      muted={mutedMessages.has(mutedKey(message.folder_name, message.uid))}
                      followUp={followUps.get(mutedKey(message.folder_name, message.uid))}
                      scheduledFor={isDraftMessage && isActiveFolder ? scheduledDrafts.get(message.uid) : undefined}
                      bulkSelectMode={isMobile ? phoneSelecting : bulkSelectMode}
                      isBulkSelected={selectedMessageUids.includes(row.key)}
                      onBulkToggle={handleBulkToggle}
                      suppressHover={keyboardNav}
                      effectiveAnimationMode={effectiveAnimationMode}
                      swipe={swipe}
                      showAvatar={showAvatars}
                      expanded={row.expanded}
                      onToggleExpand={canExpand ? toggleConversation : undefined}
                      accountDots={accountDots}
                    />
                  </AnimatedDiv>
                );
              })}
            </AnimatePresence>
          </div>
          {snoozeTarget && (
            <SnoozeSheet subject={snoozeTarget.subject} onClose={closeSnooze} onPick={pickSnooze} />
          )}
          {isFetchingNextPage && (
            <div className="flex items-center justify-center py-2">
              <span className="text-xs text-muted-foreground">{t("loadingMore")}</span>
            </div>
          )}
        </div>
      )}
    </div>
  );
}

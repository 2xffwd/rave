"use client";

import { formatListDate, formatCompactListDate, formatDateTime } from "@/lib/i18n/format";
import { SELECTED_BG, SELECTED_BG_INTERACTIVE } from "@/lib/selectionTint";
import { memo, useState, useCallback, useMemo, useRef } from "react";
import { motion } from "framer-motion";
import { Star, Paperclip, ChevronDown, ChevronRight, BellOff, BellRing } from "lucide-react";
import type { FollowUp } from "@/hooks/useFollowUps";
import { cn } from "@/lib/utils";
import { usePrefetchMessage, useUpdateFlags } from "@/hooks/useMessages";
import { createScaleFadeVariants } from "@/lib/motion/variants";
import type { AnimationMode } from "@/lib/motion/config";
import { TagChips } from "./TagChips";
import { AccountDot, MailSourceIcon } from "./MailSource";
import type { MessageHeader } from "@/types/message";
import { AvatarSelectToggle } from "./SenderAvatar";
import { formatSnoozeTime } from "@/lib/snooze";
import { formatSendTime } from "@/lib/sendLater";
import { effectiveSwipeAction, type RowSwipe, type SwipeAction } from "@/lib/swipe";
import { SwipeableRow } from "./SwipeableRow";
import { useTranslations } from "@/lib/i18n";


interface MessageListItemProps {
  message: MessageHeader;
  isSelected: boolean;
  density: "compact" | "comfortable";
  onClick: (e: React.MouseEvent) => void;
  bulkSelectMode: boolean;
  isBulkSelected: boolean;
  /** Select or deselect this row; `shift` asks for the range from the last one. */
  onBulkToggle: (message: MessageHeader, shift: boolean) => void;
  suppressHover?: boolean;
  effectiveAnimationMode: AnimationMode;
  /** Phone layout: letter avatar and three lines (sender, subject, preview). */
  mobile?: boolean;
  /** In the Snoozed folder: when the conversation comes back (shown instead of the date). */
  snoozedUntil?: Date;
  /** The conversation is muted (new replies skip the inbox). */
  muted?: boolean;
  /** The message's follow-up reminder: a note once it is back without a reply
   *  (shown instead of the date), a bell while it waits. */
  followUp?: FollowUp;
  /** A draft scheduled with "Send later": when it goes (shown instead of the date). */
  scheduledFor?: Date;
  /** Phone layout: swiping the row right or left (off in bulk selection). */
  swipe?: RowSwipe;
  /** The sender's image or letter circle at the start of the row
   *  (Settings → Reading: on phones by default, off in wider layouts). */
  showAvatar?: boolean;
  /** Conversation view: the conversation's messages are listed under the row. */
  expanded?: boolean;
  /** Conversation view: the count badge expands or collapses the conversation. */
  onToggleExpand?: (message: MessageHeader) => void;
  /** The list mixes accounts: the row's account colour dot, in its left padding. */
  accountDots?: boolean;
}

export function messageRowHeight(density: MessageListItemProps["density"], mobile = false) {
  // Compact is a desktop list; phones keep their three-line layout.
  if (density === "compact" && !mobile) return 36;
  return mobile ? 84 : 64;
}

const formatDate = (dateStr: string) => formatListDate(dateStr);

/** Small marks beside the attachment clip: muted, and a follow-up reminder waiting. */
function RowMarks({ muted, followUp }: { muted: boolean; followUp?: FollowUp }) {
  const t = useTranslations("mailList");
  const waiting = followUp && !followUp.returned_at && followUp.remind_at ? new Date(followUp.remind_at) : null;
  return (
    <>
      {muted && (
        <span title={t("mutedHint")} className="shrink-0">
          <BellOff aria-label={t("muted")} className="size-3.5 text-muted-foreground" />
        </span>
      )}
      {waiting && (
        <span title={t("followUpWaiting", { time: formatSnoozeTime(waiting) })} className="shrink-0">
          <BellRing aria-label={t("followUpWaiting", { time: formatSnoozeTime(waiting) })} className="size-3.5 text-muted-foreground" />
        </span>
      )}
    </>
  );
}

const CHECK_PATH = "M2.5 6l2.5 2.5 4.5-5";

/**
 * The row's selection checkbox at its left edge (rows without sender circles),
 * always there as in Gmail: a click toggles the row, Shift-click selects the
 * range from the last toggled row, and neither opens the message.
 */
export function RowCheckbox({
  selected,
  onToggle,
  title,
}: {
  selected: boolean;
  onToggle: (shift: boolean) => void;
  title?: string;
}) {
  const t = useTranslations("mailList");
  return (
    <button
      type="button"
      role="checkbox"
      aria-checked={selected}
      aria-label={selected ? t("deselect") : t("select")}
      title={title}
      data-testid="row-checkbox"
      onClick={(e) => {
        e.stopPropagation();
        onToggle(e.shiftKey);
      }}
      // Shift-click would otherwise select the text between the two rows.
      onMouseDown={(e) => {
        if (e.shiftKey) e.preventDefault();
      }}
      // The row opens the message on Enter/Space; the checkbox's own click toggles.
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") e.stopPropagation();
      }}
      draggable={false}
      className="-m-1 flex size-6 shrink-0 items-center justify-center rounded outline-none focus-visible:ring-2 focus-visible:ring-ring"
    >
      <span
        className={cn(
          "flex size-4 items-center justify-center rounded border transition-colors",
          selected
            ? "border-primary bg-primary text-primary-foreground"
            : "border-muted-foreground/40 bg-transparent group-hover/row:border-muted-foreground/70 hover:border-primary!",
        )}
      >
        {selected && (
          <svg className="size-3" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
            <path d={CHECK_PATH} />
          </svg>
        )}
      </span>
    </button>
  );
}

/**
 * A conversation's message count. With `onToggle` it is the control that
 * lists the conversation's messages under the row (and hides them again).
 */
function ThreadBadge({
  count,
  expanded,
  onToggle,
  className,
}: {
  count: number;
  expanded: boolean;
  onToggle?: () => void;
  className?: string;
}) {
  const t = useTranslations("mailList");
  if (!onToggle) {
    return (
      <span className={cn("shrink-0 rounded-full bg-muted px-1.5 text-[10px] font-medium text-muted-foreground", className)}>
        {count}
      </span>
    );
  }
  const Chevron = expanded ? ChevronDown : ChevronRight;
  return (
    <button
      type="button"
      aria-expanded={expanded}
      aria-label={expanded ? t("collapseConversation") : t("expandConversation", { count })}
      title={expanded ? t("collapseConversation") : t("expandConversation", { count })}
      data-testid="conversation-toggle"
      onClick={(e) => {
        e.stopPropagation();
        onToggle();
      }}
      // The row opens the message on Enter/Space; the badge's own click toggles.
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") e.stopPropagation();
      }}
      draggable={false}
      className={cn(
        "flex shrink-0 items-center gap-0.5 rounded-full px-1 text-[10px] font-medium outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring",
        expanded ? "bg-primary/15 text-primary" : "bg-muted text-muted-foreground hover:bg-muted-foreground/20",
        className,
      )}
    >
      <Chevron className="size-3" />
      {count}
    </button>
  );
}

export const MessageListItem = memo(function MessageListItem({
  message,
  isSelected,
  density,
  onClick,
  bulkSelectMode,
  isBulkSelected,
  onBulkToggle,
  suppressHover,
  effectiveAnimationMode,
  mobile = false,
  snoozedUntil,
  muted = false,
  followUp,
  scheduledFor,
  swipe,
  showAvatar = mobile,
  expanded = false,
  onToggleExpand,
  accountDots = false,
}: MessageListItemProps) {
  // Also re-renders this memoized row when the language changes.
  const t = useTranslations("mailList");
  const isUnread = message.unread_count > 0;
  const isFlagged = message.flags.includes("\\Flagged");
  const isThread = message.thread_count > 1;
  const sender = message.from_name || message.from_address;
  const formattedDate = scheduledFor
    ? t("scheduledFor", { time: formatSendTime(scheduledFor) })
    : snoozedUntil ? t("snoozedUntil", { time: formatSnoozeTime(snoozedUntil) })
    : followUp?.returned_at ? t("noReplyIn", { days: followUp.days }) : formatDate(message.date);
  const subject = message.subject || t("noSubject");
  const updateFlags = useUpdateFlags();
  const prefetch = usePrefetchMessage();
  // Hovering for a moment (or touching the row) loads the message ahead of the click.
  const hoverTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const prefetchHandlers = {
    onMouseEnter: () => {
      hoverTimer.current = setTimeout(() => prefetch(message.folder_name, message.uid), 120);
    },
    onMouseLeave: () => {
      if (hoverTimer.current) clearTimeout(hoverTimer.current);
    },
    onTouchStart: () => prefetch(message.folder_name, message.uid),
  };

  const toggleStar = (e: React.MouseEvent) => {
    e.stopPropagation();
    updateFlags.mutate({
      folder: message.folder_name,
      uid: message.uid,
      flags: ["\\Flagged"],
      add: !isFlagged,
    });
  };

  const toggleExpand = useMemo(
    () => (onToggleExpand && isThread ? () => onToggleExpand(message) : undefined),
    [onToggleExpand, isThread, message],
  );
  const toggleBulk = useCallback((shift: boolean) => onBulkToggle(message, shift), [onBulkToggle, message]);
  // Without circles every row has a checkbox at its left edge; with circles the
  // circle is the selection toggle.
  const showCheckbox = !showAvatar;
  // How to select more than one, on hover (no tooltips on a phone).
  const selectHint = mobile ? undefined : t("selectHint");

  const toggleRead = (e: React.MouseEvent) => {
    e.stopPropagation();
    updateFlags.mutate({
      folder: message.folder_name,
      uid: message.uid,
      flags: ["\\Seen"],
      add: isUnread, // if unread, add \Seen; if read, remove \Seen
    });
  };

  const [isDragging, setIsDragging] = useState(false);
  const selectionVariants = useMemo(() => createScaleFadeVariants(effectiveAnimationMode), [effectiveAnimationMode]);
  const serializedSelectionVariants = useMemo(() => JSON.stringify(selectionVariants), [selectionVariants]);
  const shouldAnimateSelection =
    isSelected &&
    (effectiveAnimationMode === "medium" || effectiveAnimationMode === "rich");

  const handleDragStart = useCallback(
    (e: React.DragEvent) => {
      e.dataTransfer.setData(
        "application/json",
        JSON.stringify({
          uid: message.uid,
          folder: message.folder_name,
          subject: message.subject,
        }),
      );
      e.dataTransfer.effectAllowed = "move";
      setIsDragging(true);
    },
    [message.uid, message.folder_name, message.subject],
  );

  const handleDragEnd = useCallback(() => {
    setIsDragging(false);
  }, []);

  const onSwipeAction = useCallback(
    (action: SwipeAction) => swipe?.onAction(action, message),
    [swipe, message],
  );
  // In selection mode the row does not swipe, but it stays wrapped: dropping the
  // wrapper would remount the row, and the circle would show its check without
  // flipping (the first selection) or its letter without flipping back (the last).
  const withSwipe = (row: React.ReactElement) => {
    if (!mobile || !swipe) return row;
    return (
      <SwipeableRow
        right={bulkSelectMode ? "none" : effectiveSwipeAction(swipe.right, message.folder_name, swipe.folders)}
        left={bulkSelectMode ? "none" : effectiveSwipeAction(swipe.left, message.folder_name, swipe.folders)}
        unread={isUnread}
        flagged={isFlagged}
        reducedMotion={swipe.reducedMotion}
        onAction={onSwipeAction}
      >
        {row}
      </SwipeableRow>
    );
  };

  // Desktop rows: one short date form keeps the date column even (reminder and snooze notes stay as they are).
  const listDate = formattedDate === formatDate(message.date) ? formatCompactListDate(message.date) : formattedDate;

  if (density === "compact" && !mobile) {
    const compactRow = withSwipe(
      <div
        role="row"
        aria-selected={isSelected}
        tabIndex={0}
        onClick={onClick}
      {...prefetchHandlers}
        onKeyDown={(e) => {
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            onClick(e as unknown as React.MouseEvent);
          }
        }}
        draggable
        onDragStart={handleDragStart}
        onDragEnd={handleDragEnd}
        style={{ height: messageRowHeight(density, mobile) }}
        className={cn(
          "group/row relative flex cursor-pointer items-center gap-2 border-b border-border px-3 text-sm outline-none transition-colors",
          !suppressHover && "hover:bg-accent active:bg-accent/70 dark:hover:bg-accent dark:active:bg-accent/70",
          isUnread ? "bg-background font-bold" : "bg-muted font-normal dark:bg-muted/40",
          isSelected && SELECTED_BG_INTERACTIVE,
          isDragging && "opacity-50",
        )}
      >
        {accountDots && <AccountDot message={message} />}
        {/* Selection checkbox (rows without circles) */}
        {showCheckbox && (
          <RowCheckbox selected={isBulkSelected} onToggle={toggleBulk} title={selectHint} />
        )}

        {/* Unread indicator dot */}
        <button
          type="button"
          aria-label={isUnread ? t("markAsRead") : t("markAsUnread")}
          onClick={toggleRead}
          className="flex size-4 shrink-0 items-center justify-center rounded-full hover:bg-muted-foreground/20"
        >
          <span
            className={cn(
              "size-2 rounded-full",
              isUnread ? "bg-primary" : "bg-border",
            )}
          />
        </button>

        {/* Star */}
        <button
          type="button"
          aria-label={isFlagged ? t("unstar") : t("star")}
          onClick={toggleStar}
          className="flex size-4 shrink-0 items-center justify-center rounded-sm hover:bg-muted-foreground/20"
        >
          {isFlagged ? (
            <Star className="size-3.5 fill-amber-400 text-amber-400" />
          ) : (
            <Star className="size-3.5 text-muted-foreground/40" />
          )}
        </button>

        {showAvatar && (
          <AvatarSelectToggle
            name={message.from_name}
            address={message.from_address}
            selected={isBulkSelected}
            onToggle={toggleBulk}
            animationMode={effectiveAnimationMode}
            title={selectHint}
            className="mx-1.5 size-6 text-[11px]"
            checkClassName="size-3.5"
          />
        )}

        {/* Sender */}
        <span
          className={cn(
            "w-[clamp(6rem,22%,12rem)] shrink-0 truncate",
            isUnread ? "font-bold text-foreground" : "font-normal text-muted-foreground",
          )}
        >
          {sender}
        </span>

        {/* Subject */}
        <div className="@container/compact-tags min-w-0 flex-1 pr-[clamp(0.5rem,3%,2.5rem)]">
          <div className="flex items-center gap-1.5">
            <span
              className={cn(
                "min-w-[min(50%,6rem)] truncate",
                // Leave room for the snippet only where it is shown.
                message.snippet && "@min-[24rem]/compact-tags:max-w-[75%]",
                isUnread ? "text-foreground" : "text-foreground/80",
              )}
            >
              {subject}
            </span>
            <TagChips tags={message.tags} compact className="max-w-[40%] shrink-0 @min-[16rem]/compact-tags:max-w-none" />
            {message.snippet && (
              <span className="hidden min-w-0 flex-1 truncate font-normal text-muted-foreground @min-[24rem]/compact-tags:block">
                &mdash; {message.snippet}
              </span>
            )}
          </div>
        </div>

        {/* Thread count badge (expands the conversation) */}
        {isThread && (
          <ThreadBadge count={message.thread_count} expanded={expanded} onToggle={toggleExpand} className="py-0.5" />
        )}

        {/* Reaction emoji */}
        {message.reaction && (
          <span className="shrink-0 text-base leading-none" title={t("reaction")}>
            {message.reaction}
          </span>
        )}

        {/* The account it came through */}
        <RowMarks muted={muted} followUp={followUp} />

        {/* Attachment icon */}
        {message.has_attachments && (
          <Paperclip className="size-3.5 shrink-0 text-muted-foreground" />
        )}
        <MailSourceIcon fetchedFrom={message.fetched_from} />

        {/* Date */}
        <span
          title={formatDateTime(message.date)}
          className={cn(
            "min-w-[3rem] shrink-0 text-right text-xs tabular-nums",
            isUnread ? "font-bold text-foreground" : "font-normal text-muted-foreground",
          )}
        >
          {listDate}
        </span>
      </div>,
    );

    if (!shouldAnimateSelection) {
      return compactRow;
    }

    return (
      <motion.div
        data-testid="message-list-item-selection-transition"
        data-motion-props={serializedSelectionVariants}
        initial={selectionVariants.initial}
        animate={selectionVariants.animate}
        exit={selectionVariants.exit}
      >
        {compactRow}
      </motion.div>
    );
  }

  // Phone layout: avatar, then sender / subject / preview.
  if (mobile) {
    const mobileRow = withSwipe(
      <div
        role="row"
        aria-selected={isSelected}
        tabIndex={0}
        onClick={onClick}
      {...prefetchHandlers}
        style={{ height: messageRowHeight(density, mobile) }}
        className={cn(
          "group/row relative flex cursor-pointer items-start gap-3 border-b border-border px-3 py-2.5 outline-none transition-colors",
          !suppressHover && "active:bg-accent/70",
          isSelected && SELECTED_BG,
        )}
      >
        {accountDots && <AccountDot message={message} />}
        {/* Avatar: tap to select for bulk actions (without circles, a small box does that) */}
        {showAvatar ? (
          <AvatarSelectToggle
            name={message.from_name}
            address={message.from_address}
            selected={isBulkSelected}
            onToggle={toggleBulk}
            animationMode={effectiveAnimationMode}
            className="mt-0.5 size-10 text-base"
          />
        ) : (
          <button
            type="button"
            aria-label={isBulkSelected ? t("deselect") : t("select")}
            onClick={(e) => { e.stopPropagation(); onBulkToggle(message, e.shiftKey); }}
            className="-ml-1 flex size-7 shrink-0 items-center justify-center"
          >
            <span
              className={cn(
                "flex size-4 items-center justify-center rounded border transition-colors",
                isBulkSelected ? "border-primary bg-primary text-primary-foreground" : "border-muted-foreground/40",
              )}
            >
              {isBulkSelected && (
                <svg className="size-3" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
                  <path d={CHECK_PATH} />
                </svg>
              )}
            </span>
          </button>
        )}

        <div className="min-w-0 flex-1">
          {/* Sender, attachment, unread dot, date */}
          <div className="flex items-center gap-1.5">
            <span className={cn("min-w-0 flex-1 truncate text-[15px]", isUnread ? "font-semibold text-foreground" : "text-foreground/90")}>
              {sender}
            </span>
            {isThread && (
              <ThreadBadge count={message.thread_count} expanded={expanded} onToggle={toggleExpand} className="px-2 py-1" />
            )}
            <RowMarks muted={muted} followUp={followUp} />
            {message.has_attachments && <Paperclip className="size-3.5 shrink-0 text-muted-foreground" />}
            <MailSourceIcon fetchedFrom={message.fetched_from} />
            {isUnread && (
              <button type="button" aria-label={t("markAsRead")} onClick={toggleRead} className="flex size-4 shrink-0 items-center justify-center">
                <span className="size-2 rounded-full bg-primary" />
              </button>
            )}
            <span title={formatDateTime(message.date)} className={cn("shrink-0 text-xs", isUnread ? "font-medium text-primary" : "text-muted-foreground")}>
              {listDate}
            </span>
          </div>

          {/* Subject, reaction */}
          <div className="flex items-center gap-1.5">
            <span className={cn("min-w-0 flex-1 truncate text-sm", isUnread ? "font-medium text-foreground" : "text-foreground/80")}>
              {subject}
            </span>
            {message.reaction && <span className="shrink-0 text-sm leading-none">{message.reaction}</span>}
          </div>
          {/* Preview, the labels (truncated, as in Gmail), then the star */}
          <div className="flex items-center gap-2">
            <p className="min-w-0 flex-1 truncate text-[13px] text-muted-foreground">{message.snippet || "\u00a0"}</p>
            <TagChips tags={message.tags} className="max-w-[45%] shrink-0" />
            <button
              type="button"
              aria-label={isFlagged ? t("unstar") : t("star")}
              onClick={toggleStar}
              className="ml-2 flex size-5 shrink-0 items-center justify-center"
            >
              <Star className={cn("size-4", isFlagged ? "fill-amber-400 text-amber-400" : "text-muted-foreground/40")} />
            </button>
          </div>
        </div>
      </div>,
    );

    if (!shouldAnimateSelection) return mobileRow;
    return (
      <motion.div
        data-testid="message-list-item-selection-transition"
        data-motion-props={serializedSelectionVariants}
        initial={selectionVariants.initial}
        animate={selectionVariants.animate}
        exit={selectionVariants.exit}
      >
        {mobileRow}
      </motion.div>
    );
  }

  // Comfortable layout
  const comfortableRow = (
    <div
      role="row"
      aria-selected={isSelected}
      tabIndex={0}
      onClick={onClick}
      {...prefetchHandlers}
      onKeyDown={(e) => {
        if (e.key === "Enter" || e.key === " ") {
          e.preventDefault();
          onClick(e as unknown as React.MouseEvent);
        }
      }}
      draggable
      onDragStart={handleDragStart}
      onDragEnd={handleDragEnd}
      style={{ height: messageRowHeight(density, mobile) }}
      className={cn(
        "group/row relative flex cursor-pointer items-center gap-3 border-b border-border px-3 py-1.5 outline-none transition-colors",
        !suppressHover && "hover:bg-accent active:bg-accent/70 dark:hover:bg-accent dark:active:bg-accent/70",
        isUnread ? "bg-background" : "bg-muted dark:bg-muted/40",
        isSelected && SELECTED_BG_INTERACTIVE,
        isDragging && "opacity-50",
      )}
    >
      {accountDots && <AccountDot message={message} />}
      {showAvatar && (
        <AvatarSelectToggle
          name={message.from_name}
          address={message.from_address}
          selected={isBulkSelected}
          onToggle={toggleBulk}
          animationMode={effectiveAnimationMode}
          title={selectHint}
          className="size-9 text-sm"
          checkClassName="size-4"
        />
      )}
      {showCheckbox && <RowCheckbox selected={isBulkSelected} onToggle={toggleBulk} title={selectHint} />}

      {/* Star, on the left as in the compact list (keeps the right side to the date and the counts) */}
      <button
        type="button"
        aria-label={isFlagged ? t("unstar") : t("star")}
        onClick={toggleStar}
        className="flex size-6 shrink-0 items-center justify-center rounded-sm hover:bg-muted-foreground/20"
      >
        {isFlagged ? (
          <Star className="size-[18px] fill-amber-400 text-amber-400" />
        ) : (
          <Star className="size-[18px] text-muted-foreground/40" />
        )}
      </button>

      {/* Unread indicator dot, in the left column with the checkbox and the star */}
      <button
        type="button"
        aria-label={isUnread ? t("markAsRead") : t("markAsUnread")}
        onClick={toggleRead}
        className="flex size-6 shrink-0 items-center justify-center rounded-full hover:bg-muted-foreground/20"
      >
        <span
          className={cn(
            "size-2.5 rounded-full",
            isUnread ? "bg-primary" : "bg-border",
          )}
        />
      </button>

      <div className="flex min-w-0 flex-1 flex-col gap-1.5">
      {/* Top row: sender + date */}
      <div className="flex items-center gap-2">
        {/* Sender name */}
        <span
          className={cn(
            "min-w-0 flex-1 truncate text-xs",
            isUnread ? "font-bold text-foreground" : "font-normal text-muted-foreground",
          )}
        >
          {sender}
        </span>

        {/* Date */}
        <span
          title={formatDateTime(message.date)}
          className={cn(
            "shrink-0 text-right text-xs tabular-nums",
            isUnread ? "font-bold text-foreground" : "font-normal text-muted-foreground",
          )}
        >
          {listDate}
        </span>
      </div>

      {/* Bottom row: subject + tags + snippet */}
      <div className="flex items-center gap-2">
        <div className="@container/comfortable-subject min-w-0 flex-1 pr-[clamp(0.5rem,3%,2.5rem)] text-sm">
          <div className="flex items-center gap-1.5">
            <span
              className={cn(
                "min-w-[min(50%,6rem)] truncate",
                // As in compact rows: room for the snippet only where it is shown.
                message.snippet && "@min-[24rem]/comfortable-subject:max-w-[75%]",
                isUnread ? "font-bold text-foreground" : "font-normal text-foreground/80",
              )}
            >
              {subject}
            </span>
            <TagChips tags={message.tags} className="max-w-[40%] shrink-0" />
            {message.snippet && (
              <span className="hidden min-w-0 flex-1 truncate font-normal text-muted-foreground @min-[24rem]/comfortable-subject:block">
                &mdash; {message.snippet}
              </span>
            )}
          </div>
        </div>

        {/* Thread count badge (expands the conversation) */}
        {isThread && (
          <ThreadBadge count={message.thread_count} expanded={expanded} onToggle={toggleExpand} className="py-0.5" />
        )}

        {/* Reaction emoji */}
        {message.reaction && (
          <span className="shrink-0 text-base leading-none" title={t("reaction")}>
            {message.reaction}
          </span>
        )}

        {/* The account it came through */}
        <RowMarks muted={muted} followUp={followUp} />

        {/* Attachment icon */}
        {message.has_attachments && (
          <Paperclip className="size-3.5 shrink-0 text-muted-foreground" />
        )}
        <MailSourceIcon fetchedFrom={message.fetched_from} />
      </div>
      </div>
    </div>
  );

  if (!shouldAnimateSelection) {
    return comfortableRow;
  }

  return (
    <motion.div
      data-testid="message-list-item-selection-transition"
      data-motion-props={serializedSelectionVariants}
      initial={selectionVariants.initial}
      animate={selectionVariants.animate}
      exit={selectionVariants.exit}
    >
      {comfortableRow}
    </motion.div>
  );
});

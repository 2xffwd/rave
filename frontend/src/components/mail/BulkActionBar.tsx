"use client";

import { useState, useRef, useCallback, useMemo } from "react";
import { AnimatePresence } from "framer-motion";
import {
  Archive,
  Mail,
  MailOpen,
  Star,
  Trash2,
  FolderInput,
  Tag,
  X,
  Loader2,
  AlarmClock,
  AlarmClockOff,
  Bell,
  BellOff,
  ShieldOff,
  Minus,
  FileArchive,
} from "lucide-react";
import { cn } from "@/lib/utils";
import { useUiStore } from "@/stores/useUiStore";
import { useClickOutside } from "@/hooks/useClickOutside";
import { createFadeSlideVariants, type MotionVariants } from "@/lib/motion/variants";
import { getMotionTokens } from "@/lib/motion/config";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import { ActionTooltip, ActionTooltipProvider } from "./ActionTooltip";
import { SnoozePicker } from "./SnoozeMenu";
import { useTranslations } from "@/lib/i18n";
import { formatNumber } from "@/lib/i18n/format";
import { formatFolderName } from "./FolderTree";
import { useMenuKeyboard } from "@/hooks/useMenuKeyboard";
import { useBulkActions } from "./useBulkActions";
import { DemoLocked, LOCKED_CLASS, useDemo } from "@/components/shared/DemoLocked";

const actionClass = cn(
  "flex size-6 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent active:bg-accent/70 hover:text-foreground",
  "disabled:pointer-events-none disabled:opacity-50",
);

/**
 * The selection's actions in wider layouts: the content of the list's header
 * row while messages are selected (MessageList swaps the folder name, count
 * and buttons for this, next to the select-all box), at the header's height,
 * so the list never moves down. Phones show the actions in the top app bar
 * instead (SelectionAppBar); only one of the two is mounted at a time, as both
 * answer the selection shortcuts through useBulkActions.
 */
export function BulkActionBar() {
  const t = useTranslations("bulk");
  const tl = useTranslations("mailList");
  const tm = useTranslations("mute");
  const tx = useTranslations("mboxExport");
  const demo = useDemo();
  const [moveMenuOpen, setMoveMenuOpen] = useState(false);
  const [tagMenuOpen, setTagMenuOpen] = useState(false);
  const [snoozeMenuOpen, setSnoozeMenuOpen] = useState(false);
  const snoozeMenuRef = useRef<HTMLDivElement>(null);
  const moveMenuRef = useRef<HTMLDivElement>(null);
  const tagMenuRef = useRef<HTMLDivElement>(null);

  const {
    selectedUids,
    activeFolder,
    folders,
    allTags,
    isBusy,
    clearBulkSelection,
    handleMarkRead,
    handleMarkUnread,
    handleStar,
    handleDelete,
    handleMoveTo: moveTo,
    handleArchive,
    canArchive,
    handleBulkTag: addTag,
    handleBulkUntag: removeTag,
    canSpam,
    handleSpam,
    allMatching,
    matchingCount,
    canSnooze,
    canUnsnooze,
    handleSnooze,
    handleUnsnooze,
    allMuted,
    handleMute,
    handleExportMbox,
  } = useBulkActions({
    openMove: useCallback(() => setMoveMenuOpen(true), []),
    openTags: useCallback(() => setTagMenuOpen(true), []),
    openSnooze: useCallback(() => setSnoozeMenuOpen(true), []),
  });

  const effectiveAnimationMode = useUiStore((s) => s.effectiveAnimationMode);
  // Fades in over the fast duration, like the phone's selection bar; no slide,
  // as it takes the place of the header's own content.
  const fade = useMemo<MotionVariants>(() => {
    const { duration } = getMotionTokens(effectiveAnimationMode);
    const transition = { type: "tween" as const, duration: duration.fast, ease: [0.2, 0, 0, 1] as const };
    return { initial: { opacity: 0 }, animate: { opacity: 1, transition }, exit: { opacity: 0, transition } };
  }, [effectiveAnimationMode]);
  const menuVariants = useMemo(() => createFadeSlideVariants(effectiveAnimationMode, "y"), [effectiveAnimationMode]);

  const closeMoveMenu = useCallback(() => setMoveMenuOpen(false), []);
  const closeTagMenu = useCallback(() => setTagMenuOpen(false), []);
  useClickOutside(moveMenuRef, closeMoveMenu, moveMenuOpen);
  useClickOutside(tagMenuRef, closeTagMenu, tagMenuOpen);
  const closeSnoozeMenu = useCallback(() => setSnoozeMenuOpen(false), []);
  useClickOutside(snoozeMenuRef, closeSnoozeMenu, snoozeMenuOpen);
  useMenuKeyboard(moveMenuRef, moveMenuOpen, closeMoveMenu);
  useMenuKeyboard(tagMenuRef, tagMenuOpen, closeTagMenu);

  const handleMoveTo = (folder: string) => {
    setMoveMenuOpen(false);
    moveTo(folder);
  };
  const handleBulkTag = (tagId: string) => {
    setTagMenuOpen(false);
    addTag(tagId);
  };
  const handleBulkUntag = (tagId: string) => {
    setTagMenuOpen(false);
    removeTag(tagId);
  };

  if (selectedUids.length === 0) return null;

  const actionContent = (
    <>
      {/* Selection count */}
      <span role="status" className="mr-2 truncate text-sm font-medium text-foreground">
        {allMatching
          ? t("selectedAllMatching", { count: matchingCount === null ? "…" : formatNumber(matchingCount) })
          : t("selected", { count: selectedUids.length })}
      </span>

      {isBusy && (
        <Loader2 className="mr-1 size-4 animate-spin text-muted-foreground" />
      )}

      {/* Archive */}
      {canArchive && (
        <ActionTooltip label={tl("archive")}>
          <button type="button" aria-label={tl("archive")} disabled={isBusy} onClick={handleArchive} className={actionClass}>
            <Archive className="size-4" />
          </button>
        </ActionTooltip>
      )}

      {/* Mark read */}
      <ActionTooltip label={t("markAsRead")}>
        <button
          type="button"
          aria-label={t("markAsRead")}
          disabled={isBusy}
          onClick={handleMarkRead}
          className={cn(
            actionClass,
          )}
        >
          <MailOpen className="size-4" />
        </button>
      </ActionTooltip>

      {/* Mark unread */}
      <ActionTooltip label={t("markAsUnread")}>
        <button
          type="button"
          aria-label={t("markAsUnread")}
          disabled={isBusy}
          onClick={handleMarkUnread}
          className={cn(
            actionClass,
          )}
        >
          <Mail className="size-4" />
        </button>
      </ActionTooltip>

      {/* Star */}
      <ActionTooltip label={t("star")}>
        <button
          type="button"
          aria-label={t("star")}
          disabled={isBusy}
          onClick={handleStar}
          className={cn(
            actionClass,
          )}
        >
          <Star className="size-4" />
        </button>
      </ActionTooltip>

      {/* Delete */}
      <ActionTooltip label={t("delete")}>
        <button
          type="button"
          aria-label={t("delete")}
          disabled={isBusy}
          onClick={handleDelete}
          className={cn(
            actionClass,
            "hover:text-destructive",
          )}
        >
          <Trash2 className="size-4" />
        </button>
      </ActionTooltip>

      {/* Spam */}
      {canSpam && (
        <ActionTooltip label={t("markAsJunk")}>
          <button type="button" aria-label={t("markAsJunk")} disabled={isBusy} onClick={handleSpam} className={actionClass}>
            <ShieldOff className="size-4" />
          </button>
        </ActionTooltip>
      )}

      {/* Move to folder */}
      <div className="relative" ref={moveMenuRef}>
        <ActionTooltip label={t("moveToFolder")}>
        <button
          type="button"
          aria-label={t("moveToFolder")}
          disabled={isBusy}
          onClick={() => setMoveMenuOpen((prev) => !prev)}
          className={cn(
            actionClass,
            moveMenuOpen && "bg-accent text-foreground",
          )}
        >
          <FolderInput className="size-4" />
        </button>
        </ActionTooltip>

        <AnimatePresence>
          {moveMenuOpen && (
          <AnimatedDiv
            variants={menuVariants}
            initial="initial"
            animate="animate"
            exit="exit"
            className="absolute left-0 top-full z-50 mt-2 min-w-[160px] rounded-md border border-border bg-popover py-1 shadow-md"
          >
            {folders
              .filter((f) => f.name !== activeFolder)
              .map((f) => (
                <button
                  key={f.name}
                  type="button"
                  data-menu-item
                  onClick={() => handleMoveTo(f.name)}
                  className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70"
                >
                  {formatFolderName(f.name)}
                </button>
              ))}
            {folders.filter((f) => f.name !== activeFolder).length === 0 && (
              <span className="block px-3 py-1.5 text-sm text-muted-foreground">
                {t("noOtherFolders")}
              </span>
            )}
          </AnimatedDiv>
          )}
        </AnimatePresence>
      </div>

      {/* Snooze */}
      {canSnooze && (
        <div className="relative" ref={snoozeMenuRef}>
          <ActionTooltip label={t("snooze")}>
            <button
              type="button"
              aria-label={t("snooze")}
              disabled={isBusy}
              onClick={() => setSnoozeMenuOpen((prev) => !prev)}
              className={cn(
                actionClass,
                snoozeMenuOpen && "bg-accent text-foreground",
              )}
            >
              <AlarmClock className="size-4" />
            </button>
          </ActionTooltip>
          {snoozeMenuOpen && (
            <div className="absolute left-0 top-full z-50 mt-2 min-w-[220px] rounded-md border border-border bg-popover shadow-md">
              <SnoozePicker
                onPick={(at) => {
                  setSnoozeMenuOpen(false);
                  handleSnooze(at);
                }}
              />
            </div>
          )}
        </div>
      )}

      {/* Mute / unmute (the rows on screen; not over all matching) */}
      {!allMatching && (
      <ActionTooltip label={allMuted ? tm("unmute") : tm("muteConversation")}>
        <button
          type="button"
          aria-label={allMuted ? tm("unmute") : tm("muteConversation")}
          disabled={isBusy}
          onClick={handleMute}
          className={actionClass}
        >
          {allMuted ? <Bell className="size-4" /> : <BellOff className="size-4" />}
        </button>
      </ActionTooltip>
      )}

      {/* Unsnooze */}
      {canUnsnooze && (
        <ActionTooltip label={t("unsnoozeTooltip")}>
          <button
            type="button"
            aria-label={t("unsnooze")}
            disabled={isBusy}
            onClick={handleUnsnooze}
            className={cn(
              actionClass,
            )}
          >
            <AlarmClockOff className="size-4" />
          </button>
        </ActionTooltip>
      )}

      {/* Tag */}
      <div className="relative" ref={tagMenuRef}>
        <ActionTooltip label={t("addTag")}>
        <button
          type="button"
          aria-label={t("addTag")}
          disabled={isBusy}
          onClick={() => setTagMenuOpen((prev) => !prev)}
          className={cn(
            actionClass,
            tagMenuOpen && "bg-accent text-foreground",
          )}
        >
          <Tag className="size-4" />
        </button>
        </ActionTooltip>

        <AnimatePresence>
          {tagMenuOpen && (
          <AnimatedDiv
            variants={menuVariants}
            initial="initial"
            animate="animate"
            exit="exit"
            className="absolute left-0 top-full z-50 mt-2 min-w-[160px] rounded-md border border-border bg-popover py-1 shadow-md"
          >
            {allTags.map((tag) => (
              <div key={tag.id} className="flex items-center">
                <button
                  type="button"
                  data-menu-item
                  onClick={() => handleBulkTag(tag.id)}
                  className="flex min-w-0 flex-1 items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70"
                >
                  <span
                    className="size-2.5 shrink-0 rounded-full"
                    style={{ backgroundColor: tag.color }}
                  />
                  {tag.name}
                </button>
                {/* Remove the tag instead */}
                <button
                  type="button"
                  data-menu-item
                  aria-label={t("removeTagNamed", { name: tag.name })}
                  title={t("removeTagNamed", { name: tag.name })}
                  onClick={() => handleBulkUntag(tag.id)}
                  className="flex size-7 shrink-0 items-center justify-center text-muted-foreground transition-colors hover:bg-accent hover:text-foreground active:bg-accent/70"
                >
                  <Minus className="size-3.5" />
                </button>
              </div>
            ))}
            {allTags.length === 0 && (
              <span className="block px-3 py-1.5 text-sm text-muted-foreground">
                {t("noTags")}
              </span>
            )}
          </AnimatedDiv>
          )}
        </AnimatePresence>
      </div>

      {/* Export as mbox */}
      {demo ? (
        <DemoLocked reason="lockedJobs" note="popover" align="start">
          {(locked) => (
            <button type="button" aria-label={tx("exportSelected")} className={cn(actionClass, LOCKED_CLASS)} {...locked}>
              <FileArchive className="size-4" />
            </button>
          )}
        </DemoLocked>
      ) : (
        <ActionTooltip label={tx("exportSelected")}>
          <button type="button" aria-label={tx("exportSelected")} disabled={isBusy} onClick={handleExportMbox} className={actionClass}>
            <FileArchive className="size-4" />
          </button>
        </ActionTooltip>
      )}

      {/* Spacer */}
      <div className="flex-1" />

      {/* Clear selection */}
      <ActionTooltip label={t("clearSelection")}>
        <button
          type="button"
          aria-label={t("clearSelection")}
          onClick={clearBulkSelection}
          className={actionClass}
        >
          <X className="size-4" />
        </button>
      </ActionTooltip>
    </>
  );

  return (
    <ActionTooltipProvider>
      <AnimatedDiv
        data-testid="bulk-action-bar-transition"
        variants={fade}
        initial="initial"
        animate="animate"
        className="flex h-6 min-w-0 flex-1 items-center gap-1"
      >
        {actionContent}
      </AnimatedDiv>
    </ActionTooltipProvider>
  );
}

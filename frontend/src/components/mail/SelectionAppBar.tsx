"use client";

import { useCallback, useMemo, useRef, useState } from "react";
import {
  AlarmClock,
  AlarmClockOff,
  Archive,
  Check,
  CheckCheck,
  FileArchive,
  FolderInput,
  Mail,
  MailOpen,
  Minus,
  MoreVertical,
  ShieldOff,
  Star,
  Tag,
  Trash2,
  X,
} from "lucide-react";
import { messageSelectionKey, selectsAcrossFolders } from "@/lib/messageSelection";
import { useUiStore } from "@/stores/useUiStore";
import { useMessages } from "@/hooks/useMessages";
import { useTagMessages } from "@/hooks/useTags";
import { useShownSearchResults } from "@/hooks/useSearch";
import { useListScope } from "@/hooks/useFolderSources";
import { useClickOutside } from "@/hooks/useClickOutside";
import { useMenuKeyboard } from "@/hooks/useMenuKeyboard";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import { getMotionTokens } from "@/lib/motion/config";
import type { MotionVariants } from "@/lib/motion/variants";
import { useTranslations } from "@/lib/i18n";
import { formatNumber } from "@/lib/i18n/format";
import { cn } from "@/lib/utils";
import type { MessageHeader } from "@/types/message";
import { formatFolderName } from "./FolderTree";
import { SnoozePicker } from "./SnoozeMenu";
import { useBulkActions } from "./useBulkActions";
import { DemoLockedMenuItem, useDemo } from "@/components/shared/DemoLocked";

type Panel = "more" | "move" | "tags" | "untag" | "snooze";

const buttonClass =
  "flex size-11 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-accent active:bg-accent/70 hover:text-foreground disabled:pointer-events-none disabled:opacity-50";
const itemClass =
  "flex w-full items-center gap-2 px-3 py-2 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70";

/**
 * The phone's top app bar while messages are selected (as in Gmail): close,
 * the count, the common actions and a More menu with the rest. It takes the
 * place of the folder bar (or the search field) at the same height, so the
 * list below never moves. While searching it acts on the search results.
 */
export function SelectionAppBar() {
  const t = useTranslations("bulk");
  const tl = useTranslations("mailList");
  const tc = useTranslations("common");
  const tx = useTranslations("mboxExport");
  const demo = useDemo();
  const [panel, setPanel] = useState<Panel | null>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const close = useCallback(() => setPanel(null), []);
  useClickOutside(menuRef, close, panel !== null);
  useMenuKeyboard(menuRef, panel !== null, close);

  const actions = useBulkActions({
    openMove: useCallback(() => setPanel("move"), []),
    openTags: useCallback(() => setPanel("tags"), []),
    openSnooze: useCallback(() => setPanel("snooze"), []),
  });
  const { selectedUids, activeFolder, folders, allTags, isBusy } = actions;

  // The loaded list (or search results): for Select all and to offer Mark read or Mark unread.
  const activeTagId = useUiStore((s) => s.activeTagId);
  const acrossFolders = useUiStore(selectsAcrossFolders);
  const scope = useListScope();
  const listFolder = useUiStore((s) => s.activeFolder);
  const { data: folderData, isPlaceholderData } = useMessages(listFolder, scope);
  const { data: tagData } = useTagMessages(activeTagId);
  const searchResults = useShownSearchResults();
  const listMessages = useMemo<Pick<MessageHeader, "uid" | "folder_name" | "flags">[]>(
    () =>
      searchResults
        ?? (activeTagId ? (tagData?.messages ?? []) : isPlaceholderData ? [] : (folderData?.pages.flatMap((p) => p.messages) ?? [])),
    [searchResults, activeTagId, tagData, folderData, isPlaceholderData],
  );
  const selectAllMessages = useUiStore((s) => s.selectAllMessages);
  const allSelected = listMessages.length > 0 && selectedUids.length >= listMessages.length;
  const anyUnread = useMemo(() => {
    const selected = new Set(selectedUids);
    return listMessages.some((m) => selected.has(messageSelectionKey(m, acrossFolders)) && !m.flags.includes("\\Seen"));
  }, [listMessages, selectedUids, acrossFolders]);

  const mode = useUiStore((s) => s.effectiveAnimationMode);
  const fade = useMemo<MotionVariants>(() => {
    const { duration } = getMotionTokens(mode);
    const transition = { type: "tween" as const, duration: duration.fast, ease: [0.2, 0, 0, 1] as const };
    return { initial: { opacity: 0 }, animate: { opacity: 1, transition }, exit: { opacity: 0, transition } };
  }, [mode]);

  const count = selectedUids.length;
  // All N matching: the whole set's count (… while it is counted).
  const shownCount = actions.allMatching ? (actions.matchingCount === null ? "…" : formatNumber(actions.matchingCount)) : String(count);
  const countLabel = actions.allMatching ? t("selectedAllMatching", { count: shownCount }) : t("selected", { count });
  const run = (fn: () => void) => () => {
    setPanel(null);
    fn();
  };

  return (
    <AnimatedDiv
      key="selection-app-bar"
      data-testid="selection-app-bar"
      variants={fade}
      initial="initial"
      animate="animate"
      exit="exit"
      className="md:hidden flex shrink-0 items-center gap-1 border-b border-border bg-muted px-1 py-1"
    >
      <button type="button" aria-label={t("clearSelection")} onClick={actions.clearBulkSelection} className={buttonClass}>
        <X className="size-6" />
      </button>
      <span
        role="status"
        aria-label={countLabel}
        data-testid="selection-count"
        className="flex min-w-0 flex-1 items-center gap-1 whitespace-nowrap text-base font-semibold tabular-nums"
      >
        <span aria-hidden="true">{shownCount}</span>
        <Check aria-hidden="true" className="size-4 text-muted-foreground" />
        <span className="sr-only">{countLabel}</span>
      </span>

      {actions.canArchive && (
        <button type="button" aria-label={tl("archive")} disabled={isBusy} onClick={actions.handleArchive} className={buttonClass}>
          <Archive className="size-5" />
        </button>
      )}
      <button type="button" aria-label={t("delete")} disabled={isBusy} onClick={actions.handleDelete} className={buttonClass}>
        <Trash2 className="size-5" />
      </button>
      {anyUnread ? (
        <button type="button" aria-label={t("markAsRead")} disabled={isBusy} onClick={actions.handleMarkRead} className={buttonClass}>
          <MailOpen className="size-5" />
        </button>
      ) : (
        <button type="button" aria-label={t("markAsUnread")} disabled={isBusy} onClick={actions.handleMarkUnread} className={buttonClass}>
          <Mail className="size-5" />
        </button>
      )}

      <div className="relative flex" ref={menuRef}>
        <button
          type="button"
          aria-label={t("moveToFolder")}
          aria-haspopup="menu"
          aria-expanded={panel === "move"}
          disabled={isBusy}
          onClick={() => setPanel((p) => (p === "move" ? null : "move"))}
          className={cn(buttonClass, panel === "move" && "bg-accent text-foreground")}
        >
          <FolderInput className="size-5" />
        </button>
        <button
          type="button"
          aria-label={tc("moreActions")}
          aria-haspopup="menu"
          aria-expanded={panel !== null}
          disabled={isBusy}
          onClick={() => setPanel((p) => (p ? null : "more"))}
          className={cn(buttonClass, panel !== null && panel !== "move" && "bg-accent text-foreground")}
        >
          <MoreVertical className="size-5" />
        </button>

        {panel === "snooze" ? (
          <div role="dialog" aria-label={t("snooze")} data-state="open" className="absolute right-0 top-12 z-50 min-w-[230px] rounded-md border border-border bg-popover shadow-md">
            <SnoozePicker
              onPick={(at) => {
                setPanel(null);
                actions.handleSnooze(at);
              }}
            />
          </div>
        ) : panel !== null ? (
          <div
            role="menu"
            data-state="open"
            aria-label={panel === "move" ? t("moveToFolder") : panel === "tags" ? t("addTag") : panel === "untag" ? t("removeTag") : tc("moreActions")}
            className="absolute right-0 top-12 z-50 max-h-[70vh] min-w-[200px] overflow-y-auto rounded-md border border-border bg-popover py-1 shadow-md"
          >
            {panel === "more" && (
              <>
                <button type="button" role="menuitem" data-menu-item onClick={run(anyUnread ? actions.handleMarkUnread : actions.handleMarkRead)} className={itemClass}>
                  {anyUnread ? <Mail className="size-4" /> : <MailOpen className="size-4" />}
                  {anyUnread ? t("markAsUnread") : t("markAsRead")}
                </button>
                <button type="button" role="menuitem" data-menu-item onClick={run(actions.handleStar)} className={itemClass}>
                  <Star className="size-4" />
                  {t("star")}
                </button>
                {actions.canSnooze && (
                  <button type="button" role="menuitem" data-menu-item onClick={() => setPanel("snooze")} className={itemClass}>
                    <AlarmClock className="size-4" />
                    {t("snooze")}
                  </button>
                )}
                {actions.canUnsnooze && (
                  <button type="button" role="menuitem" data-menu-item onClick={run(actions.handleUnsnooze)} className={itemClass}>
                    <AlarmClockOff className="size-4" />
                    {t("unsnooze")}
                  </button>
                )}
                {actions.canSpam && (
                  <button type="button" role="menuitem" data-menu-item onClick={run(actions.handleSpam)} className={itemClass}>
                    <ShieldOff className="size-4" />
                    {t("markAsJunk")}
                  </button>
                )}
                <button type="button" role="menuitem" data-menu-item onClick={() => setPanel("tags")} className={itemClass}>
                  <Tag className="size-4" />
                  {t("addTag")}
                </button>
                {allTags.length > 0 && (
                  <button type="button" role="menuitem" data-menu-item onClick={() => setPanel("untag")} className={itemClass}>
                    <Minus className="size-4" />
                    {t("removeTag")}
                  </button>
                )}
                {demo ? (
                  <DemoLockedMenuItem reason="lockedJobs" role="menuitem" icon={<FileArchive className="size-4" />} className="py-2">
                    {tx("exportSelected")}
                  </DemoLockedMenuItem>
                ) : (
                  <button type="button" role="menuitem" data-menu-item onClick={run(actions.handleExportMbox)} className={itemClass}>
                    <FileArchive className="size-4" />
                    {tx("exportSelected")}
                  </button>
                )}
                <div className="my-1 border-t border-border" />
                <button
                  type="button"
                  role="menuitem"
                  data-menu-item
                  onClick={run(() =>
                    allSelected ? actions.clearBulkSelection() : selectAllMessages(listMessages.map((m) => messageSelectionKey(m, acrossFolders))),
                  )}
                  className={itemClass}
                >
                  <CheckCheck className="size-4" />
                  {allSelected ? tl("deselectAll") : tl("selectAll")}
                </button>
              </>
            )}
            {panel === "move" && (
              <>
                {folders
                  .filter((f) => f.name !== activeFolder)
                  .map((f) => (
                    <button key={f.name} type="button" role="menuitem" data-menu-item onClick={run(() => actions.handleMoveTo(f.name))} className={itemClass}>
                      {formatFolderName(f.name)}
                    </button>
                  ))}
                {folders.every((f) => f.name === activeFolder) && (
                  <span className="block px-3 py-2 text-sm text-muted-foreground">{t("noOtherFolders")}</span>
                )}
              </>
            )}
            {panel === "tags" && (
              <>
                {allTags.map((tag) => (
                  <button key={tag.id} type="button" role="menuitem" data-menu-item onClick={run(() => actions.handleBulkTag(tag.id))} className={itemClass}>
                    <span className="size-2.5 shrink-0 rounded-full" style={{ backgroundColor: tag.color }} />
                    {tag.name}
                  </button>
                ))}
                {allTags.length === 0 && <span className="block px-3 py-2 text-sm text-muted-foreground">{t("noTags")}</span>}
              </>
            )}
            {panel === "untag" &&
              allTags.map((tag) => (
                <button key={tag.id} type="button" role="menuitem" data-menu-item onClick={run(() => actions.handleBulkUntag(tag.id))} className={itemClass}>
                  <span className="size-2.5 shrink-0 rounded-full" style={{ backgroundColor: tag.color }} />
                  {tag.name}
                </button>
              ))}
          </div>
        ) : null}
      </div>
    </AnimatedDiv>
  );
}

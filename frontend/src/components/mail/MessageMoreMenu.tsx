"use client";

import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { AlarmClock, AlarmClockOff, Bell, BellOff, BellRing, Download, FileArchive, FilePlus2, ListFilter, ListTodo, MoreHorizontal, NotebookPen, Printer } from "lucide-react";
import { Button } from "@/components/ui/button";
import { ActionTooltip } from "./ActionTooltip";
import { DemoLockedMenuItem, useDemo } from "@/components/shared/DemoLocked";
import { SnoozePicker } from "./SnoozeMenu";
import { FOLLOW_UP_DAYS, type FollowUp } from "@/hooks/useFollowUps";
import { useMenuKeyboard } from "@/hooks/useMenuKeyboard";
import { useTranslations } from "@/lib/i18n";
import { shortcutHint, useShortcutBindings } from "@/lib/shortcuts/useShortcutBindings";

const ITEM_CLASS =
  "flex w-full items-center gap-2 px-3 py-1.5 text-left [&>svg]:shrink-0 text-sm transition-colors hover:bg-accent focus-visible:bg-accent focus-visible:outline-none active:bg-accent/70 disabled:pointer-events-none disabled:opacity-40";

/** A bar button moved into the menu when the bar runs out of room. */
export interface MoreMenuExtraItem {
  key: string;
  icon: ReactNode;
  label: string;
  onSelect: () => void;
  /** The keyboard shortcut shown beside the label. */
  shortcut?: string | null;
}

/** Mute or unmute the open message's conversation. */
export interface MoreMenuMute {
  muted: boolean;
  onToggle: () => void;
}

/** The open message's follow-up reminder ("Remind me if no reply in N days"). */
export interface MoreMenuFollowUp {
  /** Its reminder, waiting or brought back. */
  current?: FollowUp;
  /** A message of the user's own, so a reminder can be set. */
  canSet: boolean;
  onSet: (days: number) => void;
  /** Cancel the reminder, or dismiss the note of a message brought back. */
  onRemove: () => void;
}

/** Save the open message in Notes (only with Notes on the server). */
export interface MoreMenuNotes {
  /** A new note in the Inbox. */
  onSave: () => void;
  /** At the end of a note picked next. */
  onAdd: () => void;
}

/**
 * The reading pane's "⋯" menu: Snooze (and Unsnooze in the Snoozed folder),
 * Mute, the follow-up reminder, Print, Download (.eml), Export conversation (mbox), Make task,
 * Save as note and Add to note… (with Notes on) and Filter messages like this. The snooze picker opens under the same button, also
 * from the snooze shortcut (the store's `snoozeMenuOpen`). In a narrow bar
 * the last bar buttons come first (`extraItems`).
 */
export function MessageMoreMenu({
  disabled,
  showLabel,
  snoozeOpen,
  onSnoozeOpenChange,
  snoozeDisabled,
  onSnooze,
  onUnsnooze,
  onPrint,
  onDownloadEml,
  onExportMbox,
  onMakeTask,
  onFilterLike,
  notes,
  mute,
  followUp,
  extraItems = [],
}: {
  disabled: boolean;
  showLabel: boolean;
  snoozeOpen: boolean;
  onSnoozeOpenChange: (open: boolean) => void;
  snoozeDisabled: boolean;
  onSnooze: (at: Date) => void;
  /** Given in the Snoozed folder: the message goes back now. */
  onUnsnooze?: () => void;
  onPrint: () => void;
  /** Save the message's source as a .eml file. */
  onDownloadEml: () => void;
  /** Save the whole conversation as one .mbox file (locked in the demo). */
  onExportMbox: () => void;
  onMakeTask: () => void;
  /** Open the filter editor with the message's sender as the condition. */
  onFilterLike?: () => void;
  notes?: MoreMenuNotes;
  mute?: MoreMenuMute;
  followUp?: MoreMenuFollowUp;
  /** Bar buttons that did not fit, shown first. */
  extraItems?: MoreMenuExtraItem[];
}) {
  const tc = useTranslations("common");
  const t = useTranslations("reader.actions");
  const ts = useTranslations("snooze");
  const tm = useTranslations("mute");
  const tf = useTranslations("followUp");
  const tx = useTranslations("mboxExport");
  const tn = useTranslations("notes.capture");
  const demo = useDemo();
  const bindings = useShortcutBindings();
  const snoozeKey = shortcutHint(bindings, "snooze");
  const muteKey = shortcutHint(bindings, "mute");
  // The day choices of the follow-up reminder, in place of the menu.
  const [daysOpen, setDaysOpen] = useState(false);
  const makeTaskKey = shortcutHint(bindings, "makeTask");
  const [menuOpen, setMenuOpen] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  const menuRef = useRef<HTMLDivElement>(null);
  const buttonRef = useRef<HTMLButtonElement>(null);

  const close = useCallback(() => {
    setMenuOpen(false);
    setDaysOpen(false);
  }, []);
  // Escape gives the focus back to the button, as a menu should.
  const closeAndFocus = useCallback(() => {
    setMenuOpen(false);
    setDaysOpen(false);
    buttonRef.current?.focus();
  }, []);
  useMenuKeyboard(menuRef, menuOpen && !daysOpen, closeAndFocus);
  const daysRef = useRef<HTMLDivElement>(null);
  useMenuKeyboard(daysRef, daysOpen, closeAndFocus);

  const pickerOpen = snoozeOpen && !snoozeDisabled && !disabled;
  useEffect(() => {
    if (!menuOpen && !pickerOpen && !daysOpen) return;
    function onDown(e: MouseEvent) {
      if (ref.current && !ref.current.contains(e.target as Node)) {
        close();
        onSnoozeOpenChange(false);
      }
    }
    function onKey(e: KeyboardEvent) {
      if (e.key === "Escape" && pickerOpen) {
        e.stopPropagation();
        onSnoozeOpenChange(false);
      }
    }
    document.addEventListener("mousedown", onDown);
    document.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("keydown", onKey, true);
    };
  }, [menuOpen, pickerOpen, daysOpen, close, onSnoozeOpenChange]);

  const run = (action: () => void) => {
    setMenuOpen(false);
    action();
  };

  const label = tc("moreActions");
  return (
    <div ref={ref} className="relative">
      <ActionTooltip label={label}>
        <Button
          ref={buttonRef}
          aria-label={label}
          aria-haspopup="menu"
          aria-expanded={menuOpen}
          variant="ghost"
          size={showLabel ? "sm" : "icon-sm"}
          className="shrink-0 gap-1.5"
          disabled={disabled}
          onClick={() => {
            onSnoozeOpenChange(false);
            setMenuOpen((o) => !o);
          }}
          onKeyDown={(e) => {
            // ArrowDown on the button opens the menu (its first item takes the focus).
            if (e.key === "ArrowDown" && !menuOpen) {
              e.preventDefault();
              onSnoozeOpenChange(false);
              setMenuOpen(true);
            }
          }}
        >
          <MoreHorizontal className="size-4" />
          {showLabel && <span>{tc("more")}</span>}
        </Button>
      </ActionTooltip>

      {menuOpen && !pickerOpen && (
        <div
          ref={menuRef}
          role="menu"
          aria-label={label}
          className="absolute right-0 top-full z-50 mt-1 w-max min-w-[200px] max-w-[calc(100vw-1rem)] rounded-md border border-border bg-popover py-1 shadow-md"
        >
          {extraItems.map((item) => (
            <button key={item.key} type="button" role="menuitem" data-menu-item data-overflow-item={item.key} onClick={() => run(item.onSelect)} className={ITEM_CLASS}>
              {item.icon}
              <span className="flex-1">{item.label}</span>
              {item.shortcut && <kbd className="text-xs text-muted-foreground">{item.shortcut}</kbd>}
            </button>
          ))}
          {extraItems.length > 0 && <div role="separator" className="my-1 border-t border-border" />}
          <button
            type="button"
            role="menuitem"
            data-menu-item
            disabled={snoozeDisabled}
            onClick={() => run(() => onSnoozeOpenChange(true))}
            className={ITEM_CLASS}
          >
            <AlarmClock className="size-3.5" />
            <span className="flex-1">{ts("snooze")}</span>
            {snoozeKey && <kbd className="text-xs text-muted-foreground">{snoozeKey}</kbd>}
          </button>
          {onUnsnooze && (
            <button type="button" role="menuitem" data-menu-item title={t("unsnoozeHint")} onClick={() => run(onUnsnooze)} className={ITEM_CLASS}>
              <AlarmClockOff className="size-3.5" />
              <span className="flex-1">{t("unsnooze")}</span>
            </button>
          )}
          {mute && (
            <button type="button" role="menuitem" data-menu-item title={mute.muted ? undefined : tm("muteHint")} onClick={() => run(mute.onToggle)} className={ITEM_CLASS}>
              {mute.muted ? <Bell className="size-3.5" /> : <BellOff className="size-3.5" />}
              <span className="flex-1">{mute.muted ? tm("unmute") : tm("muteConversation")}</span>
              {muteKey && <kbd className="text-xs text-muted-foreground">{muteKey}</kbd>}
            </button>
          )}
          {followUp?.current ? (
            <button type="button" role="menuitem" data-menu-item onClick={() => run(followUp.onRemove)} className={ITEM_CLASS}>
              <BellRing className="size-3.5" />
              <span className="flex-1">{followUp.current.returned_at ? tf("dismiss") : tf("cancelReminder")}</span>
            </button>
          ) : followUp?.canSet ? (
            <button
              type="button"
              role="menuitem"
              data-menu-item
              title={tf("hint")}
              onClick={() => {
                setMenuOpen(false);
                setDaysOpen(true);
              }}
              className={ITEM_CLASS}
            >
              <BellRing className="size-3.5" />
              <span className="flex-1">{tf("remindEllipsis")}</span>
            </button>
          ) : null}
          <button type="button" role="menuitem" data-menu-item onClick={() => run(onPrint)} className={ITEM_CLASS}>
            <Printer className="size-3.5" />
            <span className="flex-1">{t("print")}</span>
          </button>
          <button type="button" role="menuitem" data-menu-item onClick={() => run(onDownloadEml)} className={ITEM_CLASS}>
            <Download className="size-3.5" />
            <span className="flex-1">{t("downloadEml")}</span>
          </button>
          {demo ? (
            <DemoLockedMenuItem reason="lockedJobs" role="menuitem" icon={<FileArchive className="size-3.5" />}>
              {tx("exportConversation")}
            </DemoLockedMenuItem>
          ) : (
            <button type="button" role="menuitem" data-menu-item onClick={() => run(onExportMbox)} className={ITEM_CLASS}>
              <FileArchive className="size-3.5" />
              <span className="flex-1">{tx("exportConversation")}</span>
            </button>
          )}
          <button type="button" role="menuitem" data-menu-item title={t("makeTaskHint")} onClick={() => run(onMakeTask)} className={ITEM_CLASS}>
            <ListTodo className="size-3.5" />
            <span className="flex-1">{t("makeTask")}</span>
            {makeTaskKey && <kbd className="text-xs text-muted-foreground">{makeTaskKey}</kbd>}
          </button>
          {notes && (
            <>
              <button type="button" role="menuitem" data-menu-item title={tn("saveAsNoteHint")} onClick={() => run(notes.onSave)} className={ITEM_CLASS}>
                <NotebookPen className="size-3.5" />
                <span className="flex-1">{tn("saveAsNote")}</span>
              </button>
              <button type="button" role="menuitem" data-menu-item onClick={() => run(notes.onAdd)} className={ITEM_CLASS}>
                <FilePlus2 className="size-3.5" />
                <span className="flex-1">{tn("addToNote")}</span>
              </button>
            </>
          )}
          {onFilterLike && (
            <button type="button" role="menuitem" data-menu-item onClick={() => run(onFilterLike)} className={ITEM_CLASS}>
              <ListFilter className="size-3.5" />
              <span className="flex-1">{t("filterLikeThis")}</span>
            </button>
          )}
        </div>
      )}

      {daysOpen && followUp && (
        <div
          ref={daysRef}
          role="menu"
          aria-label={tf("remindIfNoReply")}
          className="absolute right-0 top-full z-50 mt-1 w-max min-w-[220px] max-w-[calc(100vw-1rem)] rounded-md border border-border bg-popover py-1 shadow-md"
        >
          <div className="px-3 pb-1 pt-0.5 text-xs font-medium text-muted-foreground">{tf("remindIfNoReply")}</div>
          {FOLLOW_UP_DAYS.map((d) => (
            <button
              key={d}
              type="button"
              role="menuitem"
              data-menu-item
              onClick={() => {
                setDaysOpen(false);
                followUp.onSet(d);
              }}
              className={ITEM_CLASS}
            >
              <span className="flex-1">{tf("inDays", { days: d })}</span>
            </button>
          ))}
        </div>
      )}

      {pickerOpen && (
        <div className="absolute right-0 top-full z-50 mt-1 w-max min-w-[220px] max-w-[calc(100vw-1rem)] rounded-md border border-border bg-popover shadow-md">
          <SnoozePicker
            onPick={(at) => {
              onSnoozeOpenChange(false);
              onSnooze(at);
            }}
          />
        </div>
      )}
    </div>
  );
}

"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { AnimatePresence } from "framer-motion";
import { NotebookPen, Pencil, Trash2, Plus, Smile } from "lucide-react";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import { createScaleFadeVariants } from "@/lib/motion/variants";
import { useUiStore } from "@/stores/useUiStore";
import { useCalendarStore } from "@/stores/useCalendarStore";
import { useDeleteEvent } from "@/hooks/useCalendar";
import { formatTime, formatDateISO } from "./calendarUtils";
import type { RecurrenceScope } from "@/types/calendar";
import { useTranslations } from "@/lib/i18n";
import { formatCalendarDate } from "@/lib/i18n/format";

/**
 * Context menu state. Null = closed.
 * - "event": right-click/long-press on an event chip
 * - "slot": right-click on a timed hour slot
 * - "day": right-click on an all-day/month cell
 */
export type CalendarContextMenuState =
  | { x: number; y: number; type: "event"; eventId: string; eventTitle: string; recurring?: boolean; guestCopy?: boolean }
  | { x: number; y: number; type: "slot"; date: Date; hour: number }
  | { x: number; y: number; type: "day"; date: Date };

/** Props for CalendarContextMenu. */
type CalendarContextMenuProps = {
  state: CalendarContextMenuState | null;
  onClose: () => void;
  timeFormat: string;
  /** When provided, shows "Add sticker" on day cells. */
  onAddSticker?: (date: Date) => void;
  /** When provided (Notes is on), shows "Open day note" on days and time slots. */
  onOpenDayNote?: (date: Date) => void;
};

const MENU_WIDTH = 188;
const MENU_MAX_HEIGHT = 160;
const MARGIN = 8;

export function CalendarContextMenu({ state, onClose, timeFormat, onAddSticker, onOpenDayNote }: CalendarContextMenuProps) {
  const t = useTranslations("calendar.contextMenu");
  const td = useTranslations("calendar.detail");
  const tf = useTranslations("calendar.form");
  const tc = useTranslations("common");
  const tn = useTranslations("notes");
  const openEventForm = useCalendarStore((s) => s.openEventForm);
  const setDate = useCalendarStore((s) => s.setDate);
  const selectEvent = useCalendarStore((s) => s.selectEvent);
  const effectiveAnimationMode = useUiStore((s) => s.effectiveAnimationMode);
  const motionProps = useMemo(() => createScaleFadeVariants(effectiveAnimationMode), [effectiveAnimationMode]);
  const ref = useRef<HTMLDivElement>(null);
  const deleteEvent = useDeleteEvent();
  const [confirmDelete, setConfirmDelete] = useState(false);

  const handleClose = useCallback(() => {
    setConfirmDelete(false);
    onClose();
  }, [onClose]);

  useEffect(() => {
    if (!state) return;
    function handleKey(e: KeyboardEvent) {
      if (e.key === "Escape") {
        if (confirmDelete) { setConfirmDelete(false); return; }
        handleClose();
      }
    }
    function handleClick(e: MouseEvent) {
      if (ref.current && !ref.current.contains(e.target as Node)) handleClose();
    }
    document.addEventListener("keydown", handleKey);
    document.addEventListener("mousedown", handleClick);
    return () => {
      document.removeEventListener("keydown", handleKey);
      document.removeEventListener("mousedown", handleClick);
    };
  }, [state, handleClose, confirmDelete]);

  const style = useMemo(() => {
    if (!state) return {};
    let left = state.x + MARGIN;
    let top = state.y + MARGIN;
    if (left + MENU_WIDTH > window.innerWidth - MARGIN) left = state.x - MENU_WIDTH - MARGIN;
    if (top + MENU_MAX_HEIGHT > window.innerHeight - MARGIN) top = state.y - MENU_MAX_HEIGHT - MARGIN;
    return { left, top, width: MENU_WIDTH };
  }, [state]);

  if (typeof document === "undefined") return null;

  return createPortal(
    <AnimatePresence>
      {state && (
        <AnimatedDiv
          ref={ref}
          variants={motionProps}
          initial="initial"
          animate="animate"
          exit="exit"
          className="fixed z-[70] overflow-hidden rounded-lg border border-border bg-background py-1 shadow-xl"
          style={style}
        >
          {state.type === "event" && !confirmDelete && (
            <>
              {!state.guestCopy && <button
                type="button"
                onClick={() => { openEventForm(state.eventId); handleClose(); }}
                className="flex w-full items-center gap-2.5 px-3 py-1.5 text-sm text-foreground hover:bg-accent"
              >
                <Pencil className="size-3.5 shrink-0 text-muted-foreground" />
                {tc("edit")}
              </button>}
              <button
                type="button"
                onClick={() => setConfirmDelete(true)}
                className="flex w-full items-center gap-2.5 px-3 py-1.5 text-sm text-destructive hover:bg-destructive/10"
              >
                <Trash2 className="size-3.5 shrink-0" />
                {tc("delete")}
              </button>
            </>
          )}

          {state.type === "event" && confirmDelete && state.recurring && (
            <div className="px-3 py-2" data-testid="context-delete-scope">
              <p className="mb-2 truncate text-xs text-muted-foreground">
                {t("confirmDelete", { title: state.eventTitle })}
              </p>
              <div className="flex flex-col gap-1">
                {(["this", "following", "all"] as RecurrenceScope[]).map((scope) => (
                  <button
                    key={scope}
                    type="button"
                    disabled={deleteEvent.isPending}
                    onClick={() =>
                      deleteEvent.mutate({ id: state.eventId, scope }, { onSuccess: () => { selectEvent(null); handleClose(); } })
                    }
                    className="rounded px-2 py-1 text-left text-xs text-destructive hover:bg-destructive/10 disabled:opacity-50"
                  >
                    {scope === "this" ? tf("scopeThis") : scope === "following" ? tf("scopeFollowing") : tf("scopeAll")}
                  </button>
                ))}
                <button
                  type="button"
                  onClick={() => setConfirmDelete(false)}
                  className="mt-1 rounded border border-input px-2 py-1 text-xs hover:bg-accent"
                >
                  {tc("cancel")}
                </button>
              </div>
            </div>
          )}

          {state.type === "event" && confirmDelete && !state.recurring && (
            <div className="px-3 py-2">
              <p className="mb-2 truncate text-xs text-muted-foreground">
                {t("confirmDelete", { title: state.eventTitle })}
              </p>
              <div className="flex gap-2">
                <button
                  type="button"
                  onClick={() => setConfirmDelete(false)}
                  className="flex-1 rounded border border-input px-2 py-1 text-xs hover:bg-accent"
                >
                  {tc("cancel")}
                </button>
                <button
                  type="button"
                  disabled={deleteEvent.isPending}
                  onClick={() => {
                    deleteEvent.mutate(state.eventId, {
                      onSuccess: () => { selectEvent(null); handleClose(); },
                    });
                  }}
                  className="flex-1 rounded bg-destructive px-2 py-1 text-xs text-destructive-foreground hover:bg-destructive/80 disabled:opacity-50"
                >
                  {deleteEvent.isPending ? td("deleting") : tc("delete")}
                </button>
              </div>
            </div>
          )}

          {state.type === "slot" && (
            <button
              type="button"
              onClick={() => {
                const d = new Date(state.date);
                d.setHours(state.hour, 0, 0, 0);
                setDate(d);
                openEventForm();
                handleClose();
              }}
              className="flex w-full items-center gap-2.5 px-3 py-1.5 text-sm text-foreground hover:bg-accent"
            >
              <Plus className="size-3.5 shrink-0 text-muted-foreground" />
              <span className="truncate">
                {t("newEventAt", {
                  time: formatTime(
                    `${formatDateISO(state.date)}T${String(state.hour).padStart(2, "0")}:00:00`,
                    timeFormat,
                  ),
                })}
              </span>
            </button>
          )}

          {state.type === "day" && (
            <>
              <button
                type="button"
                onClick={() => {
                  setDate(state.date);
                  openEventForm();
                  handleClose();
                }}
                className="flex w-full items-center gap-2.5 px-3 py-1.5 text-sm text-foreground hover:bg-accent"
              >
                <Plus className="size-3.5 shrink-0 text-muted-foreground" />
                <span className="truncate">
                  {t("newEventOn", { date: formatCalendarDate(state.date, "dayMonth") })}
                </span>
              </button>
              {onAddSticker && (
                <button
                  type="button"
                  onClick={() => onAddSticker(state.date)}
                  className="flex w-full items-center gap-2.5 px-3 py-1.5 text-sm text-foreground hover:bg-accent"
                >
                  <Smile className="size-3.5 shrink-0 text-muted-foreground" />
                  <span className="truncate">{t("addSticker")}</span>
                </button>
              )}
            </>
          )}
          {(state.type === "day" || state.type === "slot") && onOpenDayNote && (
            <button
              type="button"
              onClick={() => {
                onOpenDayNote(state.date);
                handleClose();
              }}
              className="flex w-full items-center gap-2.5 px-3 py-1.5 text-sm text-foreground hover:bg-accent"
              data-testid="context-open-day-note"
            >
              <NotebookPen className="size-3.5 shrink-0 text-muted-foreground" />
              <span className="truncate">{tn("openDayNote")}</span>
            </button>
          )}
        </AnimatedDiv>
      )}
    </AnimatePresence>,
    document.body,
  );
}

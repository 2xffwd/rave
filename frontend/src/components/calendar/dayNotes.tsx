"use client";

import { useMemo } from "react";
import { NotebookPen } from "lucide-react";
import { useNotebookDays, useNotebookEnabled, useShowDayNote } from "@/hooks/useNotebook";
import { useTranslations } from "@/lib/i18n";
import { formatCalendarDate } from "@/lib/i18n/format";
import { cn } from "@/lib/utils";
import { useUiStore } from "@/stores/useUiStore";

/**
 * Open a day's note in Notes, made from the day template when it is not
 * there yet (the day menus' "Open day note"); undefined when Notes is off on
 * this server.
 */
export function useOpenDayNoteAction(): ((date: Date) => void) | undefined {
  const enabled = useNotebookEnabled();
  const show = useShowDayNote();
  return enabled ? (date: Date) => void show(date) : undefined;
}

/**
 * The day notes of the days a calendar page shows (Notes on this server
 * only): which days have one (`YYYY-MM-DD` → note id), and the day menus'
 * action. A swipe neighbour asks for nothing.
 */
export function useCalendarDayNotes(from: string, to: string, background = false) {
  const enabled = useNotebookEnabled();
  const { data } = useNotebookDays(from, to, enabled && !background);
  const notes = useMemo(() => new Map((data ?? []).map((d) => [d.date, d.note_id])), [data]);
  return { notes, open: useOpenDayNoteAction() };
}

/** A day's note, marked on the day: opens it in Notes. */
export function DayNoteMark({ noteId, date, className }: { noteId: string; date: Date; className?: string }) {
  const t = useTranslations("notes");
  const label = t("openDay", { date: formatCalendarDate(date, "full") });
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      onClick={(e) => {
        // Not a click on the day (that selects it, a double-click makes an event).
        e.stopPropagation();
        useUiStore.getState().setNotesPlace(noteId, true);
      }}
      onDoubleClick={(e) => e.stopPropagation()}
      className={cn("flex size-5 items-center justify-center rounded text-muted-foreground transition-colors hover:bg-accent hover:text-foreground", className)}
      data-testid="calendar-day-note"
    >
      <NotebookPen className="size-3" aria-hidden />
    </button>
  );
}

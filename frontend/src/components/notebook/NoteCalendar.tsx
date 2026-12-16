"use client";

import { useMemo, useState } from "react";
import { ChevronLeft, ChevronRight } from "lucide-react";
import { getMonthGrid, resolveWeekStart } from "@/components/calendar/calendarUtils";
import { useCalendarSettings } from "@/hooks/useCalendar";
import { useNotebookDays } from "@/hooks/useNotebook";
import { formatCalendarDate, formatWeekday } from "@/lib/i18n/format";
import { isoDate, monthRange } from "@/lib/notebook";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";

/**
 * A month with its day notes marked: a marked day opens its note. The
 * week starts as in the calendar's settings.
 */
export function NoteCalendar({ selectedId, onOpen }: { selectedId: string | null; onOpen: (id: string) => void }) {
  const t = useTranslations("notes");
  const [month, setMonth] = useState(() => {
    const now = new Date();
    return { year: now.getFullYear(), month: now.getMonth() };
  });
  const { data: settings } = useCalendarSettings();
  const weekStartsOn = resolveWeekStart(settings?.week_starts_on);
  const { from, to } = monthRange(month.year, month.month);
  const { data: days } = useNotebookDays(from, to);
  const notes = useMemo(() => new Map((days ?? []).map((d) => [d.date, d.note_id])), [days]);
  const grid = useMemo(() => getMonthGrid(month.year, month.month, weekStartsOn), [month, weekStartsOn]);
  const today = isoDate(new Date());
  const step = (by: number) =>
    setMonth((m) => {
      const d = new Date(m.year, m.month + by, 1);
      return { year: d.getFullYear(), month: d.getMonth() };
    });
  const label = formatCalendarDate(new Date(month.year, month.month, 1), "monthYear");

  return (
    <div className="px-2 pb-2 text-xs" data-testid="note-calendar">
      <div className="flex items-center justify-between py-1">
        <button type="button" className="rounded p-1 text-muted-foreground hover:bg-accent" aria-label={t("previousMonth")} onClick={() => step(-1)}>
          <ChevronLeft className="size-3.5" />
        </button>
        <span className="font-medium" aria-live="polite">
          {label}
        </span>
        <button type="button" className="rounded p-1 text-muted-foreground hover:bg-accent" aria-label={t("nextMonth")} onClick={() => step(1)}>
          <ChevronRight className="size-3.5" />
        </button>
      </div>
      <div className="grid grid-cols-7 gap-px text-center" role="grid" aria-label={t("dayNotes")}>
        {Array.from({ length: 7 }, (_, i) => (
          <span key={`w${i}`} className="py-0.5 text-[10px] text-muted-foreground" aria-hidden>
            {formatWeekday(weekStartsOn + i, "short").slice(0, 2)}
          </span>
        ))}
        {grid.map((d) => {
          const iso = isoDate(d);
          const noteId = notes.get(iso);
          const inMonth = d.getMonth() === month.month;
          return (
            <button
              key={iso}
              type="button"
              disabled={!noteId}
              onClick={() => noteId && onOpen(noteId)}
              aria-label={noteId ? t("openDay", { date: formatCalendarDate(d, "full") }) : formatCalendarDate(d, "full")}
              aria-current={iso === today ? "date" : undefined}
              className={cn(
                "relative rounded py-1 tabular-nums",
                !inMonth && "text-muted-foreground/50",
                noteId ? "font-semibold text-primary hover:bg-accent" : "cursor-default",
                iso === today && "ring-1 ring-primary",
                noteId && noteId === selectedId && "bg-primary text-primary-foreground hover:bg-primary",
              )}
              data-testid={noteId ? "note-calendar-day" : undefined}
            >
              {d.getDate()}
              {noteId && <span className="absolute bottom-0.5 left-1/2 size-1 -translate-x-1/2 rounded-full bg-current" aria-hidden />}
            </button>
          );
        })}
      </div>
    </div>
  );
}

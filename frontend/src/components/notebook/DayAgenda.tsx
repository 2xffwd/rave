"use client";

import { useMemo } from "react";
import { ListPlus } from "lucide-react";
import { getDayViewRange, getEventColorClasses } from "@/components/calendar/calendarUtils";
import { useCalendarEvents, useCalendarSettings } from "@/hooks/useCalendar";
import { agendaEvents, agendaList, agendaTime, dayStart, insertIntoNote, openEventInCalendar } from "@/lib/dayAgenda";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";

/**
 * A day note's agenda: that day's calendar events, live (fetched and polled
 * like the Calendar's own pages, so a change there shows here), all-day ones
 * first. A click opens the event in the Calendar; Insert agenda puts the list
 * into the note at the cursor. Nothing is shown on a day without events.
 */
export function DayAgenda({ noteId, day, canInsert, className }: { noteId: string; day: string; canInsert: boolean; className?: string }) {
  const t = useTranslations("notes");
  const tc = useTranslations("calendar");
  const tn = useTranslations("nav");
  const range = useMemo(() => getDayViewRange(dayStart(day)), [day]);
  const { data } = useCalendarEvents(range.start, range.end);
  const { data: settings } = useCalendarSettings();
  const timeFormat = settings?.time_format ?? "auto";
  const events = useMemo(() => agendaEvents(data?.events ?? [], day), [data, day]);
  if (events.length === 0) return null;

  const allDay = tc("allDay");
  const untitled = tn("untitledEvent");
  return (
    <section className={cn("px-2 pb-2 text-xs", className)} aria-label={t("agenda")} data-testid="note-agenda">
      <div className="flex items-center justify-between py-1 pl-1">
        <h3 className="font-medium">{t("agenda")}</h3>
        {canInsert && (
          <button
            type="button"
            className="flex items-center gap-1 rounded px-1.5 py-0.5 text-muted-foreground hover:bg-accent hover:text-foreground"
            title={t("insertAgendaHint")}
            onClick={() => insertIntoNote(noteId, agendaList(events, day, timeFormat, { allDay, untitled }))}
            data-testid="note-agenda-insert"
          >
            <ListPlus className="size-3.5" aria-hidden />
            {t("insertAgenda")}
          </button>
        )}
      </div>
      <ul className="flex flex-col gap-px">
        {events.map((ev) => (
          <li key={ev.id}>
            <button
              type="button"
              className="flex w-full items-start gap-2 rounded px-1 py-1 text-left hover:bg-accent"
              onClick={() => openEventInCalendar(ev, day)}
              data-testid="note-agenda-event"
            >
              <span className={cn("mt-1 size-2 shrink-0 rounded-full", getEventColorClasses(ev.color).dot)} aria-hidden />
              <span className="flex min-w-0 flex-1 flex-col">
                <span className="truncate">{ev.title.trim() || untitled}</span>
                <span className="tabular-nums text-muted-foreground">{agendaTime(ev, day, timeFormat, allDay)}</span>
              </span>
            </button>
          </li>
        ))}
      </ul>
    </section>
  );
}

/**
 * Notes' journal agenda: a day note shows that day's calendar events beside
 * it, live (read from the calendar each time, never copied into the note
 * unless asked with Insert agenda), and the Calendar opens a day's note.
 * What is not React lives here: which events belong to a day and in what
 * order, the list Insert agenda puts into the note, and the moves between
 * the two views.
 */
import type { JSONContent } from "@tiptap/react";
import { formatTime } from "@/components/calendar/calendarUtils";
import { goToView } from "@/lib/crossView";
import { useCalendarStore } from "@/stores/useCalendarStore";
import type { CalendarEvent } from "@/types/calendar";

/** A day note's date (`YYYY-MM-DD`) as a local midnight. */
export function dayStart(day: string): Date {
  const [y, m, d] = day.split("-").map(Number);
  return new Date(y, m - 1, d);
}

/**
 * The events on a day (`YYYY-MM-DD`, the user's own calendar day): those
 * that overlap it, all-day ones first, then by start time and title. An event
 * that ends exactly at the day's midnight belongs to the day before.
 */
export function agendaEvents(events: CalendarEvent[], day: string): CalendarEvent[] {
  const from = dayStart(day);
  const to = new Date(from.getFullYear(), from.getMonth(), from.getDate() + 1);
  return events
    .filter((ev) => {
      const start = new Date(ev.start_time);
      const end = new Date(ev.end_time);
      if (isNaN(start.getTime())) return false;
      // A zero-length event (a reminder at a moment) still belongs to its day.
      return start < to && (end > from || start >= from);
    })
    .sort((a, b) => {
      if (a.all_day !== b.all_day) return a.all_day ? -1 : 1;
      const by = new Date(a.start_time).getTime() - new Date(b.start_time).getTime();
      return by || a.title.localeCompare(b.title);
    });
}

/**
 * When an event is on the day, as shown in the agenda: the all-day label, or
 * its start and end ("…" for a side that is on another day).
 */
export function agendaTime(ev: CalendarEvent, day: string, timeFormat: string, allDay: string): string {
  if (ev.all_day) return allDay;
  const from = dayStart(day);
  const to = new Date(from.getFullYear(), from.getMonth(), from.getDate() + 1);
  const start = new Date(ev.start_time);
  const end = new Date(ev.end_time);
  const startText = start < from ? "…" : formatTime(ev.start_time, timeFormat);
  if (end <= start) return startText;
  const endText = end > to ? "…" : formatTime(ev.end_time, timeFormat);
  return `${startText}–${endText}`;
}

/**
 * The day's events as a bullet list for the editor ("09:00–10:00 Standup"),
 * as text nodes, so a title's `*` or `[` stays what it is when it is saved.
 */
export function agendaList(events: CalendarEvent[], day: string, timeFormat: string, labels: { allDay: string; untitled: string }): JSONContent {
  return {
    type: "bulletList",
    content: events.map((ev) => ({
      type: "listItem",
      content: [{ type: "paragraph", content: [{ type: "text", text: `${agendaTime(ev, day, timeFormat, labels.allDay)} ${ev.title.trim() || labels.untitled}` }] }],
    })),
  };
}

/**
 * The event Insert agenda sends to the open note's editor (on `window`;
 * `detail`: the note and what to insert). Only that note's editor takes it,
 * as several notes stay open behind the tabs.
 */
export const NOTE_INSERT_EVENT = "note-insert";

export interface NoteInsertDetail {
  noteId: string;
  content: JSONContent;
}

export function insertIntoNote(noteId: string, content: JSONContent): void {
  window.dispatchEvent(new CustomEvent<NoteInsertDetail>(NOTE_INSERT_EVENT, { detail: { noteId, content } }));
}

/** Open an event in the Calendar (on the day of the note it was picked from), as the nav badge does. */
export function openEventInCalendar(ev: CalendarEvent, day?: string): void {
  const cal = useCalendarStore.getState();
  const start = new Date(ev.start_time);
  // An event that began on an earlier day is shown on the day it was picked on.
  cal.setDate(day && start < dayStart(day) ? dayStart(day) : start);
  cal.selectEvent(ev.id);
  goToView("calendar");
}

/** Show a day (`YYYY-MM-DD`) in the Calendar, in the view it was left in. */
export function openDayInCalendar(day: string): void {
  useCalendarStore.getState().setDate(dayStart(day));
  goToView("calendar");
}

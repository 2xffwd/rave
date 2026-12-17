import { afterEach, describe, expect, it, vi } from "vitest";
import { formatTime } from "@/components/calendar/calendarUtils";
import { agendaEvents, agendaList, agendaTime, insertIntoNote, NOTE_INSERT_EVENT, openDayInCalendar, openEventInCalendar } from "@/lib/dayAgenda";
import { docToNote, noteToDoc } from "@/lib/notebookMarkdown";
import { useCalendarStore } from "@/stores/useCalendarStore";
import { useUiStore } from "@/stores/useUiStore";
import type { CalendarEvent } from "@/types/calendar";

const ev = (id: string, start: string, end: string, extra: Partial<CalendarEvent> = {}): CalendarEvent =>
  ({ id, title: id, start_time: start, end_time: end, all_day: false, color: null, ...extra }) as CalendarEvent;

const DAY = "2026-12-17";

describe("the day's agenda", () => {
  it("keeps the events on the day, all-day ones first, then by start", () => {
    const list = agendaEvents(
      [
        ev("Lunch", "2026-12-17T12:00:00", "2026-12-17T13:00:00"),
        ev("Standup", "2026-12-17T09:00:00", "2026-12-17T09:15:00"),
        ev("Holiday", "2026-12-17T00:00:00", "2026-12-17T23:59:59", { all_day: true }),
        ev("Yesterday", "2026-12-16T09:00:00", "2026-12-16T10:00:00"),
        ev("Ends at midnight", "2026-12-16T22:00:00", "2026-12-17T00:00:00"),
        ev("Overnight", "2026-12-16T22:00:00", "2026-12-17T02:00:00"),
        ev("Reminder", "2026-12-17T08:00:00", "2026-12-17T08:00:00"),
        ev("Tomorrow", "2026-12-18T00:00:00", "2026-12-18T01:00:00"),
      ],
      DAY,
    );
    expect(list.map((e) => e.id)).toEqual(["Holiday", "Overnight", "Reminder", "Standup", "Lunch"]);
  });

  it("shows when each event is on the day", () => {
    const t = (s: string) => formatTime(s, "24h");
    expect(agendaTime(ev("a", "2026-12-17T09:00:00", "2026-12-17T10:30:00"), DAY, "24h", "All day")).toBe(`${t("2026-12-17T09:00:00")}–${t("2026-12-17T10:30:00")}`);
    expect(agendaTime(ev("b", "2026-12-17T00:00:00", "2026-12-17T23:59:59", { all_day: true }), DAY, "24h", "All day")).toBe("All day");
    expect(agendaTime(ev("c", "2026-12-16T22:00:00", "2026-12-17T02:00:00"), DAY, "24h", "All day")).toBe(`…–${t("2026-12-17T02:00:00")}`);
    expect(agendaTime(ev("d", "2026-12-17T22:00:00", "2026-12-18T02:00:00"), DAY, "24h", "All day")).toBe(`${t("2026-12-17T22:00:00")}–…`);
    expect(agendaTime(ev("e", "2026-12-17T08:00:00", "2026-12-17T08:00:00"), DAY, "24h", "All day")).toBe(t("2026-12-17T08:00:00"));
  });

  it("is inserted as a bullet list whose titles stay plain text in the Markdown", () => {
    const list = agendaList(
      [ev("Holiday", "2026-12-17T00:00:00", "2026-12-17T23:59:59", { all_day: true }), ev("x", "2026-12-17T09:00:00", "2026-12-17T10:00:00", { title: "Review *draft* [v2]" }), ev("y", "2026-12-17T11:00:00", "2026-12-17T12:00:00", { title: "  " })],
      DAY,
      "24h",
      { allDay: "All day", untitled: "(No title)" },
    );
    expect(list.type).toBe("bulletList");
    const md = docToNote({ type: "doc", content: [list] });
    const lines = md.trim().split("\n");
    expect(lines).toHaveLength(3);
    expect(lines[0]).toMatch(/^[-*] All day Holiday$/);
    // Read back, the title is the same text (no emphasis, no link).
    const back = noteToDoc(md).content?.[0]?.content?.[1];
    expect(back?.content?.[0]?.content).toEqual([{ type: "text", text: `${formatTime("2026-12-17T09:00:00", "24h")}–${formatTime("2026-12-17T10:00:00", "24h")} Review *draft* [v2]` }]);
    expect(lines[2]).toContain("(No title)");
  });

  it("is sent to the note it was asked for", () => {
    const got = vi.fn();
    const on = (e: Event) => got((e as CustomEvent).detail);
    window.addEventListener(NOTE_INSERT_EVENT, on);
    insertIntoNote("n1", { type: "bulletList" });
    window.removeEventListener(NOTE_INSERT_EVENT, on);
    expect(got).toHaveBeenCalledWith({ noteId: "n1", content: { type: "bulletList" } });
  });
});

describe("from a day note to the Calendar", () => {
  afterEach(() => useCalendarStore.setState({ selectedEvent: null }));

  it("opens an event on its day, and one that began earlier on the note's day", () => {
    useUiStore.getState().setViewMode("notes");
    openEventInCalendar(ev("Standup", "2026-12-17T09:00:00", "2026-12-17T09:15:00"), DAY);
    expect(useUiStore.getState().viewMode).toBe("calendar");
    expect(useCalendarStore.getState().selectedEvent).toBe("Standup");
    expect(useCalendarStore.getState().selectedDate.getHours()).toBe(9);
    openEventInCalendar(ev("Overnight", "2026-12-16T22:00:00", "2026-12-17T02:00:00"), DAY);
    expect(useCalendarStore.getState().selectedDate.getDate()).toBe(17);
  });

  it("shows the note's day", () => {
    useUiStore.getState().setViewMode("notes");
    openDayInCalendar("2026-03-05");
    const d = useCalendarStore.getState().selectedDate;
    expect([d.getFullYear(), d.getMonth(), d.getDate()]).toEqual([2026, 2, 5]);
    expect(useUiStore.getState().viewMode).toBe("calendar");
  });
});

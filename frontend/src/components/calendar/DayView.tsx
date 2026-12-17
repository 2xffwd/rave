"use client";

import { useMemo, useRef, useEffect, useLayoutEffect, useState } from "react";
import { useCalendarStore } from "@/stores/useCalendarStore";
import { useCalendarEvents } from "@/hooks/useCalendar";
import {
  isRecurringEvent,
  getDayViewRange,
  getHours,
  layoutEvents,
  getOverflowGroups,
  isToday,
  formatTime,
  getEventColorClasses,
  isReadOnlyEvent,
  formatDateISO,
} from "./calendarUtils";
import { TaskChip, useTasksByDay } from "./TaskChip";
import { EventListPopover, type EventListPopoverState } from "./EventListPopover";
import { EventChip } from "./EventChip";
import { CalendarContextMenu, type CalendarContextMenuState } from "./CalendarContextMenu";
import { useOpenDayNoteAction } from "./dayNotes";
import { cn } from "@/lib/utils";
import { useTranslations } from "@/lib/i18n";
import type { CalendarEvent } from "@/types/calendar";

type DayViewProps = {
  timeFormat: string;
  /** The date shown (default: the selected date). A swipe neighbour shows its own period. */
  date?: Date;
  /** A swipe neighbour beside the current page: its events are fetched but not polled. */
  background?: boolean;
};

export function DayView({ timeFormat, date, background = false }: DayViewProps) {
  const storeDate = useCalendarStore((s) => s.selectedDate);
  const selectedDate = date ?? storeDate;
  const setDate = useCalendarStore((s) => s.setDate);
  const selectEvent = useCalendarStore((s) => s.selectEvent);
  const openEventForm = useCalendarStore((s) => s.openEventForm);
  const scrollRef = useRef<HTMLDivElement>(null);
  const t = useTranslations("calendar");

  const range = useMemo(
    () => getDayViewRange(selectedDate),
    [selectedDate],
  );
  const { data } = useCalendarEvents(range.start, range.end, { background });
  const openDayNote = useOpenDayNoteAction();
  const dayTasks = useTasksByDay(formatDateISO(selectedDate), formatDateISO(selectedDate), background).get(formatDateISO(selectedDate)) ?? [];
  const events = useMemo(() => data?.events ?? [], [data]);

  const hours = getHours();

  // Scroll to 8am on mount (before paint; the calendar panel may then move
  // it to where the page beside it is scrolled).
  useLayoutEffect(() => {
    if (scrollRef.current) {
      scrollRef.current.scrollTop = 8 * 60;
    }
  }, []);

  const { allDayEvents, timedEvents } = useMemo(() => {
    const allDay: CalendarEvent[] = [];
    const timed: CalendarEvent[] = [];

    for (const event of events) {
      if (event.all_day) {
        allDay.push(event);
      } else {
        timed.push(event);
      }
    }

    return { allDayEvents: allDay, timedEvents: timed };
  }, [events]);

  const handleTimeSlotClick = (hour: number) => {
    const d = new Date(selectedDate);
    d.setHours(hour, 0, 0, 0);
    setDate(d);
    openEventForm();
  };

  const handleEventClick = (e: React.MouseEvent, eventId: string) => {
    e.stopPropagation();
    selectEvent(eventId);
  };

  // Double-click opens the event straight in the editor (read-only Google
  // calendars excepted).
  const openEventFormForEdit = useCalendarStore((s) => s.openEventForm);
  const handleEventDoubleClick = (e: React.MouseEvent, ev: { id: string; source: string }) => {
    e.stopPropagation();
    if (isReadOnlyEvent(ev)) return;
    selectEvent(null);
    openEventFormForEdit(ev.id);
  };

  const DAY_COL_CAP = 5;
  const [overflowPopover, setOverflowPopover] = useState<EventListPopoverState | null>(null);
  const [contextMenu, setContextMenu] = useState<CalendarContextMenuState | null>(null);

  const handleEventContextMenu = (x: number, y: number, ev: CalendarEvent) => {
    // Nothing to change or delete in a read-only calendar.
    if (isReadOnlyEvent(ev)) return;
    setContextMenu({ x, y, type: "event", eventId: ev.id, eventTitle: ev.title, recurring: isRecurringEvent(ev), guestCopy: !!ev.guest_copy });
  };

  const [currentMinutes, setCurrentMinutes] = useState(() => {
    const now = new Date();
    return now.getHours() * 60 + now.getMinutes();
  });
  useEffect(() => {
    const id = setInterval(() => {
      const now = new Date();
      setCurrentMinutes(now.getHours() * 60 + now.getMinutes());
    }, 60_000);
    return () => clearInterval(id);
  }, []);

  const showIndicator = isToday(selectedDate);

  return (
    <div className="flex flex-1 flex-col overflow-hidden">
      {/* All-day events */}
      {(allDayEvents.length > 0 || dayTasks.length > 0) && (
        <div className="flex border-b border-border">
          <div className="w-[60px] shrink-0 border-r border-border px-1 py-1 text-[10px] text-muted-foreground">
            {t("allDay")}
          </div>
          <div className="flex-1 p-1 space-y-0.5">
            {dayTasks.map((task) => (
              <TaskChip key={task.id} task={task} size="md" timeFormat={timeFormat} />
            ))}
            {allDayEvents.map((ev) => {
              const colors = getEventColorClasses(ev.color);
              return (
                <button
                  key={ev.id}
                  type="button"
                  onClick={(e) => handleEventClick(e, ev.id)}
                      onDoubleClick={(e) => handleEventDoubleClick(e, ev)}
                  className={cn(
                    "block w-full truncate rounded px-2 py-1 text-left text-xs",
                    colors.bg,
                    colors.text,
                  )}
                >
                  {ev.title}
                </button>
              );
            })}
          </div>
        </div>
      )}

      {/* Time grid */}
      <div ref={scrollRef} data-calendar-scroll className="flex-1 overflow-y-auto">
        <div className="relative flex">
          {/* Time labels */}
          <div className="w-[60px] shrink-0 border-r border-border">
            {hours.map((hour) => (
              <div
                key={hour}
                className="relative h-[60px] border-b border-border pr-2 text-right"
              >
                <span className="absolute -top-2 right-2 text-[10px] text-muted-foreground">
                  {formatTime(
                    `2025-01-01T${String(hour).padStart(2, "0")}:00:00`,
                    timeFormat,
                  )}
                </span>
              </div>
            ))}
          </div>

          {/* Event area */}
          <div className="relative flex-1">
            {/* Hour slots */}
            {hours.map((hour) => (
              <div
                key={hour}
                onClick={() => handleTimeSlotClick(hour)}
                onContextMenu={(e) => { e.preventDefault(); setContextMenu({ x: e.clientX, y: e.clientY, type: "slot", date: selectedDate, hour }); }}
                className="h-[60px] cursor-pointer border-b border-border transition-colors hover:bg-accent/30"
              />
            ))}

            {/* Current time indicator */}
            {showIndicator && (
              <div
                className="pointer-events-none absolute left-0 right-0 z-10 border-t-2 border-red-500"
                style={{ top: `${currentMinutes}px` }}
              >
                <div className="absolute -left-1 -top-1.5 size-3 rounded-full bg-red-500" />
              </div>
            )}

            {/* Events */}
            {(() => {
              const laid = layoutEvents(timedEvents, selectedDate);
              const overflowGroups = getOverflowGroups(laid, DAY_COL_CAP);
              return (
                <>
                  {laid.filter((ev) => ev.column < DAY_COL_CAP).map((event) => {
                    const colors = getEventColorClasses(event.color);
                    const effectiveCols = Math.min(event.totalColumns, DAY_COL_CAP);
                    const colWidth = 100 / effectiveCols;
                    return (
                      <EventChip
                        key={event.id}
                        event={event}
                        onClick={(e) => handleEventClick(e, event.id)}
                      onDoubleClick={(e) => handleEventDoubleClick(e, event)}
                        onContextMenu={handleEventContextMenu}
                        className={cn(
                          "absolute overflow-hidden rounded px-2 py-1 text-left text-xs leading-tight",
                          colors.bg,
                          colors.text,
                        )}
                        style={{
                          top: `${event.top}px`,
                          height: `${event.height}px`,
                          left: `calc(${event.column * colWidth}% + 2px)`,
                          right: `calc(${(effectiveCols - event.column - 1) * colWidth}% + 2px)`,
                        }}
                        title={event.title}
                      >
                        <div className="truncate font-medium">{event.title}</div>
                        <div className="opacity-80">
                          {formatTime(event.start_time, timeFormat)} –{" "}
                          {formatTime(event.end_time, timeFormat)}
                        </div>
                        {event.location && (
                          <div className="mt-0.5 truncate opacity-70">{event.location}</div>
                        )}
                      </EventChip>
                    );
                  })}
                  {overflowGroups.map((group, i) => (
                    <button
                      key={`overflow-${i}`}
                      type="button"
                      onClick={(e) => {
                        e.stopPropagation();
                        setOverflowPopover({
                          anchor: e.currentTarget.getBoundingClientRect(),
                          events: group.all as unknown as CalendarEvent[],
                          title: t("eventCount", { count: group.all.length }),
                        });
                      }}
                      className="absolute right-1 z-10 rounded bg-muted px-1.5 py-0.5 text-[10px] font-medium text-muted-foreground hover:bg-accent hover:text-foreground"
                      style={{ top: `${group.top}px` }}
                    >
                      +{group.hidden.length}
                    </button>
                  ))}
                </>
              );
            })()}
          </div>
        </div>
      </div>

      <EventListPopover
        state={overflowPopover}
        onClose={() => setOverflowPopover(null)}
        timeFormat={timeFormat}
        onEventContextMenu={handleEventContextMenu}
      />
      <CalendarContextMenu
        state={contextMenu}
        onClose={() => setContextMenu(null)}
        timeFormat={timeFormat}
        onOpenDayNote={openDayNote}
      />
    </div>
  );
}

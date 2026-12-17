"use client";

import { useMemo, useState } from "react";
import { useCalendarStore } from "@/stores/useCalendarStore";
import { useCalendarEvents } from "@/hooks/useCalendar";
import {
  isRecurringEvent,
  getMonthGrid,
  getDayNames,
  getMonthViewRange,
  isSameDay,
  isToday,
  getEventColorClasses,
  formatTime,
  formatDateISO,
  isoWeek,
  isReadOnlyEvent,
} from "./calendarUtils";
import { EventListPopover, type EventListPopoverState } from "./EventListPopover";
import { FEATURES } from "@/lib/features";
import { useCalendarStickers, usePutSticker, useDeleteSticker } from "@/hooks/useCalendarStickers";
import { StickerCell } from "./StickerCell";
import { StickerPicker } from "./StickerPicker";
import type { StickerDef } from "@/types/sticker";
import { EventChip } from "./EventChip";
import { TaskChip, useTasksByDay } from "./TaskChip";
import { CalendarContextMenu, type CalendarContextMenuState } from "./CalendarContextMenu";
import { DayNoteMark, useCalendarDayNotes } from "./dayNotes";
import { cn } from "@/lib/utils";
import { useTranslations } from "@/lib/i18n";
import { formatCalendarDate } from "@/lib/i18n/format";
import { useIsMobile } from "@/hooks/useIsMobile";
import type { CalendarEvent } from "@/types/calendar";

type MonthViewProps = {
  weekStartsOn: number;
  /** Show the ISO week number in each row (top right of its first day). */
  showWeekNumbers?: boolean;
  timeFormat: string;
  /** Sticker catalog - only passed when FEATURES.stickers is true. */
  stickerCatalog?: StickerDef[];
  /** The date shown (default: the selected date). A swipe neighbour shows its own period. */
  date?: Date;
  /** A swipe neighbour beside the current page: its events are fetched but not polled. */
  background?: boolean;
};

export function MonthView({ weekStartsOn, showWeekNumbers = false, timeFormat, stickerCatalog = [], date, background = false }: MonthViewProps) {
  // Phones show two events per day so six weeks fit on the screen.
  const maxChips = useIsMobile() ? 2 : 3;
  const t = useTranslations("calendar");
  const storeDate = useCalendarStore((s) => s.selectedDate);
  const selectedDate = date ?? storeDate;
  const setDate = useCalendarStore((s) => s.setDate);
  const setViewMode = useCalendarStore((s) => s.setViewMode);
  const selectEvent = useCalendarStore((s) => s.selectEvent);
  const openEventForm = useCalendarStore((s) => s.openEventForm);

  const year = selectedDate.getFullYear();
  const month = selectedDate.getMonth();

  const range = useMemo(
    () => getMonthViewRange(year, month, weekStartsOn),
    [year, month, weekStartsOn],
  );
  const { data } = useCalendarEvents(range.start, range.end, { background });
  const events = useMemo(() => data?.events ?? [], [data]);

  const fromDate = useMemo(() => range.start.slice(0, 10), [range.start]);
  const toDate = useMemo(() => range.end.slice(0, 10), [range.end]);
  const { data: stickersByDate } = useCalendarStickers(
    FEATURES.stickers ? fromDate : "",
    FEATURES.stickers ? toDate : "",
  );
  const tasksByDay = useTasksByDay(fromDate, toDate, background);
  const dayNotes = useCalendarDayNotes(fromDate, toDate, background);
  const putSticker = usePutSticker();
  const deleteSticker = useDeleteSticker();
  const [stickerPickerDate, setStickerPickerDate] = useState<Date | null>(null);

  const days = useMemo(
    () => getMonthGrid(year, month, weekStartsOn),
    [year, month, weekStartsOn],
  );
  // Not memoized: the names follow the language.
  const dayNames = getDayNames(weekStartsOn);

  const eventsByDay = useMemo(() => {
    const map = new Map<string, CalendarEvent[]>();
    for (const event of events) {
      const start = new Date(event.start_time);
      const end = new Date(event.end_time);

      // For multi-day / all-day events, add to each day they span
      const current = new Date(start);
      if (event.all_day) {
        current.setHours(0, 0, 0, 0);
      }
      const endDate = new Date(end);
      while (current <= endDate) {
        const key = `${current.getFullYear()}-${current.getMonth()}-${current.getDate()}`;
        if (!map.has(key)) map.set(key, []);
        map.get(key)!.push(event);
        current.setDate(current.getDate() + 1);
        current.setHours(0, 0, 0, 0);
      }
    }
    return map;
  }, [events]);

  const handleDayClick = (day: Date) => {
    setDate(day);
  };

  const handleDayDoubleClick = (day: Date) => {
    setDate(day);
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

  const handleDayLabelClick = (e: React.MouseEvent, day: Date) => {
    e.stopPropagation();
    setDate(day);
    setViewMode("day");
  };

  const [overflowPopover, setOverflowPopover] = useState<EventListPopoverState | null>(null);
  const [contextMenu, setContextMenu] = useState<CalendarContextMenuState | null>(null);

  const handleEventContextMenu = (x: number, y: number, ev: CalendarEvent) => {
    // Nothing to change or delete in a read-only calendar.
    if (isReadOnlyEvent(ev)) return;
    setContextMenu({ x, y, type: "event", eventId: ev.id, eventTitle: ev.title, recurring: isRecurringEvent(ev), guestCopy: !!ev.guest_copy });
  };

  return (
    <div className="flex flex-1 flex-col overflow-auto overscroll-contain">
      {/* Day headers */}
      <div className="grid grid-cols-7 border-b border-border">
        {dayNames.map((name) => (
          <div
            key={name}
            className="px-2 py-1.5 text-center text-xs font-medium text-muted-foreground"
          >
            {name}
          </div>
        ))}
      </div>

      {/* Day grid */}
      <div className="grid flex-1 grid-cols-7 grid-rows-6">
        {days.map((day, idx) => {
          const dayKey = `${day.getFullYear()}-${day.getMonth()}-${day.getDate()}`;
          const dayEvents = eventsByDay.get(dayKey) ?? [];
          const dayTasks = tasksByDay.get(formatDateISO(day)) ?? [];
          const dayNoteId = dayNotes.notes.get(formatDateISO(day));
          const isCurrentMonth = day.getMonth() === month;
          const isSelected = isSameDay(day, selectedDate);
          const isTodayDate = isToday(day);

          return (
            <div
              key={idx}
              onClick={() => handleDayClick(day)}
              onDoubleClick={() => handleDayDoubleClick(day)}
              onContextMenu={(e) => {
                e.preventDefault();
                setContextMenu({ x: e.clientX, y: e.clientY, type: "day", date: day });
              }}
              className={cn(
                "relative min-h-0 cursor-pointer border-b border-r border-border p-1 transition-colors hover:bg-accent/50",
                !isCurrentMonth && "bg-muted/30",
                isSelected && "bg-accent",
              )}
            >
              <div className="mb-0.5 flex items-center gap-0.5">
                <button
                  type="button"
                  onClick={(e) => handleDayLabelClick(e, day)}
                  className={cn(
                    "flex size-6 items-center justify-center rounded-full text-xs transition-colors hover:bg-primary hover:text-primary-foreground",
                    isTodayDate && "bg-primary text-primary-foreground font-bold",
                    !isCurrentMonth && "text-muted-foreground/50",
                    isTodayDate && !isCurrentMonth && 'text-black/50 bg-primary/50'
                  )}
                >
                  {day.getDate()}
                </button>
                {dayNoteId && <DayNoteMark noteId={dayNoteId} date={day} />}
              </div>
              {showWeekNumbers && idx % 7 === 0 && (
                <span
                  className="pointer-events-none absolute right-1 top-1.5 text-[10px] font-medium text-muted-foreground"
                  title={t("weekNumberTitle", { week: isoWeek(day) })}
                >
                  {t("weekNumber", { week: isoWeek(day) })}
                </span>
              )}
              {FEATURES.stickers && stickersByDate?.get(formatDateISO(day)) && (
                <StickerCell
                  stickerId={stickersByDate.get(formatDateISO(day))!.sticker_id}
                  catalog={stickerCatalog}
                  faded={!isCurrentMonth}
                />
              )}

              {/* Event chips (tasks due that day first, with a checkbox) */}
              <div className="space-y-0.5 overflow-hidden">
                {dayTasks.slice(0, maxChips).map((task) => (
                  <TaskChip key={task.id} task={task} timeFormat={timeFormat} />
                ))}
                {dayTasks.length > maxChips && (
                  <p className="text-[10px] text-muted-foreground">{t("moreTasks", { count: dayTasks.length - maxChips })}</p>
                )}
                {dayEvents.slice(0, maxChips).map((event) => {
                  const colors = getEventColorClasses(event.color);
                  return (
                    <EventChip
                      key={event.id}
                      event={event}
                      onClick={(e) => handleEventClick(e, event.id)}
                      onDoubleClick={(e) => handleEventDoubleClick(e, event)}
                      onContextMenu={handleEventContextMenu}
                      className={cn(
                        "block w-full truncate rounded px-1 py-0.5 text-left text-[10px] leading-tight",
                        colors.bg,
                        colors.text,
                      )}
                      title={event.title}
                    >
                      {!event.all_day && (
                        <span className="mr-0.5 opacity-80">
                          {formatTime(event.start_time, timeFormat)}
                        </span>
                      )}
                      {event.title}
                    </EventChip>
                  );
                })}
                {dayEvents.length > maxChips && (
                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      setOverflowPopover({
                        anchor: e.currentTarget.getBoundingClientRect(),
                        events: dayEvents,
                        title: formatCalendarDate(day, "weekdayDayMonthLong"),
                      });
                    }}
                    className="text-[10px] text-muted-foreground hover:text-foreground"
                  >
                    {t("moreEvents", { count: dayEvents.length - maxChips })}
                  </button>
                )}
              </div>
            </div>
          );
        })}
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
        onAddSticker={
          FEATURES.stickers
            ? (date) => { setStickerPickerDate(date); setContextMenu(null); }
            : undefined
        }
        onOpenDayNote={dayNotes.open}
      />
      {FEATURES.stickers && (
        <StickerPicker
          open={stickerPickerDate !== null}
          date={stickerPickerDate}
          currentStickerId={
            stickerPickerDate
              ? (stickersByDate?.get(formatDateISO(stickerPickerDate))?.sticker_id ?? null)
              : null
          }
          catalog={stickerCatalog}
          onSelect={(id) => {
            if (stickerPickerDate) {
              putSticker.mutate({ date: formatDateISO(stickerPickerDate), sticker_id: id });
            }
          }}
          onRemove={() => {
            if (stickerPickerDate) {
              deleteSticker.mutate(formatDateISO(stickerPickerDate));
            }
          }}
          onClose={() => setStickerPickerDate(null)}
        />
      )}
    </div>
  );
}

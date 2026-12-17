import { fireEvent, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import { renderWithIntl, setTestLocale } from "@/test/intl";

vi.mock("framer-motion", () => ({
  AnimatePresence: ({ children }: { children: ReactNode }) => <>{children}</>,
}));

vi.mock("@/lib/motion/AnimatedDiv", () => ({
  AnimatedDiv: ({ children, ...props }: React.HTMLAttributes<HTMLDivElement> & Record<string, unknown>) => {
    // eslint-disable-next-line @typescript-eslint/no-unused-vars
    const { variants, initial, animate, exit, ...rest } = props;
    return <div {...(rest as React.HTMLAttributes<HTMLDivElement>)}>{children}</div>;
  },
}));

const env = vi.hoisted(() => ({ mobile: false }));
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => env.mobile }));

const store = vi.hoisted(() => ({
  selectedDate: new Date(2026, 11, 4, 12),
  viewMode: "month" as "month" | "week" | "day",
  showEventForm: true,
  editingEventId: null as string | null,
  setViewMode: () => {},
  setDate: () => {},
  selectEvent: () => {},
  openEventForm: () => {},
  closeEventForm: () => {},
}));
vi.mock("@/stores/useCalendarStore", () => ({
  useCalendarStore: (selector: (s: typeof store) => unknown) => selector(store),
}));
vi.mock("@/stores/useUiStore", () => ({
  useUiStore: (selector: (s: { effectiveAnimationMode: string }) => unknown) => selector({ effectiveAnimationMode: "off" }),
}));
vi.mock("@/hooks/useGraphCalendars", () => ({ useGraphCalendars: () => ({ data: undefined }), graphOrigin: () => null }));
vi.mock("@/hooks/useTasks", () => ({ useTasks: () => ({ data: undefined }), useUpdateTask: () => ({ mutate: vi.fn() }) }));
vi.mock("@/hooks/useCalDavAccounts", () => ({ useCalDavAccounts: () => ({ data: undefined }) }));
vi.mock("@/hooks/useCalendar", () => ({
  useCalendarEvents: () => ({ data: { events: [] } }),
  useGoogleCalendars: () => ({ data: undefined }),
  useCalendarEvent: () => ({ data: null }),
  useCreateEvent: () => ({ isPending: false, mutate: vi.fn() }),
  useUpdateEvent: () => ({ isPending: false, mutate: vi.fn() }),
  useDeleteEvent: () => ({ isPending: false, mutate: vi.fn() }),
}));
vi.mock("@/hooks/useCalendarStickers", () => ({
  useCalendarStickers: () => ({ data: undefined }),
  usePutSticker: () => ({ mutate: vi.fn() }),
  useDeleteSticker: () => ({ mutate: vi.fn() }),
}));
vi.mock("../dayNotes", () => ({
  useCalendarDayNotes: () => ({ notes: new Map(), open: undefined }),
  useOpenDayNoteAction: () => undefined,
  DayNoteMark: () => null,
}));
vi.mock("@/hooks/useFloatingWindow", () => ({
  useFloatingWindow: () => ({
    attachWindow: () => {},
    style: {},
    resizeHandle: null,
    dragProps: { onPointerDown: undefined, onDoubleClick: undefined, style: undefined },
  }),
}));

import { CalendarHeader } from "../CalendarHeader";
import { MonthView } from "../MonthView";
import { WeekView } from "../WeekView";
import { EventForm } from "../EventForm";
import { formatThreeDayRange, getDayNames } from "../calendarUtils";

const noop = () => {};

beforeEach(() => {
  env.mobile = false;
  store.viewMode = "month";
  store.selectedDate = new Date(2026, 11, 4, 12);
});

describe("calendar header in Swedish", () => {
  it("names the views, today and the month", () => {
    renderWithIntl(<CalendarHeader onPrev={noop} onNext={noop} onToday={noop} />, { locale: "sv" });
    expect(screen.getByText("Kalender")).toBeTruthy();
    expect(screen.getByText("Idag")).toBeTruthy();
    expect(screen.getByText("Månad")).toBeTruthy();
    expect(screen.getByText("Vecka")).toBeTruthy();
    expect(screen.getByText("Dag")).toBeTruthy();
    expect(screen.getByText("December 2026")).toBeTruthy();
    expect(screen.getByLabelText("Ny händelse")).toBeTruthy();
    expect(screen.getByLabelText("Föregående")).toBeTruthy();
  });

  it("writes the day with a capital, and three days as a range", () => {
    store.viewMode = "day";
    renderWithIntl(<CalendarHeader onPrev={noop} onNext={noop} onToday={noop} />, { locale: "sv" });
    expect(screen.getByText("Fredag 4 december 2026")).toBeTruthy();

    setTestLocale("sv");
    expect(formatThreeDayRange(new Date(2026, 11, 4))).toBe("4–6 dec.");
    expect(formatThreeDayRange(new Date(2026, 11, 30))).toBe("30 dec. 2026–1 jan. 2027");
  });

  it("has a today button with today's date (shown on phones in place of the header +)", () => {
    const onToday = vi.fn();
    renderWithIntl(<CalendarHeader onPrev={noop} onNext={noop} onToday={onToday} />, { locale: "sv" });
    const leaf = screen.getByTitle("Idag");
    expect(leaf.textContent).toBe(String(new Date().getDate()));
    expect(leaf.className).toContain("md:hidden");
    fireEvent.click(leaf);
    expect(onToday).toHaveBeenCalledOnce();
    const add = screen.getByLabelText("Ny händelse").className.split(" ");
    expect(add).toContain("hidden");
    expect(add).toContain("md:inline-flex");
  });

  it("is still English in English", () => {
    renderWithIntl(<CalendarHeader onPrev={noop} onNext={noop} onToday={noop} />, { locale: "en" });
    expect(screen.getByText("Today")).toBeTruthy();
    expect(screen.getByText("Month")).toBeTruthy();
    expect(screen.getByText("December 2026")).toBeTruthy();
  });
});

describe("week labels and weekday names in Swedish", () => {
  it("month view: weekdays from Monday, week numbers as v. 49", () => {
    renderWithIntl(<MonthView weekStartsOn={1} showWeekNumbers timeFormat="auto" />, { locale: "sv" });
    expect(getDayNames(1)).toEqual(["Mån", "Tis", "Ons", "Tors", "Fre", "Lör", "Sön"]);
    expect(screen.getByText("Mån")).toBeTruthy();
    // 30 Nov 2026 starts the first row of December: ISO week 49.
    const label = screen.getByText("v. 49");
    expect(label.getAttribute("title")).toBe("Vecka 49");
  });

  it("week view: v. 49 and 24-hour times", () => {
    renderWithIntl(<WeekView weekStartsOn={1} showWeekNumbers timeFormat="auto" />, { locale: "sv" });
    expect(screen.getByText("v. 49")).toBeTruthy();
    expect(screen.getByText("13:00")).toBeTruthy();
    expect(screen.queryByText(/PM/)).toBeNull();
  });

  it("English keeps w49", () => {
    renderWithIntl(<WeekView weekStartsOn={1} showWeekNumbers timeFormat="auto" />, { locale: "en" });
    expect(screen.getByText("w49")).toBeTruthy();
    expect(screen.getByText("1:00 PM")).toBeTruthy();
  });
});

describe("event form in Swedish", () => {
  it("labels the fields and buttons", () => {
    renderWithIntl(<EventForm />, { locale: "sv" });
    expect(screen.getByText("Ny händelse")).toBeTruthy();
    expect(screen.getByPlaceholderText("Lägg till titel")).toBeTruthy();
    expect(screen.getByText("Heldag")).toBeTruthy();
    expect(screen.getByText("Start")).toBeTruthy();
    expect(screen.getByText("Slut")).toBeTruthy();
    expect(screen.getByTitle("Blå")).toBeTruthy();
    expect(screen.getByText("Lägg till plats")).toBeTruthy();
    expect(screen.getByText("Lägg till beskrivning")).toBeTruthy();
    expect(screen.getByText("Lägg till deltagare")).toBeTruthy();
    expect(screen.getByText("Avbryt")).toBeTruthy();
    expect(screen.getByText("Spara")).toBeTruthy();
  });

  it("shows a field with its label, remove button and reminder times", () => {
    renderWithIntl(<EventForm />, { locale: "sv" });
    fireEvent.click(screen.getByText("Lägg till plats"));
    expect(screen.getByText("Plats")).toBeTruthy();
    expect(screen.getByLabelText("Ta bort plats")).toBeTruthy();

    fireEvent.click(screen.getByText("Lägg till påminnelse"));
    expect(screen.getByText("Påminnelse")).toBeTruthy();
    const options = Array.from(document.querySelectorAll("#event-reminder option")).map((o) => o.textContent);
    expect(options).toEqual(["Ingen", "5 minuter före", "15 minuter före", "30 minuter före", "1 timme före", "1 dag före"]);
  });
});

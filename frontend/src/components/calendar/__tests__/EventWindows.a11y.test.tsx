import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useState } from "react";
import { renderWithIntl } from "@/test/intl";
import { closesOnEscape, expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";
import type { CalendarEvent } from "@/types/calendar";

const h = vi.hoisted(() => ({
  mobile: false,
  event: null as unknown,
  calendar: {
    selectedEvent: null as string | null,
    showEventForm: false,
    editingEventId: null as string | null,
    selectedDate: new Date("2027-03-03T09:00:00Z"),
  },
  listeners: new Set<() => void>(),
}));

vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => h.mobile }));
vi.mock("@/hooks/useCalendarSubscriptions", () => ({ useCalendarSubscriptions: () => ({ data: undefined }) }));
vi.mock("@/hooks/useCalDavAccounts", () => ({ useCalDavAccounts: () => ({ data: undefined }), caldavOrigin: () => null }));
vi.mock("@/hooks/useGraphCalendars", () => ({ useGraphCalendars: () => ({ data: undefined }), graphOrigin: () => null }));
vi.mock("@/hooks/useCalendar", () => ({
  useCalendarEvent: (id: string | null) => ({ data: id ? h.event : null }),
  useDeleteEvent: () => ({ isPending: false, mutate: vi.fn() }),
  useRespondEvent: () => ({ isPending: false, mutate: vi.fn() }),
  useGoogleCalendars: () => ({ data: undefined }),
  useCreateEvent: () => ({ isPending: false, mutate: vi.fn() }),
  useUpdateEvent: () => ({ isPending: false, mutate: vi.fn() }),
}));
// A tiny calendar store the components and the test share.
vi.mock("@/stores/useCalendarStore", async () => {
  const { useSyncExternalStore } = await import("react");
  const set = (patch: Partial<typeof h.calendar>) => {
    Object.assign(h.calendar, patch);
    h.calendar = { ...h.calendar };
    h.listeners.forEach((l) => l());
  };
  const actions = {
    selectEvent: (id: string | null) => set({ selectedEvent: id }),
    openEventForm: (id?: string) => set({ showEventForm: true, editingEventId: id ?? null }),
    closeEventForm: () => set({ showEventForm: false, editingEventId: null }),
  };
  return {
    useCalendarStore: (selector: (s: Record<string, unknown>) => unknown) => {
      const snap = useSyncExternalStore(
        (l) => {
          h.listeners.add(l);
          return () => h.listeners.delete(l);
        },
        () => h.calendar,
      );
      return selector({ ...snap, ...actions });
    },
  };
});

import { EventDetail } from "../EventDetail";
import { EventForm } from "../EventForm";
import { useCalendarStore } from "@/stores/useCalendarStore";

const meeting: CalendarEvent = {
  id: "ev1",
  title: "Planning",
  description: "",
  location: "Room 1",
  start_time: "2027-03-03T12:00:00Z",
  end_time: "2027-03-03T13:00:00Z",
  all_day: false,
  recurrence_rule: null,
  attendees: "[]",
  organizer: null,
  status: "confirmed",
  source: "manual",
  source_uid: null,
  meeting_url: null,
  color: "blue",
  reminder_minutes: null,
  created_at: "",
  updated_at: "",
  guest_copy: false,
  my_response: null,
} as unknown as CalendarEvent;

/** The calendar's event chip: opens the event (or a new one) as the app does. */
function Calendar() {
  const selectEvent = useCalendarStore((s) => s.selectEvent) as (id: string | null) => void;
  const openEventForm = useCalendarStore((s) => s.openEventForm) as (id?: string) => void;
  const [, rerender] = useState(0);
  return (
    <QueryClientProvider client={new QueryClient()}>
      <button type="button" onClick={() => selectEvent("ev1")}>
        Planning chip
      </button>
      <button type="button" onClick={() => openEventForm()}>
        New event
      </button>
      <button type="button" onClick={() => rerender((n) => n + 1)}>
        Elsewhere
      </button>
      <EventDetail timeFormat="24h" />
      <EventForm />
    </QueryClientProvider>
  );
}

async function click(name: string): Promise<HTMLElement> {
  const opener = screen.getByRole("button", { name });
  act(() => opener.focus());
  await act(async () => {
    fireEvent.click(opener);
  });
  return opener;
}

beforeEach(() => {
  h.event = meeting;
  h.calendar = { selectedEvent: null, showEventForm: false, editingEventId: null, selectedDate: new Date("2027-03-03T09:00:00Z") };
});
afterEach(() => {
  h.mobile = false;
});

describe("the event view and form on the desktop: movable windows, not modal", () => {
  it("the event view is a dialog named by the event, without aria-modal; focus moves in and back, Escape closes it", async () => {
    renderWithIntl(<Calendar />);
    const opener = await click("Planning chip");
    const dialog = await screen.findByRole("dialog", { name: "Planning" });
    expect(dialog.getAttribute("aria-modal")).toBeNull();
    await waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));
    await expectNoAxeViolations(dialog);
    // Not modal: the calendar behind keeps focus when it is given it.
    const elsewhere = screen.getByRole("button", { name: "Elsewhere" });
    act(() => elsewhere.focus());
    expect(document.activeElement).toBe(elsewhere);
    act(() => dialog.focus());
    await closesOnEscape(dialog, opener);
    expect(h.calendar.selectedEvent).toBeNull();
  });

  it("Escape closes the delete question first, then the event", async () => {
    renderWithIntl(<Calendar />);
    await click("Planning chip");
    const dialog = await screen.findByRole("dialog", { name: "Planning" });
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    expect(screen.getByText("Delete this event?")).toBeTruthy();
    await act(async () => {
      fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    });
    await waitFor(() => expect(screen.queryByText("Delete this event?")).toBeNull());
    expect(dialog.isConnected).toBe(true);
    await act(async () => {
      fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    });
    await waitFor(() => expect(dialog.isConnected).toBe(false));
  });

  it("the new event form is a named dialog that starts in the title; Escape closes it", async () => {
    renderWithIntl(<Calendar />);
    const opener = await click("New event");
    const dialog = await screen.findByRole("dialog", { name: "New event" });
    expect(dialog.getAttribute("aria-modal")).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("textbox", { name: "Event title" })));
    await expectNoAxeViolations(dialog);
    await closesOnEscape(dialog, opener);
    expect(h.calendar.showEventForm).toBe(false);
  });
});

describe("the event view and form on a phone: the shared modal Dialog", () => {
  it("the event view traps focus, is axe-clean and closes on Escape", async () => {
    h.mobile = true;
    renderWithIntl(<Calendar />);
    const opener = await click("Planning chip");
    const dialog = await screen.findByRole("dialog", { name: "Planning" });
    await waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));
    expectModalDialog(dialog, { name: "Planning" });
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    await closesOnEscape(dialog, opener);
  });

  it("the form traps focus, starts in the title and closes on Escape", async () => {
    h.mobile = true;
    renderWithIntl(<Calendar />);
    const opener = await click("New event");
    const dialog = await screen.findByRole("dialog", { name: "New event" });
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("textbox", { name: "Event title" })));
    expectModalDialog(dialog, { name: "New event" });
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    await closesOnEscape(dialog, opener);
  });
});

import { act, fireEvent, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createElement, type ReactElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { useUiStore } from "@/stores/useUiStore";
import { useCalendarStore } from "@/stores/useCalendarStore";
import type { CalendarEvent } from "@/types/calendar";

/** The Calendar icon's dot: a meeting in progress or starting soon, its label and menu. */

const cal = vi.hoisted(() => ({ events: [] as unknown[] }));
vi.mock("@/hooks/useCalendar", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useCalendar")>()),
  useCalendarEvents: () => ({ data: { events: cal.events } }),
  useCalendarSettings: () => ({ data: { time_format: "24h" } }),
}));
vi.mock("@/hooks/useNavBadges", () => ({ useMailUnread: () => 0, useMarkAllMailRead: () => ({ mutate: vi.fn(), isPending: false }), useOpenOldestUnread: () => async () => false }));
vi.mock("@/hooks/useDisplayPreferences", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useDisplayPreferences")>()),
  useDisplayPreferences: () => ({ data: { mobile_nav_tabs: '["calendar"]', mobile_compose: "fab" } }),
  useUpdateDisplayPreferences: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/hooks/useChatBadge", () => ({ useChatUnread: () => 0, useMarkAllChatsRead: () => ({ mutate: vi.fn(), isPending: false }), useOpenNextUnreadChat: () => () => false, showChatList: vi.fn() }));
vi.mock("@/hooks/useMobileNav", () => ({ useMobileNav: () => ({ navigateTo: vi.fn() }) }));
vi.mock("@/hooks/useChat", () => ({ useChatConnected: () => false }));

import { NavRail } from "../NavRail";
import { BottomTabBar } from "../BottomTabBar";

const withQuery = (ui: ReactElement) => createElement(QueryClientProvider, { client: new QueryClient() }, ui);
const at = (h: number, m = 0) => new Date(2026, 11, 10, h, m).toISOString();
const ev = (id: string, title: string, start: string, end: string, extra: Partial<CalendarEvent> = {}) =>
  ({ id, title, start_time: start, end_time: end, all_day: false, status: "confirmed", meeting_url: null, ...extra }) as CalendarEvent;

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["Date"] });
  vi.setSystemTime(new Date(2026, 11, 10, 14, 0));
  act(() => useUiStore.setState({ viewMode: "mail" }));
});
afterEach(() => vi.useRealTimers());

describe("Calendar icon", () => {
  it("has no dot with nothing on", () => {
    cal.events = [ev("a", "Later", at(16), at(17))];
    renderWithIntl(withQuery(<NavRail />));
    const button = screen.getByRole("button", { name: "Calendar" });
    expect(button.querySelector("[data-calendar-dot]")).toBeNull();
  });

  it("a meeting in progress: a filled dot, and the label says until when (Swedish), +1 for another", () => {
    cal.events = [ev("a", "Standup", at(13, 45), at(14, 30)), ev("b", "Lunch", at(14, 10), at(15))];
    renderWithIntl(withQuery(<NavRail />), { locale: "sv" });
    const button = screen.getByRole("button", { name: "Kalender – Pågår: Standup (till 14:30) +1" });
    expect(button.querySelector("[data-calendar-dot]")?.getAttribute("data-calendar-dot")).toBe("now");
  });

  it("one starting soon: a ring, also on the phone's tab", () => {
    cal.events = [ev("a", "Review", at(14, 10), at(15))];
    renderWithIntl(withQuery(<BottomTabBar />));
    const tab = screen.getByRole("button", { name: "Calendar – Starts 14:10: Review" });
    expect(tab.querySelector("[data-calendar-dot]")?.getAttribute("data-calendar-dot")).toBe("soon");
  });

  it("its menu opens the meeting in the calendar, and offers the meeting link", () => {
    const open = vi.spyOn(window, "open").mockReturnValue(null);
    cal.events = [ev("e1", "Review", at(14, 10), at(15), { meeting_url: "https://meet.example.com/abc" })];
    renderWithIntl(withQuery(<NavRail />));
    const button = screen.getByRole("button", { name: /^Calendar – Starts/ });
    fireEvent.contextMenu(button, { clientX: 5, clientY: 5 });
    fireEvent.click(screen.getByRole("menuitem", { name: "Join the meeting" }));
    expect(open).toHaveBeenCalledWith("https://meet.example.com/abc", "_blank", "noopener,noreferrer");
    fireEvent.contextMenu(button, { clientX: 5, clientY: 5 });
    fireEvent.click(screen.getByRole("menuitem", { name: "Open Review" }));
    expect(useUiStore.getState().viewMode).toBe("calendar");
    expect(useCalendarStore.getState().selectedEvent).toBe("e1");
    open.mockRestore();
  });
});

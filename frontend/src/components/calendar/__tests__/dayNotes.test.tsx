import { fireEvent, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import { renderWithIntl } from "@/test/intl";
import { detail, json, stubNotebookServer, type Call } from "@/test/notebookServer";
import { useCalendarStore } from "@/stores/useCalendarStore";
import { useUiStore } from "@/stores/useUiStore";

vi.mock("framer-motion", () => ({ AnimatePresence: ({ children }: { children: ReactNode }) => <>{children}</> }));
vi.mock("@/lib/motion/AnimatedDiv", () => ({
  AnimatedDiv: ({ children, ...props }: React.HTMLAttributes<HTMLDivElement> & Record<string, unknown>) => {
    // eslint-disable-next-line @typescript-eslint/no-unused-vars
    const { variants, initial, animate, exit, ...rest } = props;
    return <div {...(rest as React.HTMLAttributes<HTMLDivElement>)}>{children}</div>;
  },
}));
vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => false }));
vi.mock("@/hooks/useCalendar", async (orig) => ({
  ...(await orig<typeof import("@/hooks/useCalendar")>()),
  useCalendarEvents: () => ({ data: { events: [] } }),
}));
vi.mock("../TaskChip", () => ({ TaskChip: () => null, useTasksByDay: () => new Map() }));

import { MonthView } from "../MonthView";
import { WeekView } from "../WeekView";

function server(notes: boolean) {
  const calls = stubNotebookServer([
    (c: Call) => (c.method === "GET" && c.path.startsWith("/notebook/days") ? json(200, [{ date: "2026-12-10", note_id: "d10" }]) : undefined),
    (c: Call) => (c.method === "POST" && c.path.startsWith("/notebook/day/") ? json(200, detail({ id: "d15", title: "15", day: "2026-12-15" })) : undefined),
  ]);
  if (!notes) {
    // A server without Notes: its health lists no `notebook`.
    const stubbed = globalThis.fetch;
    vi.stubGlobal("fetch", (input: RequestInfo | URL, init?: RequestInit) =>
      String(input).endsWith("/health") ? Promise.resolve(json(200, { status: "ok", capabilities: [] })) : stubbed(input, init),
    );
  }
  return calls;
}

const wrap = (ui: ReactNode) =>
  renderWithIntl(<QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>{ui}</QueryClientProvider>);

beforeEach(() => {
  useCalendarStore.setState({ selectedDate: new Date(2026, 11, 9) });
  useUiStore.getState().setViewMode("calendar");
  useUiStore.getState().setNotesPlace(null);
});

describe("Calendar → day notes", () => {
  it("marks the days with a note in the month, and the mark opens it in Notes", async () => {
    server(true);
    wrap(<MonthView weekStartsOn={1} timeFormat="24h" />);
    const marks = await screen.findAllByTestId("calendar-day-note");
    expect(marks).toHaveLength(1);
    fireEvent.click(marks[0]);
    expect(useUiStore.getState().viewMode).toBe("notes");
    expect(useUiStore.getState().notesPlace).toBe("d10");
    // The click is not also the day's (which would select it).
    expect(useCalendarStore.getState().selectedDate.getDate()).toBe(9);
  });

  it("opens (or makes) any day's note from the day's menu", async () => {
    const calls = server(true);
    wrap(<WeekView weekStartsOn={1} timeFormat="24h" />);
    await screen.findAllByTestId("calendar-day-note");
    // The week of 7–13 December: Tuesday the 8th's header.
    const header = screen.getAllByRole("button").find((b) => b.textContent?.endsWith("8"))!;
    fireEvent.contextMenu(header, { clientX: 10, clientY: 10 });
    fireEvent.click(await screen.findByTestId("context-open-day-note"));
    await waitFor(() => expect(useUiStore.getState().notesPlace).toBe("d15"));
    expect(useUiStore.getState().viewMode).toBe("notes");
    const post = calls.find((c) => c.method === "POST")!;
    expect(post.path).toMatch(/^\/notebook\/day\/2026-12-08\?journal=/);
  });

  it("shows neither marks nor the menu item when Notes is off", async () => {
    const calls = server(false);
    wrap(<MonthView weekStartsOn={1} timeFormat="24h" />);
    await new Promise((r) => setTimeout(r, 50));
    expect(screen.queryByTestId("calendar-day-note")).toBeNull();
    expect(calls.some((c) => c.path.startsWith("/notebook/days"))).toBe(false);
    const cell = screen.getAllByRole("button").find((b) => b.textContent === "15")!.parentElement!.parentElement!;
    fireEvent.contextMenu(cell, { clientX: 10, clientY: 10 });
    expect(screen.queryByTestId("context-open-day-note")).toBeNull();
  });
});

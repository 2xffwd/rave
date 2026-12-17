import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { detail, json, stubNotebookServer, type Call } from "@/test/notebookServer";
import { EMPTY_TABS } from "@/lib/noteTabs";
import { useCalendarStore } from "@/stores/useCalendarStore";
import { useNoteTabsStore } from "@/stores/useNoteTabsStore";
import { useUiStore } from "@/stores/useUiStore";
import type { CalendarEvent } from "@/types/calendar";
import { NotesPanel } from "../NotesPanel";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn(), info: vi.fn() } }));
vi.mock("@/lib/mermaid", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/mermaid")>()),
  renderMermaid: vi.fn(async () => "<svg></svg>"),
}));
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => false }));

const ev = (id: string, title: string, start: string, end: string, extra: Partial<CalendarEvent> = {}) =>
  ({ id, title, start_time: start, end_time: end, all_day: false, color: null, source: "local", ...extra }) as CalendarEvent;

const NOTES = {
  d1: detail({ id: "d1", title: "2026-12-17 - Thursday", body: "Plans", day: "2026-12-17" }),
  d2: detail({ id: "d2", title: "2026-12-18 - Friday", body: "", day: "2026-12-18" }),
  n1: detail({ id: "n1", title: "Ideas", body: "Some ideas" }),
} as Record<string, ReturnType<typeof detail>>;

function renderPanel(open: string) {
  const calls = stubNotebookServer([
    (c: Call) => (c.method === "GET" && c.path.startsWith("/notebook/tree") ? json(200, { parent_id: null, children: [] }) : undefined),
    (c: Call) => {
      const m = c.method === "GET" && c.path.match(/^\/notebook\/notes\/(\w+)$/);
      return m && NOTES[m[1]] ? json(200, NOTES[m[1]]) : undefined;
    },
    (c: Call) => (c.method === "PATCH" ? json(200, { ...NOTES[open], ...(c.body as object), etag: "e2" }) : undefined),
    (c: Call) => (c.method === "GET" && (c.path.startsWith("/notebook/trash") || c.path.startsWith("/notebook/days") || c.path.startsWith("/notebook/templates")) ? json(200, []) : undefined),
    (c: Call) => (c.method === "GET" && c.path.startsWith("/calendar/settings") ? json(200, { time_format: "24h", week_starts_on: 1 }) : undefined),
    (c: Call) => {
      if (c.method !== "GET" || !c.path.startsWith("/calendar/events")) return undefined;
      // Thursday has three events; Friday none.
      const events = c.path.includes("2026-12-17")
        ? [
            ev("e2", "Lunch with *Ana*", "2026-12-17T12:00:00", "2026-12-17T13:00:00", { color: "green" }),
            ev("e1", "Standup", "2026-12-17T09:00:00", "2026-12-17T09:15:00"),
            ev("e3", "Release day", "2026-12-17T00:00:00", "2026-12-17T23:59:59", { all_day: true }),
          ]
        : [];
      return json(200, { events });
    },
  ]);
  useUiStore.getState().setNotesPlace(open);
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <NotesPanel />
    </QueryClientProvider>,
  );
  return calls;
}

// jsdom has no layout: ProseMirror measures a Range when it scrolls the inserted list into view.
if (!Range.prototype.getClientRects) {
  Range.prototype.getClientRects = () => [] as unknown as DOMRectList;
  Range.prototype.getBoundingClientRect = () => new DOMRect();
}

beforeEach(() => {
  localStorage.clear();
  useNoteTabsStore.setState({ ...EMPTY_TABS });
  useUiStore.getState().setNotesSidePanel(true);
  useUiStore.getState().setViewMode("notes");
  useCalendarStore.setState({ selectedEvent: null });
});

describe("Notes → a day note's agenda", () => {
  it("lists the day's events beside the note, all-day first, and opens one in the Calendar", async () => {
    renderPanel("d1");
    const rows = await screen.findAllByTestId("note-agenda-event");
    expect(rows.map((r) => r.querySelector(".truncate")?.textContent)).toEqual(["Release day", "Standup", "Lunch with *Ana*"]);
    expect(rows[2].querySelector(".bg-green-500")).not.toBeNull();
    fireEvent.click(rows[1]);
    expect(useUiStore.getState().viewMode).toBe("calendar");
    expect(useCalendarStore.getState().selectedEvent).toBe("e1");
  });

  it("inserts the agenda into the note as a list, which is saved", async () => {
    const calls = renderPanel("d1");
    await waitFor(() => expect(document.querySelector(".ProseMirror")).not.toBeNull());
    fireEvent.click(await screen.findByTestId("note-agenda-insert"));
    await waitFor(() => expect(document.querySelectorAll(".ProseMirror ul li")).toHaveLength(3));
    await waitFor(() => expect(calls.some((c) => c.method === "PATCH")).toBe(true), { timeout: 3000 });
    const body = (calls.find((c) => c.method === "PATCH")!.body as { body: string }).body;
    expect(body).toContain("Plans");
    expect(body).toContain("Standup");
    expect(body).toContain("Lunch with \\*Ana\\*");
  });

  it("shows nothing on a day without events", async () => {
    const calls = renderPanel("d2");
    await screen.findByTestId("note-editor");
    await waitFor(() => expect(calls.some((c) => c.path.startsWith("/calendar/events"))).toBe(true));
    expect(screen.queryByTestId("note-agenda")).toBeNull();
  });

  it("asks the calendar nothing for a note that is not a day note", async () => {
    const calls = renderPanel("n1");
    await screen.findByTestId("note-editor");
    await new Promise((r) => setTimeout(r, 50));
    expect(calls.some((c) => c.path.startsWith("/calendar/events"))).toBe(false);
    expect(screen.queryByTestId("note-agenda")).toBeNull();
  });

  it("opens the day note's day in the Calendar from its menu", async () => {
    renderPanel("d1");
    await screen.findByTestId("note-editor");
    const more = screen.getByTestId("note-more");
    fireEvent.pointerDown(more, { button: 0, ctrlKey: false });
    fireEvent.click(await screen.findByTestId("note-open-in-calendar"));
    expect(useUiStore.getState().viewMode).toBe("calendar");
    const d = useCalendarStore.getState().selectedDate;
    expect([d.getFullYear(), d.getMonth(), d.getDate()]).toEqual([2026, 11, 17]);
  });
});

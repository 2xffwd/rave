import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { ApiRequestError } from "@/lib/apiErrors";
import { useSubscriptionDialog, type CalendarSubscription } from "@/hooks/useCalendarSubscriptions";
import { SubscriptionDialog } from "@/components/calendar/SubscriptionDialog";
import { CalendarSubscriptions } from "../accounts/CalendarSubscriptions";
import { expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";

const api = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn(), put: vi.fn(), del: vi.fn() }));
vi.mock("@/lib/api", () => ({ apiGet: api.get, apiPost: api.post, apiPut: api.put, apiDelete: api.del }));
const toast = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn() }));
vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), toast) }));

const now = Math.floor(Date.now() / 1000);
const fixtures: CalendarSubscription = {
  id: 3,
  calendar_id: 4,
  name: "Club fixtures",
  color: "green",
  visible: true,
  refresh_minutes: 360,
  reminder_minutes: null,
  host: "calendar.example.com",
  status: "ok",
  last_ok_at: now - 120,
  last_attempt_at: now - 120,
  error: null,
  error_detail: null,
  warning: "unknown_zone:Mars/Olympus,skipped:2",
  events: 42,
  next_sync_at: now + 3600,
  refreshing: false,
};
const broken: CalendarSubscription = {
  ...fixtures,
  id: 5,
  calendar_id: 6,
  name: "School",
  status: "error",
  error: "not_calendar",
  warning: null,
  events: 10,
};

let capabilities: string[] = [];
let subscriptions: CalendarSubscription[] = [];

function renderIt(locale: "en" | "sv" = "en") {
  return renderWithIntl(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <CalendarSubscriptions />
      <SubscriptionDialog />
    </QueryClientProvider>,
    { locale },
  );
}

describe("Calendar subscriptions", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    capabilities = ["calendar_subscriptions"];
    subscriptions = [fixtures, broken];
    act(() => useSubscriptionDialog.getState().close());
    api.get.mockImplementation(async (path: string) => {
      if (path === "/health") return { status: "ok", capabilities };
      if (path === "/calendar/subscriptions") return { available: true, subscriptions, refresh_choices: [60, 180, 360, 720, 1440, 10080] };
      throw new Error(`unexpected GET ${path}`);
    });
  });

  it("lists each subscription with its status, problems in words, and warnings", async () => {
    renderIt();
    const rows = await screen.findAllByTestId("subscription-row");
    expect(rows).toHaveLength(2);
    const [ok, bad] = rows;
    expect(within(ok).getByText("Club fixtures")).toBeDefined();
    expect(within(ok).getByText(/calendar\.example\.com · 42 events/)).toBeDefined();
    expect(within(ok).getByRole("status").textContent).toMatch(/^Updated /);
    expect(within(ok).getByText(/Mars\/Olympus/)).toBeDefined();
    expect(within(ok).getByText("2 events could not be read.")).toBeDefined();
    expect(within(bad).getByRole("status").textContent).toMatch(
      /Not updated: the address does not give a calendar \(perhaps a sign-in page\); showing the copy from/,
    );
  });

  it("is not there where the server does not fetch subscriptions (the demo)", async () => {
    capabilities = ["demo"];
    renderIt();
    await waitFor(() => expect(api.get).toHaveBeenCalledWith("/health"));
    expect(screen.queryByText("Calendar subscriptions")).toBeNull();
    expect(api.get).not.toHaveBeenCalledWith("/calendar/subscriptions");
  });

  it("shows, hides, refreshes and removes", async () => {
    api.put.mockResolvedValue({});
    api.del.mockResolvedValue({});
    api.post.mockRejectedValueOnce(new ApiRequestError({ code: "CALENDAR_SUBSCRIPTION_BUSY", message: "busy" }, 429));
    renderIt();
    const [ok] = await screen.findAllByTestId("subscription-row");
    fireEvent.click(within(ok).getByRole("switch", { name: "Show Club fixtures in the calendar" }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/calendar/subscriptions/3", { visible: false }));
    fireEvent.click(within(ok).getByRole("button", { name: "Refresh now" }));
    await waitFor(() => expect(toast.error).toHaveBeenCalledWith("Refreshed a moment ago; try again in a minute."));
    fireEvent.click(within(ok).getByRole("button", { name: "Remove" }));
    const confirm = within(ok).getByRole("alertdialog");
    expect(confirm.textContent).toMatch(/nothing changes at the source/);
    fireEvent.click(within(confirm).getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(api.del).toHaveBeenCalledWith("/calendar/subscriptions/3"));
  });

  it("the subscription dialog is a modal dialog that starts on the address, traps focus and has no axe findings", async () => {
    renderIt();
    act(() => useSubscriptionDialog.getState().openNew());
    const dialog = await screen.findByTestId("subscription-dialog");
    await waitFor(() => expect(document.activeElement?.id).toBe("subscription-url"));
    expectModalDialog(dialog, { name: dialog.querySelector("h2")!.textContent! });
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
  });

  it("subscribes from a webcal: link with the chosen options", async () => {
    api.post.mockResolvedValue({ ...fixtures, id: 9 });
    renderIt();
    await screen.findAllByTestId("subscription-row");
    act(() => useSubscriptionDialog.getState().openNew("webcal://calendar.example.com/team.ics"));
    const dialog = await screen.findByTestId("subscription-dialog");
    expect((within(dialog).getByLabelText("Address (URL)") as HTMLInputElement).value).toBe("webcal://calendar.example.com/team.ics");
    fireEvent.change(within(dialog).getByLabelText("Name"), { target: { value: "Team" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Teal" }));
    fireEvent.change(within(dialog).getByLabelText("Refresh"), { target: { value: "1440" } });
    fireEvent.change(within(dialog).getByLabelText("Reminders"), { target: { value: "15" } });
    expect(within(dialog).getByRole("option", { name: "Once a day" })).toBeDefined();
    fireEvent.click(within(dialog).getByRole("button", { name: "Subscribe" }));
    await waitFor(() =>
      expect(api.post).toHaveBeenCalledWith("/calendar/subscriptions", {
        url: "webcal://calendar.example.com/team.ics",
        name: "Team",
        color: "teal",
        refresh_minutes: 1440,
        reminder_minutes: 15,
      }),
    );
    await waitFor(() => expect(screen.queryByTestId("subscription-dialog")).toBeNull());
    expect(toast.success).toHaveBeenCalledWith("Subscribed; the calendar is being fetched");
  });

  it("says why an address is refused, in Swedish too", async () => {
    api.post.mockRejectedValue(new ApiRequestError({ code: "CALENDAR_SUBSCRIPTION_URL", detail: "http_not_allowed", message: "x" }, 400));
    renderIt("sv");
    await screen.findAllByTestId("subscription-row");
    fireEvent.click(screen.getByRole("button", { name: "Lägg till prenumeration" }));
    const dialog = await screen.findByTestId("subscription-dialog");
    fireEvent.change(within(dialog).getByLabelText("Adress (URL)"), { target: { value: "http://calendar.example.com/a.ics" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Prenumerera" }));
    expect((await within(dialog).findByRole("alert")).textContent).toMatch(/bara https:\/\//);
  });

  it("edits without showing the stored address again", async () => {
    api.put.mockResolvedValue(fixtures);
    renderIt();
    const [ok] = await screen.findAllByTestId("subscription-row");
    fireEvent.click(within(ok).getByRole("button", { name: "Edit" }));
    const dialog = await screen.findByTestId("subscription-dialog");
    expect((within(dialog).getByLabelText("Address (URL)") as HTMLInputElement).value).toBe("");
    expect(within(dialog).getByText(/keep the current address \(calendar\.example\.com\)/)).toBeDefined();
    expect((within(dialog).getByLabelText("Name") as HTMLInputElement).value).toBe("Club fixtures");
    fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(api.put).toHaveBeenCalledWith("/calendar/subscriptions/3", {
        name: "Club fixtures",
        color: "green",
        refresh_minutes: 360,
        reminder_minutes: null,
      }),
    );
  });
});

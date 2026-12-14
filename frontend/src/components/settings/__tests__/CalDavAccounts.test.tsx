import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { ApiRequestError } from "@/lib/apiErrors";
import { caldavOrigin, nextcloudUrl, useCalDavDialog, type CalDavAccount } from "@/hooks/useCalDavAccounts";
import { isReadOnlyEvent } from "@/components/calendar/calendarUtils";
import { CalDavAccountCard } from "../accounts/CalDavAccountCard";
import { CalDavDialog } from "../accounts/CalDavDialog";
import { expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";

const api = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn(), put: vi.fn(), del: vi.fn() }));
vi.mock("@/lib/api", () => ({ apiGet: api.get, apiPost: api.post, apiPut: api.put, apiDelete: api.del }));
const toast = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn() }));
vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), toast) }));

const now = Math.floor(Date.now() / 1000);
const account: CalDavAccount = {
  id: 4,
  name: "Home server",
  username: "alex@example.com",
  host: "dav.example.com",
  preset: "other",
  status: "ok",
  last_ok_at: now - 60,
  last_attempt_at: now - 60,
  error: null,
  error_detail: null,
  warning: "skipped:1",
  refresh_minutes: 15,
  next_sync_at: now + 900,
  refreshing: false,
  calendars_enabled: true,
  calendars: [
    { id: 11, name: "Family", color: "green", visible: true, reminder_minutes: null, events: 12, can_write: true },
    { id: 12, name: "Work", color: "blue", visible: false, reminder_minutes: null, events: 0, can_write: false },
  ],
  contacts: { enabled: false, status: null, error: null, error_detail: null, last_ok_at: null, books: [] },
};

const withContacts: CalDavAccount = {
  ...account,
  contacts: {
    enabled: true,
    status: "ok",
    error: null,
    error_detail: null,
    last_ok_at: now - 60,
    books: [
      { id: 21, name: "Contacts", can_write: true, contacts: 3, enabled: true },
      { id: 22, name: "Shared", can_write: false, contacts: 1, enabled: true },
      { id: 23, name: "Old", can_write: true, contacts: 0, enabled: false },
    ],
  },
};

function client() {
  return new QueryClient({ defaultOptions: { queries: { retry: false } } });
}

function renderCard(a: CalDavAccount, locale: "en" | "sv" = "en") {
  return renderWithIntl(
    <QueryClientProvider client={client()}>
      <CalDavAccountCard account={a} open onToggle={() => {}} />
    </QueryClientProvider>,
    { locale },
  );
}

function renderDialog(locale: "en" | "sv" = "en") {
  act(() => useCalDavDialog.getState().openNew());
  return renderWithIntl(
    <QueryClientProvider client={client()}>
      <CalDavDialog />
    </QueryClientProvider>,
    { locale },
  );
}

describe("CalDAV helpers", () => {
  it("builds Nextcloud's DAV address from a host", () => {
    expect(nextcloudUrl("cloud.example.com")).toBe("https://cloud.example.com/remote.php/dav");
    expect(nextcloudUrl("https://cloud.example.com/")).toBe("https://cloud.example.com/remote.php/dav");
    expect(nextcloudUrl("https://cloud.example.com/remote.php/dav/")).toBe("https://cloud.example.com/remote.php/dav");
    expect(nextcloudUrl(" ")).toBe("");
  });

  it("names where an event comes from; read-only only where the server says so", () => {
    expect(caldavOrigin([account], 11)).toEqual({ account: "Home server", calendar: "Family" });
    expect(caldavOrigin([account], 99)).toBeNull();
    expect(isReadOnlyEvent({ source: "caldav-readonly" })).toBe(true);
    expect(isReadOnlyEvent({ source: "caldav" })).toBe(false);
    expect(isReadOnlyEvent({ source: "manual" })).toBe(false);
  });
});

const withTasks: CalDavAccount = {
  ...account,
  tasks: {
    enabled: true,
    status: "ok",
    error: null,
    error_detail: null,
    last_ok_at: now - 60,
    lists: [
      { id: 31, name: "Chores", can_write: true, tasks: 4, enabled: true },
      { id: 32, name: "Archive", can_write: false, tasks: 0, enabled: false },
    ],
  },
};

describe("CalDAV account card: tasks", () => {
  beforeEach(() => vi.clearAllMocks());

  it("turns tasks on, and lists one by one", async () => {
    api.put.mockResolvedValue(withTasks);
    renderCard(account);
    fireEvent.click(screen.getByRole("checkbox", { name: /Sync tasks/ }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/calendar/caldav/4/tasks", { enabled: true }));
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith("Tasks on: 2 task lists"));
  });

  it("switching tasks or a list off asks, keeping the tasks in Rave by default", async () => {
    api.put.mockResolvedValue(withTasks);
    renderCard(withTasks);
    const lists = screen.getByTestId("caldav-task-lists");
    expect(within(lists).getByText("4 tasks")).toBeDefined();
    fireEvent.click(within(lists).getByRole("checkbox", { name: "Sync Archive" }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/calendar/caldav/4/task-lists/32", { enabled: true }));

    fireEvent.click(within(lists).getByRole("checkbox", { name: "Sync Chores" }));
    expect(api.put).toHaveBeenCalledTimes(1);
    let choice = screen.getByTestId("detach-choice");
    fireEvent.click(within(choice).getByRole("button", { name: "Stop syncing" }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/calendar/caldav/4/task-lists/31", { enabled: false, keep: true }));

    fireEvent.click(screen.getByRole("checkbox", { name: /Sync tasks/ }));
    choice = await screen.findByTestId("detach-choice");
    fireEvent.click(within(choice).getByRole("radio", { name: /Remove them from Rave/ }));
    fireEvent.click(within(choice).getByRole("button", { name: "Stop syncing" }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/calendar/caldav/4/tasks", { enabled: false, keep: false }));
  });

  it("removing the account asks about its tasks; keep is the default", async () => {
    api.del.mockResolvedValue({ status: "deleted" });
    renderCard(withTasks);
    fireEvent.click(screen.getByRole("button", { name: /^Remove Home server/ }));
    let choice = screen.getByTestId("detach-choice");
    fireEvent.click(within(choice).getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(api.del).toHaveBeenCalledWith("/calendar/caldav/4"));
    fireEvent.click(screen.getByRole("button", { name: /^Remove Home server/ }));
    choice = await screen.findByTestId("detach-choice");
    fireEvent.click(within(choice).getByRole("radio", { name: /Remove them from Rave/ }));
    fireEvent.click(within(choice).getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(api.del).toHaveBeenCalledWith("/calendar/caldav/4?tasks=remove"));
  });

  it("names a server without task lists", async () => {
    api.put.mockRejectedValue(new ApiRequestError({ code: "TASKS_DISCOVERY", detail: "no_tasks", message: "x" }, 400));
    renderCard(account);
    fireEvent.click(screen.getByRole("checkbox", { name: /Sync tasks/ }));
    await waitFor(() => expect(toast.error).toHaveBeenCalledWith("Tasks could not be turned on: no task lists were found for this account"));
  });
});

describe("CalDAV account card", () => {
  beforeEach(() => vi.clearAllMocks());

  it("shows status, warnings and calendars; shows, recolours and syncs", async () => {
    api.put.mockResolvedValue(account);
    api.post.mockRejectedValueOnce(new ApiRequestError({ code: "CALDAV_BUSY", message: "busy" }, 429));
    renderCard(account);
    expect(screen.getByText("alex@example.com · dav.example.com")).toBeDefined();
    expect(screen.getByTestId("caldav-status").textContent).toMatch(/^Synced /);
    expect(screen.getByText("1 event could not be read.")).toBeDefined();
    const list = screen.getByTestId("caldav-calendars");
    expect(within(list).getByText("12 events")).toBeDefined();
    // Only the calendar the server does not let the user change is marked.
    expect(within(list).getAllByText("read-only")).toHaveLength(1);
    fireEvent.click(within(list).getByRole("checkbox", { name: "Show Work in the calendar" }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/calendar/caldav/4/calendars/12", { visible: true }));
    fireEvent.change(within(list).getByRole("combobox", { name: "Colour of Family" }), { target: { value: "teal" } });
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/calendar/caldav/4/calendars/11", { color: "teal" }));
    fireEvent.click(screen.getByRole("button", { name: "Sync now" }));
    await waitFor(() => expect(toast.error).toHaveBeenCalledWith("Synced a moment ago; try again in a minute."));
  });

  it("renames the account where its name is shown, on leaving the field", async () => {
    api.put.mockResolvedValue({ ...account, name: "Contacts" });
    renderCard(account);
    const field = screen.getByLabelText("Name") as HTMLInputElement;
    expect(field.value).toBe(account.name);
    fireEvent.change(field, { target: { value: "  " } });
    fireEvent.blur(field);
    expect(field.value).toBe(account.name);
    expect(api.put).not.toHaveBeenCalled();
    fireEvent.change(field, { target: { value: " Contacts " } });
    fireEvent.keyDown(field, { key: "Enter" });
    fireEvent.blur(field);
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/calendar/caldav/4", { name: "Contacts" }));
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith("Renamed"));
  });

  it("asks for a new password when the server refused it", async () => {
    api.put.mockResolvedValue(account);
    renderCard({ ...account, status: "needs_auth", error: "auth" });
    expect(screen.getByTestId("caldav-status").textContent).toMatch(/refused the password/);
    fireEvent.change(screen.getByLabelText("New app password"), { target: { value: "new-app-password" } });
    fireEvent.click(screen.getByRole("button", { name: "Save and sync" }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/calendar/caldav/4", { password: "new-app-password" }));
  });

  it("says what went wrong, in Swedish too, and removes after confirming", async () => {
    api.del.mockResolvedValue({});
    renderCard({ ...account, status: "error", error: "connect", error_detail: "certificate" }, "sv");
    expect(screen.getByTestId("caldav-status").textContent).toMatch(/Inte synkad: serverns certifikat är inte betrott; visar kopian från/);
    fireEvent.click(screen.getByRole("button", { name: "Ta bort Home server" }));
    const confirm = screen.getByRole("alertdialog");
    expect(confirm.textContent).toMatch(/inget tas bort på servern/);
    fireEvent.click(within(confirm).getByRole("button", { name: "Ta bort" }));
    await waitFor(() => expect(api.del).toHaveBeenCalledWith("/calendar/caldav/4"));
  });
});

describe("Contacts of a calendar & contacts account", () => {
  beforeEach(() => vi.clearAllMocks());

  it("turns contacts on and says how many address books were found", async () => {
    api.put.mockResolvedValue(withContacts);
    renderCard(account);
    expect(screen.queryByTestId("carddav-books")).toBeNull();
    fireEvent.click(screen.getByRole("checkbox", { name: /Sync contacts \(CardDAV\)/ }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/calendar/caldav/4/contacts", { enabled: true }));
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith("Contacts on: 3 address books"));
  });

  it("explains when the account has no address books", async () => {
    api.put.mockRejectedValue(new ApiRequestError({ code: "CARDDAV_DISCOVERY", detail: "no_carddav", message: "x" }, 400));
    renderCard(account);
    fireEvent.click(screen.getByRole("checkbox", { name: /Sync contacts/ }));
    await waitFor(() =>
      expect(toast.error).toHaveBeenCalledWith("Contacts could not be turned on: no address books were found for this account"),
    );
  });

  it("lists the address books with their contacts, and turns them off", async () => {
    api.put.mockResolvedValue(account);
    renderCard(withContacts, "sv");
    expect(screen.getAllByText("Kontakter").length).toBeGreaterThan(0);
    const books = screen.getByTestId("carddav-books");
    expect(within(books).getByText("3 kontakter")).toBeDefined();
    expect(within(books).getAllByText("bara läsning")).toHaveLength(1);
    expect(screen.getByTestId("carddav-status").textContent).not.toBe("");
    fireEvent.click(screen.getByRole("checkbox", { name: /Synka kontakter/ }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/calendar/caldav/4/contacts", { enabled: false }));
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith(expect.stringMatching(/^Kontakter av\./)));
  });

  it("shows what the account syncs in its icon: calendars, contacts or both", () => {
    const icons = (a: CalDavAccount) => {
      const { unmount } = renderCard(a);
      const out = Array.from(screen.getByTestId("caldav-icon").querySelectorAll("svg")).map((s) => s.getAttribute("class")?.match(/lucide-[a-z-]+/)?.[0]);
      unmount();
      return out;
    };
    expect(icons(account)).toEqual(["lucide-calendar-days"]);
    expect(icons(withContacts)).toEqual(["lucide-calendar-days", "lucide-book-user"]);
    expect(icons({ ...withContacts, calendars_enabled: false, calendars: [] })).toEqual(["lucide-book-user"]);
  });

  it("turns single address books off and on; an off book is listed without its count", async () => {
    api.put.mockResolvedValue(withContacts);
    renderCard(withContacts);
    const books = screen.getByTestId("carddav-books");
    const old = within(books).getByRole("checkbox", { name: "Sync Old" }) as HTMLInputElement;
    expect(old.checked).toBe(false);
    expect((within(books).getByRole("checkbox", { name: "Sync Contacts" }) as HTMLInputElement).checked).toBe(true);
    expect(within(books).queryByText("0 contacts")).toBeNull();
    fireEvent.click(old);
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/calendar/caldav/4/books/23", { enabled: true }));
    fireEvent.click(within(books).getByRole("checkbox", { name: "Sync Shared" }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/calendar/caldav/4/books/22", { enabled: false }));
  });
});

describe("Calendars or contacts only", () => {
  beforeEach(() => vi.clearAllMocks());

  it("turns calendars off when contacts are on, and keeps the last part on", async () => {
    api.put.mockResolvedValue({ ...withContacts, calendars_enabled: false, calendars: [] });
    renderCard(withContacts);
    fireEvent.click(screen.getByRole("checkbox", { name: /Sync calendars \(CalDAV\)/ }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/calendar/caldav/4/calendars", { enabled: false }));
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith(expect.stringMatching(/^Calendars off\./)));
  });

  it("shows a contacts-only account without calendars, the contacts switch locked on", () => {
    renderCard({ ...withContacts, calendars_enabled: false, calendars: [] });
    expect(screen.queryByTestId("caldav-calendars")).toBeNull();
    expect(screen.queryByText("Calendar")).toBeNull();
    expect((screen.getByRole("checkbox", { name: /Sync contacts/ }) as HTMLInputElement).disabled).toBe(true);
    expect((screen.getByRole("checkbox", { name: /Sync calendars/ }) as HTMLInputElement).checked).toBe(false);
  });

  it("adds an account for contacts only", async () => {
    api.post.mockResolvedValue({ ...withContacts, calendars_enabled: false, calendars: [] });
    renderDialog();
    const dialog = await screen.findByTestId("caldav-dialog");
    fireEvent.change(within(dialog).getByLabelText("User name"), { target: { value: "alex@example.com" } });
    fireEvent.change(within(dialog).getByLabelText("App password"), { target: { value: "pw" } });
    fireEvent.click(within(dialog).getByRole("checkbox", { name: "Calendars (CalDAV)" }));
    fireEvent.click(within(dialog).getByRole("checkbox", { name: "Contacts (CardDAV)" }));
    expect(within(dialog).getByText("Choose calendars, contacts or both.")).toBeDefined();
    expect((within(dialog).getByRole("button", { name: "Connect" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(within(dialog).getByRole("checkbox", { name: "Contacts (CardDAV)" }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Connect" }));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/calendar/caldav", expect.objectContaining({ calendars: false, contacts: true })));
    expect(toast.success).toHaveBeenCalledWith("Connected: 3 address books found");
  });
});

describe("Add a CalDAV account", () => {
  beforeEach(() => vi.clearAllMocks());

  it("connects iCloud with the preset address", async () => {
    api.post.mockResolvedValue(account);
    renderDialog();
    const dialog = await screen.findByTestId("caldav-dialog");
    expect(within(dialog).getByText(/app-specific password/)).toBeDefined();
    expect(within(dialog).getByRole("link", { name: /Create an app password/ })).toBeDefined();
    fireEvent.change(within(dialog).getByLabelText("User name"), { target: { value: "alex@example.com" } });
    fireEvent.change(within(dialog).getByLabelText("App password"), { target: { value: "abcd-efgh-ijkl-mnop" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Connect" }));
    await waitFor(() =>
      expect(api.post).toHaveBeenCalledWith("/calendar/caldav", {
        url: "https://caldav.icloud.com",
        username: "alex@example.com",
        password: "abcd-efgh-ijkl-mnop",
        preset: "icloud",
        refresh_minutes: 15,
        calendars: true,
        contacts: true,
        tasks: true,
      }),
    );
    expect(toast.success).toHaveBeenCalledWith("Connected: 2 calendars found");
  });

  it("builds Nextcloud's address and links to its app passwords", async () => {
    api.post.mockResolvedValue(account);
    renderDialog();
    const dialog = await screen.findByTestId("caldav-dialog");
    fireEvent.change(within(dialog).getByLabelText("Provider"), { target: { value: "nextcloud" } });
    fireEvent.change(within(dialog).getByLabelText("Nextcloud address"), { target: { value: "cloud.example.com" } });
    expect((within(dialog).getByRole("link", { name: /Create an app password/ }) as HTMLAnchorElement).href).toBe(
      "https://cloud.example.com/index.php/settings/user/security",
    );
    fireEvent.change(within(dialog).getByLabelText("User name"), { target: { value: "alex" } });
    fireEvent.change(within(dialog).getByLabelText("App password"), { target: { value: "pw" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Connect" }));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/calendar/caldav", expect.objectContaining({ url: "https://cloud.example.com/remote.php/dav", preset: "nextcloud" })));
  });

  it("finds a server from an email address for the user to confirm, and explains a refusal", async () => {
    api.post.mockImplementation(async (path: string) => {
      if (path === "/calendar/caldav/probe") return { url: "https://dav.example.com/", how: "srv" };
      throw new ApiRequestError({ code: "CALDAV_DISCOVERY", detail: "cross_origin", message: "x" }, 400);
    });
    renderDialog();
    const dialog = await screen.findByTestId("caldav-dialog");
    fireEvent.change(within(dialog).getByLabelText("Provider"), { target: { value: "other" } });
    fireEvent.change(within(dialog).getByLabelText("Email address"), { target: { value: "alex@example.com" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Find server" }));
    await waitFor(() => expect((within(dialog).getByLabelText("Server address (URL)") as HTMLInputElement).value).toBe("https://dav.example.com/"));
    expect(within(dialog).getByText(/Found https:\/\/dav\.example\.com\/\. Check/)).toBeDefined();
    expect((within(dialog).getByLabelText("User name") as HTMLInputElement).value).toBe("alex@example.com");
    expect(api.post).toHaveBeenCalledWith("/calendar/caldav/probe", { email: "alex@example.com" });
    fireEvent.change(within(dialog).getByLabelText("App password"), { target: { value: "pw" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Connect" }));
    expect((await within(dialog).findByRole("alert")).textContent).toMatch(/Not connected: the server pointed to another host/);
  });
});

describe("the add CalDAV account dialog", () => {
  it("is a modal dialog that starts on the provider, traps focus and has no axe findings", async () => {
    renderDialog();
    const dialog = await screen.findByTestId("caldav-dialog");
    await waitFor(() => expect(document.activeElement?.id).toBe("caldav-preset"));
    expectModalDialog(dialog, { name: dialog.querySelector("h2")!.textContent! });
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
  });
});

import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { useAuthStore } from "@/stores/useAuthStore";
import type { FetchAccount } from "@/hooks/useFetchAccounts";
import type { GoogleAccount } from "@/hooks/useGoogleCalendars";
import type { Identity } from "@/types/identity";
import { useSettingsTarget } from "@/lib/settingsTarget";
import { useCalDavDialog } from "@/hooks/useCalDavAccounts";
import { AccountsSettings } from "../accounts/AccountsSettings";
import { CARDS_STORAGE_KEY } from "../accounts/useCardsOpen";
import { answerConfirm } from "@/test/confirm";

const api = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn(), put: vi.fn(), del: vi.fn() }));
// Paths without the browser's zone (hooks/__tests__/fetchedTodayTimeZone.test.tsx has it).
vi.mock("@/lib/timeZoneQuery", () => ({ timeZoneQuery: () => "" }));
vi.mock("@/lib/api", () => ({ apiGet: api.get, apiPost: api.post, apiPut: api.put, apiDelete: api.del }));
const toast = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn() }));
vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), toast) }));
// The signature editor is not what is tested here.
vi.mock("next/dynamic", () => ({ default: () => () => null }));

const now = Math.floor(Date.now() / 1000);
const gmail: FetchAccount = {
  id: 1,
  name: "Gmail",
  host: "imap.gmail.com",
  port: 993,
  security: "tls",
  username: "anna@gmail.com",
  auth: "google",
  fetch_spam: true,
  enabled: true,
  apply_filters: false,
  cleanup_days: 7,
  backfill_pending: false,
  last_ok_at: now - 60,
  last_error: null,
  last_error_code: null,
  last_error_at: null,
  last_cleanup_at: null,
  last_cleanup_moved: null,
  fetched_today: 3,
  not_delivered: 0,
  last_not_delivered: null,
  deliver_folder: null,
};
const work: FetchAccount = {
  ...gmail,
  id: 2,
  name: "Work",
  host: "imap.work.example",
  username: "anna@work.example",
  auth: "password",
  cleanup_days: null,
  deliver_folder: "Work",
  fetched_today: 0,
};
const gmailIdentity: Identity = {
  id: 10,
  display_name: "Anna",
  email: "anna@gmail.com",
  signature_html: "<p>/Anna</p>",
  is_default: false,
  created_at: "",
  updated_at: "",
  account_id: 1,
  reply_to: "",
  smtp: { mode: "account", account_id: 1, host: "smtp.gmail.com", port: 465, security: "tls", username: "", has_password: false },
};
const ownIdentity: Identity = { ...gmailIdentity, id: 11, email: "anna@here.example", account_id: null, smtp: null, is_default: true };
const gmailCalendar: GoogleAccount = {
  id: 5,
  email: "anna@gmail.com",
  fetch_account_id: 1,
  calendars: [{ calendar_id: "primary", summary: "Anna", color: "#3366ff", access_role: "owner", primary: true, selected: true }],
};
const workCalendar: GoogleAccount = { id: 6, email: "anna@corp.example", fetch_account_id: null, calendars: [] };

let accounts: FetchAccount[] = [];
let identities: Identity[] = [];
let calendars: GoogleAccount[] = [];
let oauth: string[] = [];
let graph: { available: boolean; accounts: unknown[] } = { available: false, accounts: [] };
let capabilities: string[] = [];
let exportedAt: number | null = null;
let googleConfigured = true;
let caldav: { available: boolean; accounts: unknown[] } = { available: false, accounts: [] };

function renderIt(locale: "en" | "sv" = "en") {
  return renderWithIntl(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AccountsSettings />
    </QueryClientProvider>,
    { locale },
  );
}

/** A card's disclosure button (the title, inside its heading). */
const disclosure = (el: HTMLElement) => el.querySelector("h3 button") as HTMLButtonElement;
const isOpen = (el: HTMLElement) => disclosure(el).getAttribute("aria-expanded") === "true";

/** An account card, opened when it is closed (more than two cards start closed). */
async function card(name: string) {
  const el = await screen.findByRole("article", { name });
  if (!isOpen(el)) fireEvent.click(disclosure(el));
  return el;
}
const closedCard = (name: string) => screen.findByRole("article", { name });

describe("Accounts", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    useAuthStore.setState({
      accounts: [{ id: "acc-1", email: "anna@here.example", imapHost: "mail.here.example", smtpHost: "" }],
      activeAccountId: "acc-1",
    });
    accounts = [gmail, work];
    identities = [gmailIdentity, ownIdentity];
    calendars = [gmailCalendar, workCalendar];
    oauth = [];
    graph = { available: false, accounts: [] };
    capabilities = ["fetch_accounts", "identity_smtp", "smtp_default"];
    exportedAt = null;
    googleConfigured = true;
    caldav = { available: false, accounts: [] };
    useCalDavDialog.setState({ open: false });
    window.history.replaceState(null, "", "/mail#/settings/accounts");
    api.get.mockImplementation(async (path: string) => {
      if (path === "/health") return { status: "ok", capabilities };
      if (path === "/account/export-notice") return { exportedAt };
      if (path === "/fetch-accounts") return { accounts, lmtp: true, allow_plain: false, oauth };
      if (path === "/identities") return { identities };
      if (path === "/calendar/google") return { configured: googleConfigured, accounts: calendars };
      if (path === "/calendar/microsoft") return graph;
      if (path === "/calendar/caldav") return caldav;
      if (path.startsWith("/fetch-accounts/autoconfig")) {
        const email = decodeURIComponent(path.split("email=")[1]);
        if (email.endsWith("@gmail.com")) {
          return {
            server: { source: "ispdb", host: "imap.gmail.com", port: 993, security: "tls", username: email },
            smtp: { source: "ispdb", host: "smtp.gmail.com", port: 465, security: "tls", username: email },
            provider: "google",
            hint: "app_password",
          };
        }
        return {
          server: { source: "autoconfig", host: "imap.work.example", port: 993, security: "tls", username: email },
          smtp: { source: "autoconfig", host: "smtp.work.example", port: 465, security: "tls", username: email },
          provider: null,
          hint: null,
        };
      }
      throw new Error(`unexpected GET ${path}`);
    });
  });

  it("shows each account as a card with its services and status", async () => {
    renderIt();
    const g = await card("Gmail");
    expect(within(g).getAllByTestId("service-chip").map((c) => c.textContent)).toEqual(["Receiving", "Sending", "Calendar"]);
    expect(within(g).getByTestId("account-status").textContent).toMatch(/3 messages today/);
    expect(g.querySelector('[data-provider="google"]')).not.toBeNull();
    // Its address counted (listed in the table on top), not the mailbox's own.
    expect(within(g).getByTestId("address-summary").textContent).toMatch(/^1 address/);
    expect(within(g).queryByText(/anna@here.example/)).toBeNull();
    // Its Google calendar, linked to the same account.
    expect(within(g).getByRole("switch", { name: "Calendar" }).getAttribute("aria-checked")).toBe("true");
    expect(within(g).getByText("Anna")).toBeDefined();

    const d = await card("Work");
    expect(d.querySelector('[data-provider="generic"]')).not.toBeNull();
    expect(within(d).getByRole("switch", { name: "Send" }).getAttribute("aria-checked")).toBe("false");
    expect(within(d).queryByText(/coming later/i)).toBeNull();
    // Filters off: the chosen folder applies.
    expect(within(d).getByTestId("delivery-hint").textContent).toMatch(/straight into this folder/);
    // A calendar-only Google account is a card of its own.
    const w = await card("anna@corp.example");
    expect(within(w).getByRole("switch", { name: "Receive" }).getAttribute("aria-checked")).toBe("false");
  });

  it("Google account: Contacts says when Google is not set up, or that it needs the calendar's connection; never coming later", async () => {
    googleConfigured = false;
    const view = renderIt();
    let g = await card("Gmail");
    expect(within(g).getByText("Google calendars are not set up on this server.")).toBeDefined();
    expect(within(g).getByText("Google contacts are not set up on this server.")).toBeDefined();
    expect(within(g).queryByRole("switch", { name: "Contacts" })).toBeNull();
    expect(within(g).queryByText(/coming later/i)).toBeNull();
    view.unmount();

    googleConfigured = true;
    calendars = [workCalendar];
    renderIt();
    g = await card("Gmail");
    expect(within(g).getByText(/Google contacts use the same Google connection as the calendar/)).toBeDefined();
    expect(within(g).queryByText(/coming later/i)).toBeNull();
  });

  it("Google account with Google set up: Contacts is the Google Contacts switch", async () => {
    renderIt();
    const g = await card("Gmail");
    expect(within(g).getByTestId("service-google-contacts")).toBeDefined();
    expect(within(g).getByRole("switch", { name: "Contacts" }).getAttribute("aria-checked")).toBe("false");
    expect(within(g).queryByText(/coming later/i)).toBeNull();
  });

  it("IMAP account: calendars, address books and task lists come from a calendar & contacts account, added from the card", async () => {
    capabilities = [...capabilities, "calendar_caldav"];
    caldav = { available: true, accounts: [] };
    renderIt();
    const d = await card("Work");
    const cal = within(d).getByTestId("service-dav-calendar");
    expect(cal.textContent).toMatch(/Calendars and task lists come from a calendar & contacts account \(CalDAV, e\.g\. Nextcloud, iCloud, Fastmail\)/);
    const contacts = within(d).getByTestId("service-dav-contacts");
    expect(contacts.textContent).toMatch(/Address books come from a calendar & contacts account \(CardDAV/);
    expect(within(d).queryByText(/coming later/i)).toBeNull();
    fireEvent.click(within(cal).getByRole("button", { name: "Add calendar & contacts account" }));
    expect(await screen.findByRole("dialog")).toBeDefined();
  });

  it("IMAP account: a calendar & contacts account of the same user shows as connected", async () => {
    capabilities = [...capabilities, "calendar_caldav"];
    caldav = {
      available: true,
      accounts: [
        {
          id: 7,
          name: "Work DAV",
          username: "Anna@Work.example",
          host: "dav.work.example",
          preset: "nextcloud",
          status: "ok",
          last_ok_at: now - 60,
          last_attempt_at: now - 60,
          error: null,
          error_detail: null,
          warning: null,
          refresh_minutes: 60,
          next_sync_at: now + 3600,
          refreshing: false,
          calendars_enabled: true,
          calendars: [],
          contacts: { enabled: true, status: "ok", error: null, error_detail: null, last_ok_at: now - 60, books: [] },
        },
      ],
    };
    renderIt();
    const d = await card("Work");
    for (const id of ["service-dav-calendar", "service-dav-contacts"]) {
      const row = within(d).getByTestId(id);
      expect(row.textContent).toContain("From the calendar & contacts account Work DAV.");
      expect(within(row).getByText("Connected")).toBeDefined();
      expect(within(row).queryByRole("button", { name: /calendar & contacts account/ })).toBeNull();
    }
  });

  it("Outlook account: says its contacts are not synced and where address books come from", async () => {
    const outlook: FetchAccount = { ...gmail, id: 3, name: "Outlook", host: "outlook.office365.com", username: "anna@outlook.example", auth: "microsoft" };
    accounts = [outlook];
    identities = [ownIdentity];
    calendars = [];
    capabilities = [...capabilities, "calendar_caldav"];
    caldav = { available: true, accounts: [] };
    renderIt();
    const o = await card("Outlook");
    expect(within(o).getByText("Outlook calendars are not set up on this server.")).toBeDefined();
    expect(within(o).getByTestId("service-dav-contacts").textContent).toMatch(/Outlook contacts are not synced\. Address books come from a calendar & contacts account/);
  });

  it("turns on a Microsoft account's calendar with a sign-in for calendar access, then lists its calendars", async () => {
    const outlook: FetchAccount = { ...gmail, id: 3, name: "Outlook", host: "outlook.office365.com", username: "anna@outlook.example", auth: "microsoft" };
    accounts = [outlook];
    identities = [ownIdentity];
    calendars = [];
    oauth = ["microsoft"];
    graph = { available: true, accounts: [] };
    api.post.mockImplementation(async () => new Promise(() => {}));
    const view = renderIt();
    const o = await card("Outlook");
    const sw = await within(o).findByRole("switch", { name: "Calendar" });
    expect(sw.getAttribute("aria-checked")).toBe("false");
    expect(within(o).getByText(/sign in once more to allow calendar access/)).toBeDefined();
    fireEvent.click(sw);
    await waitFor(() =>
      expect(api.post).toHaveBeenCalledWith(
        "/fetch-accounts/oauth/microsoft/start",
        expect.objectContaining({ calendar: true, login_hint: "anna@outlook.example", receive: true }),
      ),
    );
    view.unmount();

    graph = {
      available: true,
      accounts: [
        {
          id: 9,
          fetch_account_id: 3,
          email: "anna@outlook.example",
          status: "ok",
          last_ok_at: now - 60,
          last_attempt_at: now - 60,
          error: null,
          error_detail: null,
          refreshing: false,
          calendars: [
            { id: 21, name: "Calendar", color: "red", visible: true, can_write: true, is_primary: true, owner: null, events: 12 },
            { id: 22, name: "Birthdays", color: "purple", visible: false, can_write: false, is_primary: false, owner: null, events: 3 },
          ],
        },
      ],
    };
    api.put.mockResolvedValue({});
    renderIt();
    const o2 = await card("Outlook");
    expect((await within(o2).findByRole("switch", { name: "Calendar" })).getAttribute("aria-checked")).toBe("true");
    expect(within(o2).getByTestId("graph-status").textContent).toMatch(/Synced/);
    const list = within(o2).getByTestId("graph-calendars");
    expect(within(list).getByText("read-only")).toBeDefined();
    fireEvent.click(within(list).getByRole("checkbox", { name: "Show Birthdays in the calendar" }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/calendar/microsoft/9/calendars/22", { visible: true }));
  });

  it("asks a Microsoft account to sign in again when calendar access is missing", async () => {
    accounts = [{ ...gmail, id: 3, name: "Outlook", host: "outlook.office365.com", username: "anna@outlook.example", auth: "microsoft" }];
    identities = [ownIdentity];
    calendars = [];
    oauth = ["microsoft"];
    graph = {
      available: true,
      accounts: [
        { id: 9, fetch_account_id: 3, email: "anna@outlook.example", status: "needs_consent", last_ok_at: null, last_attempt_at: now, error: "needs_consent", error_detail: null, refreshing: false, calendars: [] },
      ],
    };
    renderIt();
    const o = await card("Outlook");
    expect((await within(o).findByTestId("graph-status")).textContent).toMatch(/administrator's approval/);
    expect(within(o).getByRole("button", { name: "Sign in" })).toBeDefined();
  });

  it("renames an account on its card; another account's name is refused, empty names it after its address (#5)", async () => {
    api.put.mockResolvedValue({});
    renderIt();
    const g = await card("Gmail");
    fireEvent.click(within(g).getByRole("button", { name: "Rename Gmail" }));
    const panel = within(g).getByTestId("rename-panel");
    const field = within(panel).getByLabelText("Account name") as HTMLInputElement;
    expect(field.value).toBe("Gmail");

    // Work's name: two accounts would look alike.
    fireEvent.change(field, { target: { value: "work" } });
    fireEvent.click(within(panel).getByRole("button", { name: "Save" }));
    expect(within(panel).getByRole("alert").textContent).toBe("Another account already goes by this name");
    expect(api.put).not.toHaveBeenCalled();

    // The address as the name is kept as typed.
    fireEvent.change(field, { target: { value: "anna@gmail.com" } });
    fireEvent.click(within(panel).getByRole("button", { name: "Save" }));
    await waitFor(() =>
      expect(api.put).toHaveBeenCalledWith("/fetch-accounts/1", expect.objectContaining({ name: "anna@gmail.com", host: "imap.gmail.com", username: "anna@gmail.com" })),
    );
    expect(toast.success).toHaveBeenCalledWith("Renamed to anna@gmail.com");
    await waitFor(() => expect(within(g).queryByTestId("rename-panel")).toBeNull());

    // Cleared: the server names it after its address.
    fireEvent.click(within(g).getByRole("button", { name: "Rename Gmail" }));
    fireEvent.change(within(g).getByLabelText("Account name"), { target: { value: "  " } });
    fireEvent.click(within(g).getByRole("button", { name: "Save" }));
    await waitFor(() => expect(api.put).toHaveBeenLastCalledWith("/fetch-accounts/1", expect.objectContaining({ name: "" })));
  });

  it("labels two Gmail accounts by their addresses, on the cards and under Receives in (#5)", async () => {
    accounts = [gmail, { ...gmail, id: 3, username: "anna.family@gmail.com" }];
    calendars = [];
    renderIt();
    expect(await screen.findByRole("article", { name: "anna@gmail.com" })).toBeDefined();
    expect(await screen.findByRole("article", { name: "anna.family@gmail.com" })).toBeDefined();
    expect(screen.queryByRole("article", { name: "Gmail" })).toBeNull();
    const row = screen.getAllByTestId("overview-row").find((r) => r.textContent?.includes("Anna <anna@gmail.com>") || r.textContent?.startsWith("anna@gmail.com"))!;
    expect(within(row).getByTestId("route-chip").textContent).toBe("via anna@gmail.com");
    fireEvent.click(screen.getByRole("button", { name: /Add address/ }));
    const receives = within(screen.getByTestId("identity-form")).getByLabelText("Receives in") as HTMLSelectElement;
    expect(Array.from(receives.options).map((o) => o.textContent)).toEqual(["Mailbox", "anna@gmail.com", "anna.family@gmail.com"]);
  });

  it("switches receiving and sending, and sends through the account's own server", async () => {
    api.put.mockResolvedValue({});
    renderIt();
    const d = await card("Work");
    fireEvent.click(within(d).getByRole("switch", { name: "Send" }));
    await waitFor(() =>
      expect(api.put).toHaveBeenCalledWith("/fetch-accounts/2/send", { enabled: true, host: "smtp.work.example", port: 465, security: "tls" }),
    );
    fireEvent.click(within(d).getByRole("switch", { name: "Receive" }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/fetch-accounts/2", expect.objectContaining({ enabled: false, deliver_folder: "Work" })));
    const g = await card("Gmail");
    fireEvent.click(within(g).getByRole("switch", { name: "Send" }));
    // Turning off asks first, naming the addresses that lose their route.
    const confirm = within(g).getByTestId("send-off-confirm");
    expect(within(confirm).getByTestId("affected-addresses").textContent).toBe("anna@gmail.com");
    expect(api.put).not.toHaveBeenCalledWith("/fetch-accounts/1/send", expect.anything());
    fireEvent.click(within(confirm).getByRole("button", { name: "Turn off sending" }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/fetch-accounts/1/send", { enabled: false }));
  });

  it("greys out receiving for the account that is the signed-in mailbox itself", async () => {
    accounts = [gmail, { ...work, enabled: false, own_mailbox: true }];
    renderIt();
    const d = await card("Work");
    const sw = within(d).getByRole("switch", { name: "Receive" });
    expect(sw.getAttribute("aria-checked")).toBe("false");
    expect((sw as HTMLButtonElement).disabled).toBe(true);
    expect(within(d).getByText(/This is your mailbox itself/)).toBeDefined();
    // Sending stays available.
    expect((within(d).getByRole("switch", { name: "Send" }) as HTMLButtonElement).disabled).toBe(false);
  });

  it("adds mail to a calendar-only account with the chosen options, by Google or an app password", async () => {
    api.post.mockImplementation(async (path: string) => {
      if (path === "/fetch-accounts/oauth/google/start") return new Promise(() => {});
      if (path === "/fetch-accounts") return { ...gmail, id: 7, username: "anna@corp.example", send_error: null };
      throw new Error(`unexpected POST ${path}`);
    });
    oauth = ["google"];
    renderIt();
    const w = await card("anna@corp.example");
    // The switch opens the choices; nothing is connected yet.
    fireEvent.click(within(w).getByRole("switch", { name: "Receive" }));
    expect(api.post).not.toHaveBeenCalled();

    fireEvent.click(within(w).getByRole("button", { name: "Use an app password instead" }));
    fireEvent.change(within(w).getByLabelText("Password or app password"), { target: { value: "app-pass" } });
    fireEvent.click(within(w).getByRole("button", { name: "Connect mail" }));
    await waitFor(() =>
      expect(api.post).toHaveBeenCalledWith(
        "/fetch-accounts",
        expect.objectContaining({ host: "imap.gmail.com", username: "anna@corp.example", password: "app-pass", fetch_spam: true, backfill_days: 2 }),
      ),
    );
    // Connected: the panel closes. Opened again, Google is the first choice.
    await waitFor(() => expect(within(w).queryByTestId("add-mail-panel")).toBeNull());
    fireEvent.click(within(w).getByRole("switch", { name: "Receive" }));
    fireEvent.click(within(w).getByRole("button", { name: "Sign in with Google" }));
    await waitFor(() =>
      expect(api.post).toHaveBeenCalledWith(
        "/fetch-accounts/oauth/google/start",
        expect.objectContaining({ fetch_spam: true, backfill_days: 2, login_hint: "anna@corp.example", calendar: true }),
      ),
    );

  });

  it("tells when the filters decide over the chosen folder", async () => {
    accounts = [{ ...work, apply_filters: true }];
    renderIt();
    const d = await card("Work");
    expect(within(d).getByTestId("delivery-hint").textContent).toMatch(/Your filters \(Sieve\) decide/);
  });

  it("shows Add account and the calendar add buttons disabled in the public demo, with why", async () => {
    capabilities = ["demo", "smtp_default"];
    googleConfigured = false;
    accounts = [];
    calendars = [];
    renderIt();
    expect((await screen.findByTestId("demo-accounts-intro")).textContent).toBe(
      "In your own Rave you add Gmail, Outlook and other accounts here; the demo can't connect to other servers.",
    );
    const add = screen.getByRole("button", { name: /Add account/ });
    expect(add.getAttribute("aria-disabled")).toBe("true");
    const note = document.getElementById(add.getAttribute("aria-describedby")!);
    expect(note?.textContent).toBe("Not available in the demo: it can't connect to other servers");
    expect(note?.className).not.toContain("sr-only");
    fireEvent.click(add);
    expect(screen.queryByLabelText("Email address")).toBeNull();
    for (const name of [/calendar & contacts account/, /Add subscription/]) {
      const b = screen.getAllByRole("button", { name }).find((el) => el.hasAttribute("data-demo-locked"));
      expect(b?.getAttribute("aria-disabled")).toBe("true");
    }
  });

  it("labels the demo's example accounts as demo accounts, not Off, with nothing to change and no errors (#85)", async () => {
    capabilities = ["demo", "smtp_default"];
    googleConfigured = false;
    calendars = [];
    accounts = [
      { ...gmail, host: "imap.gmail.example", username: "anna@gmail.example", enabled: false, last_ok_at: null, fetched_today: 0 },
      { ...work, enabled: false, last_ok_at: null, deliver_folder: null },
    ];
    identities = [ownIdentity, { ...gmailIdentity, email: "anna@gmail.example", smtp: null }];
    renderIt();
    const g = await card("Gmail");
    expect(g.querySelector("[data-provider]")?.getAttribute("data-provider")).toBe("google");
    // Never fetched, yet their mail is in the inbox: a Demo account chip and why, not Off.
    expect(within(g).getAllByTestId("service-chip").map((c) => c.textContent)).toEqual(["Demo account"]);
    expect(within(g).queryByText("Off")).toBeNull();
    expect(within(g).getByTestId("demo-account-hint").textContent).toBe(
      "Its mail is already in the demo's inbox; the demo doesn't connect to real servers.",
    );
    expect(within(g).queryByTestId("summary-error")).toBeNull();
    expect(within(g).queryByTestId("account-status")).toBeNull();
    expect(within(g).getByText("Nothing is fetched: this account's mail is already in the demo.")).toBeTruthy();
    expect(within(g).queryByText("Fetching mail from other accounts is turned off on this server.")).toBeNull();
    // One locked "Example account" in place of the sign-in and remove buttons.
    expect(within(g).queryByRole("button", { name: /Sign-in settings/i })).toBeNull();
    expect(within(g).queryByRole("button", { name: /Remove/i })).toBeNull();
    const lock = within(g).getByTestId("demo-example-account");
    expect(lock.textContent).toBe("Example account");
    expect(lock.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(lock);
    expect(within(g).getByRole("tooltip").textContent).toBe("Not available in the demo: it can't connect to other servers");
    // The address table names the account, marked as a demo account.
    const rows = screen.getAllByTestId("overview-row");
    const gmailRow = rows.find((r) => r.textContent?.includes("anna@gmail.example"))!;
    expect(gmailRow.textContent).toContain("Gmail (demo account)");
    expect(gmailRow.textContent).not.toContain("(off)");
    expect(within(g).queryByRole("button", { name: /Fetch now|Check now/ })).toBeNull();
    expect(within(g).getByText("Google contacts are not set up on this server.")).toBeTruthy();
    expect(within(g).queryByText(/coming later/i)).toBeNull();
    // The IMAP account: where its calendars and contacts come from, the add button locked.
    const d = await card("Work");
    const cal = within(d).getByTestId("service-dav-calendar");
    expect(cal.textContent).toMatch(/come from a calendar & contacts account/);
    const add = within(cal).getByRole("button", { name: /Add calendar & contacts account/ });
    expect(add.getAttribute("aria-disabled")).toBe("true");
    expect(add.hasAttribute("data-demo-locked")).toBe(true);
    expect(within(d).queryByText(/coming later/i)).toBeNull();
  });

  it("still shows a switched-off account as Off outside the demo (#85)", async () => {
    calendars = [];
    accounts = [{ ...work, enabled: false, last_ok_at: null, deliver_folder: null }];
    renderIt();
    const d = await card("Work");
    expect(within(d).getAllByTestId("service-chip").map((c) => c.textContent)).toEqual(["Off"]);
    expect(within(d).queryByTestId("demo-account-hint")).toBeNull();
    expect(screen.queryByText(/demo account/i)).toBeNull();
  });

  it("has no demo notes outside the demo", async () => {
    renderIt();
    await card("Gmail");
    expect(screen.queryByTestId("demo-accounts-intro")).toBeNull();
    expect(document.querySelector("[data-demo-locked]")).toBeNull();
    expect(screen.getByRole("button", { name: /Add account/ }).hasAttribute("aria-disabled")).toBe(false);
  });

  it("adds an account: address, services, one sign-in", async () => {
    api.post.mockImplementation(async (path: string) => {
      if (path === "/fetch-accounts") return { ...work, id: 3, send_error: null };
      throw new Error(`unexpected POST ${path}`);
    });
    accounts = [];
    calendars = [];
    renderIt();
    fireEvent.click(await screen.findByRole("button", { name: /Add account/ }));
    fireEvent.change(screen.getByLabelText("Email address"), { target: { value: "anna@work.example" } });
    fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
    await screen.findByText(/found at the provider/);
    expect((screen.getByLabelText("Account name") as HTMLInputElement).value).toBe("Work");
    expect((screen.getByLabelText("IMAP server") as HTMLInputElement).value).toBe("imap.work.example");
    // Calendar and contacts of this provider come from a calendar & contacts account.
    expect(screen.getByRole("checkbox", { name: /Calendar/ }).hasAttribute("disabled")).toBe(true);
    expect(screen.getAllByText("through a calendar & contacts account")).toHaveLength(2);
    expect(screen.queryByText(/coming later/i)).toBeNull();
    fireEvent.change(screen.getByLabelText("Your name as sender"), { target: { value: "Anna A" } });
    fireEvent.change(screen.getByLabelText("Deliver to folder"), { target: { value: "\u0000new" } });
    fireEvent.change(screen.getByLabelText("Folder name"), { target: { value: "Work" } });
    fireEvent.blur(screen.getByLabelText("Folder name"));
    fireEvent.change(screen.getByLabelText("Password or app password"), { target: { value: "secret" } });
    fireEvent.click(screen.getByRole("button", { name: /^Add account$/ }));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/fetch-accounts", expect.anything()));
    expect(api.post.mock.calls[0][1]).toMatchObject({
      name: "Work",
      host: "imap.work.example",
      username: "anna@work.example",
      password: "secret",
      enabled: true,
      send: true,
      sender_name: "Anna A",
      deliver_folder: "Work",
    });
    await waitFor(() => expect(toast.success).toHaveBeenCalled());
  });

  it("signs in with Google once for mail and calendar", async () => {
    oauth = ["google"];
    accounts = [];
    calendars = [];
    api.post.mockResolvedValue({ url: "https://accounts.google.com/o/oauth2/v2/auth?x=1" });
    const assign = vi.fn();
    const loc = window.location;
    Object.defineProperty(window, "location", { configurable: true, value: { ...loc, search: "", set href(v: string) { assign(v); } } });
    try {
      renderIt();
      fireEvent.click(await screen.findByRole("button", { name: /Add account/ }));
      fireEvent.change(screen.getByLabelText("Email address"), { target: { value: "anna@gmail.com" } });
      fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
      await screen.findByText(/One sign-in gives Rave access to both/);
      expect(screen.queryByLabelText("Password or app password")).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: /Sign in with Google/ }));
      await waitFor(() => expect(assign).toHaveBeenCalledWith("https://accounts.google.com/o/oauth2/v2/auth?x=1"));
      expect(api.post).toHaveBeenCalledWith(
        "/fetch-accounts/oauth/google/start",
        expect.objectContaining({ name: "Gmail", receive: true, send: true, calendar: true, login_hint: "anna@gmail.com" }),
      );
    } finally {
      Object.defineProperty(window, "location", { configurable: true, value: loc });
    }
  });

  it("Google Tasks: switched on asks Google for the Tasks scope when it is missing; off asks to keep the tasks", async () => {
    api.put.mockResolvedValueOnce({ tasks: { enabled: true, status: "needs_scope", error: null, last_ok_at: null, lists: [] }, needs_scope: true });
    api.get.mockImplementation(async (path: string) => {
      if (path === "/health") return { status: "ok", capabilities };
      if (path === "/account/export-notice") return { exportedAt };
      if (path === "/fetch-accounts") return { accounts, lmtp: true, allow_plain: false, oauth };
      if (path === "/identities") return { identities };
      if (path === "/calendar/google") return { configured: true, accounts: calendars };
      if (path === "/calendar/microsoft") return graph;
      if (path.startsWith("/calendar/google/connect")) return { url: "https://accounts.google.com/o/oauth2/v2/auth?tasks=1" };
      throw new Error(`unexpected GET ${path}`);
    });
    const assign = vi.fn();
    const loc = window.location;
    Object.defineProperty(window, "location", { configurable: true, value: { ...loc, search: "", set href(v: string) { assign(v); } } });
    try {
      const view = renderIt();
      const g = await card("Gmail");
      const sw = within(g).getByRole("switch", { name: "Tasks" });
      expect(sw.getAttribute("aria-checked")).toBe("false");
      fireEvent.click(sw);
      await waitFor(() => expect(api.put).toHaveBeenCalledWith("/tasks/google/5", { enabled: true }));
      await waitFor(() => expect(api.get).toHaveBeenCalledWith("/calendar/google/connect?hint=anna%40gmail.com&tasks=1"));
      await waitFor(() => expect(assign).toHaveBeenCalledWith("https://accounts.google.com/o/oauth2/v2/auth?tasks=1"));
      view.unmount();

      calendars = [
        {
          ...gmailCalendar,
          tasks_scope: true,
          tasks: { enabled: true, status: "ok", error: null, last_ok_at: null, lists: [{ id: 41, name: "My Tasks", tasks: 2, enabled: true }] },
        },
        workCalendar,
      ];
      api.put.mockResolvedValue({});
      renderIt();
      const g2 = await card("Gmail");
      expect(within(g2).getByText("Google Tasks keep a due date without a time, and no priority or reminders: those are not offered for Google lists.")).toBeDefined();
      fireEvent.click(within(g2).getByRole("switch", { name: "Tasks" }));
      const choice = within(g2).getByTestId("detach-choice");
      expect((within(choice).getByRole("radio", { name: /Keep the tasks in Rave/ }) as HTMLInputElement).checked).toBe(true);
      fireEvent.click(within(choice).getByRole("button", { name: "Stop syncing" }));
      await waitFor(() => expect(api.put).toHaveBeenCalledWith("/tasks/google/5", { enabled: false, keep: true }));
    } finally {
      Object.defineProperty(window, "location", { configurable: true, value: loc });
    }
  });

  it("Google Tasks: an API not enabled in the Cloud project links to the console page that enables it", async () => {
    const url = "https://console.developers.google.com/apis/api/tasks.googleapis.com/overview?project=123456789012";
    const disabled = {
      enabled: true,
      status: "error" as const,
      error: `Google Tasks API is not enabled in the Google Cloud project; enable it at ${url}`,
      error_code: "api_disabled",
      error_detail: url,
      last_ok_at: null,
      lists: [],
    };
    calendars = [{ ...gmailCalendar, tasks_scope: true, tasks: disabled }, workCalendar];
    const view = renderIt();
    const g = await card("Gmail");
    const link = within(g).getByRole("link", { name: "enable the Tasks API" });
    expect(link.getAttribute("href")).toBe(url);
    expect(link.getAttribute("target")).toBe("_blank");
    expect(link.getAttribute("rel")).toContain("noopener");
    expect(within(g).getByRole("status").textContent).toContain("the Tasks API is not enabled in its Google Cloud project");
    view.unmount();

    // A link to anywhere else is not shown; the plain error is.
    calendars = [{ ...gmailCalendar, tasks_scope: true, tasks: { ...disabled, error: "Google task lists: refused (403)", error_detail: "https://evil.example/x" } }, workCalendar];
    renderIt();
    const g2 = await card("Gmail");
    expect(within(g2).queryByRole("link", { name: "enable the Tasks API" })).toBeNull();
    expect(within(g2).getByText("Tasks not synced: Google task lists: refused (403)")).toBeDefined();
  });

  it("Google Contacts: switched on asks Google for the contacts scope when it is missing", async () => {
    api.put.mockResolvedValueOnce({ contacts: { enabled: true, status: "needs_scope", error: null, last_ok_at: null }, needs_scope: true });
    const base = api.get.getMockImplementation()!;
    api.get.mockImplementation(async (path: string) =>
      path.startsWith("/calendar/google/connect") ? { url: "https://accounts.google.com/o/oauth2/v2/auth?contacts=1" } : base(path),
    );
    const assign = vi.fn();
    const loc = window.location;
    Object.defineProperty(window, "location", { configurable: true, value: { ...loc, search: "", set href(v: string) { assign(v); } } });
    try {
      renderIt();
      const g = await card("Gmail");
      const sw = within(within(g).getByTestId("service-google-contacts")).getByRole("switch", { name: "Contacts" });
      expect(sw.getAttribute("aria-checked")).toBe("false");
      expect(within(g).getByText("Show this account's Google Contacts in Rave")).toBeDefined();
      fireEvent.click(sw);
      await waitFor(() => expect(api.put).toHaveBeenCalledWith("/contacts/google/5", { enabled: true }));
      await waitFor(() => expect(api.get).toHaveBeenCalledWith("/calendar/google/connect?hint=anna%40gmail.com&contacts=1"));
      await waitFor(() => expect(assign).toHaveBeenCalledWith("https://accounts.google.com/o/oauth2/v2/auth?contacts=1"));
    } finally {
      Object.defineProperty(window, "location", { configurable: true, value: loc });
    }
  });

  it("Google Contacts: the first sync's summary until dismissed, the book, and off asks to keep the contacts", async () => {
    calendars = [
      {
        ...gmailCalendar,
        contacts_scope: true,
        contacts: {
          enabled: true,
          status: "ok",
          error: null,
          last_ok_at: null,
          book: { id: 9, name: "My Contacts", contacts: 2152, can_write: true, enabled: true },
          summary: { linked: 1840, added: 312 },
        },
      },
      workCalendar,
    ];
    api.put.mockResolvedValue({});
    api.del.mockResolvedValue({ status: "ok" });
    renderIt();
    const g = await card("Gmail");
    const row = within(g).getByTestId("service-google-contacts");
    expect(within(row).getByTestId("google-contacts-summary").textContent).toBe("First sync: 1,840 linked to your contacts, 312 added.");
    expect(within(row).getByTestId("google-contacts-book").textContent).toBe("My Contacts: 2,152 contacts");
    fireEvent.click(within(row).getByRole("button", { name: "Dismiss" }));
    await waitFor(() => expect(api.del).toHaveBeenCalledWith("/contacts/google/5/summary"));

    fireEvent.click(within(row).getByRole("switch", { name: "Contacts" }));
    const choice = within(row).getByTestId("detach-choice");
    expect(within(choice).getByText("Stop syncing the contacts of anna@gmail.com?")).toBeDefined();
    expect((within(choice).getByRole("radio", { name: /Keep the contacts in Rave/ }) as HTMLInputElement).checked).toBe(true);
    fireEvent.click(within(choice).getByRole("radio", { name: /Remove them from Rave/ }));
    fireEvent.click(within(choice).getByRole("button", { name: "Stop syncing" }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/contacts/google/5", { enabled: false, keep: false }));
  });

  it("Google Contacts: a People API not enabled in the Cloud project links to the console page that enables it", async () => {
    const url = "https://console.developers.google.com/apis/api/people.googleapis.com/overview?project=123456789012";
    calendars = [
      {
        ...gmailCalendar,
        contacts_scope: true,
        contacts: { enabled: true, status: "error", error: `People API is not enabled in the Google Cloud project; enable it at ${url}`, error_code: "api_disabled", error_detail: url, last_ok_at: null },
      },
      workCalendar,
    ];
    renderIt("sv");
    const g = await card("Gmail");
    const row = within(g).getByTestId("service-google-contacts");
    const link = within(row).getByRole("link", { name: "aktivera People API" });
    expect(link.getAttribute("href")).toBe(url);
    expect(link.getAttribute("rel")).toContain("noopener");
  });

  it("removing a Google account asks whether its synced contacts stay in Rave", async () => {
    calendars = [{ ...gmailCalendar, contacts_scope: true, contacts: { enabled: true, status: "ok", error: null, last_ok_at: null } }, workCalendar];
    api.del.mockResolvedValue({ deleted: true });
    renderIt();
    const g = await card("Gmail");
    fireEvent.click(within(g).getByRole("button", { name: "Remove Gmail" }));
    const panel = within(g).getByTestId("remove-panel");
    expect(within(panel).queryByTestId("remove-contacts-choice")).toBeNull();
    fireEvent.click(within(panel).getByRole("radio", { name: /Disconnect/ }));
    const choice = within(panel).getByTestId("remove-contacts-choice");
    expect((within(choice).getByRole("radio", { name: "Keep the contacts in Rave" }) as HTMLInputElement).checked).toBe(true);
    fireEvent.click(within(choice).getByRole("radio", { name: "Remove them from Rave (they stay at Google)" }));
    fireEvent.click(within(panel).getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(api.del).toHaveBeenCalledWith("/fetch-accounts/1?identity=keep&calendar=disconnect&contacts=remove"));
  });

  it("asks what to do with the identity and calendar when removing, keeping mail", async () => {
    api.del.mockResolvedValue({ deleted: true });
    renderIt();
    const g = await card("Gmail");
    fireEvent.click(within(g).getByRole("button", { name: "Remove Gmail" }));
    const panel = within(g).getByTestId("remove-panel");
    expect(panel.textContent).toMatch(/Mail already fetched stays in your mailbox/);
    // Its address sends through it: it would lose its route, unless deleted too.
    expect(within(panel).getByTestId("remove-routes").textContent).toMatch(/anna@gmail.com/);
    fireEvent.click(within(panel).getByLabelText("Delete it"));
    expect(within(panel).queryByTestId("remove-routes")).toBeNull();
    fireEvent.click(within(panel).getByLabelText("Disconnect the calendar too"));
    fireEvent.click(within(panel).getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(api.del).toHaveBeenCalledWith("/fetch-accounts/1?identity=delete&calendar=disconnect"));
  });

  it("previews a cleanup at the source", async () => {
    api.post.mockResolvedValue({ trash: "[Gmail]/Trash", folders: [], by_ledger: 120, by_local: 30, kept: 0, not_delivered: 0, kept_examples: [], capped: false, moved: 0 });
    renderIt();
    const g = await card("Gmail");
    fireEvent.click(within(g).getByRole("button", { name: "Preview cleanup" }));
    const plan = await within(g).findByTestId("cleanup-plan");
    expect(api.post).toHaveBeenCalledWith("/fetch-accounts/1/cleanup", { days: 7, execute: false });
    expect(plan.textContent).toContain("150 messages older than 7 days would move to [Gmail]/Trash.");
  });

  it("says which fetched mail stays because its copy here is missing", async () => {
    api.post.mockResolvedValue({
      trash: "[Gmail]/Trash",
      folders: [],
      by_ledger: 5,
      by_deleted: 2,
      by_local: 1,
      kept: 2,
      not_delivered: 0,
      missing_here: 2,
      kept_examples: [
        { folder: "[Gmail]/All Mail", date: "", from: "a@x", subject: "Gone", reason: "missing_here", detail: null },
        { folder: "[Gmail]/All Mail", date: "", from: "b@x", subject: "Elsewhere", reason: "deleted_elsewhere", detail: null },
      ],
      capped: false,
      moved: 0,
    });
    renderIt();
    const g = await card("Gmail");
    fireEvent.click(within(g).getByRole("button", { name: "Preview cleanup" }));
    const plan = await within(g).findByTestId("cleanup-plan");
    expect(plan.textContent).toContain("8 messages older than 7 days would move to [Gmail]/Trash.");
    expect(plan.textContent).toContain("Fetched by Rave and deleted here: 2.");
    expect(plan.textContent).toContain("2 of them were fetched but are no longer here and were not deleted here, so they stay.");
    expect(plan.textContent).toContain("Gone — a@x ([Gmail]/All Mail): fetched, but missing here");
    expect(plan.textContent).toContain("fetched, then deleted by another mail program (not from the Trash)");
  });

  it("turns on deleting at the source, with the Trash as an extra opt-in", async () => {
    api.put.mockResolvedValue({});
    renderIt();
    const d = await card("Work");
    const on = within(d).getByRole("checkbox", { name: "Delete at the source what I delete here" });
    expect(on.getAttribute("aria-checked")).toBe("false");
    expect(within(d).queryByRole("checkbox", { name: "Also when I move it to the Trash here" })).toBeNull();
    // Cleanup by age is off: no cleanup preview either.
    expect(within(d).queryByRole("button", { name: /Preview/ })).toBeNull();
    fireEvent.click(on);
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/fetch-accounts/2", expect.objectContaining({ mirror_deletes: "deleted", cleanup_days: null })));
  });

  it("offers the Trash level and previews the deletions that go at the source", async () => {
    accounts = [gmail, { ...work, mirror_deletes: "deleted" }];
    api.put.mockResolvedValue({});
    api.post.mockResolvedValue({
      trash: null,
      folders: [],
      by_ledger: 0,
      by_local: 0,
      kept: 0,
      not_delivered: 0,
      kept_examples: [],
      capped: false,
      moved: 0,
      mirror: {
        level: "deleted",
        trash: "Deleted Items",
        deleted: 2,
        trashed: 0,
        gone: 1,
        different: 0,
        still_here: 0,
        items: [{ folder: "INBOX", date: "", from: "carol@example.com", subject: "Lunch", reason: "deleted" }],
        capped: false,
        moved: 0,
      },
    });
    renderIt();
    const d = await card("Work");
    expect(within(d).getByTestId("delivery-hint").textContent).toMatch(/goes to the account's trash on the next run, whatever its age/);
    // Only the preview: the deletions go by themselves, and cleanup by age is off.
    expect(within(d).queryByRole("button", { name: "Clean up now" })).toBeNull();
    fireEvent.click(within(d).getByRole("button", { name: "Preview deletions at the source" }));
    const plan = await within(d).findByTestId("mirror-plan");
    expect(api.post).toHaveBeenCalledWith("/fetch-accounts/2/cleanup", { days: 7, execute: false, mirror_only: true });
    expect(plan.textContent).toContain("2 messages deleted here go to Deleted Items on the next run.");
    expect(plan.textContent).toContain("Deleted for good: 2, in the Trash: 0.");
    expect(plan.textContent).toContain("1 is already gone at the source.");
    expect(plan.textContent).toContain("Lunch — carol@example.com: deleted for good here");
    expect(within(d).queryByTestId("cleanup-plan")).toBeNull();

    const trash = within(d).getByRole("checkbox", { name: "Also when I move it to the Trash here" });
    expect(trash.getAttribute("aria-checked")).toBe("false");
    fireEvent.click(trash);
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/fetch-accounts/2", expect.objectContaining({ mirror_deletes: "trash" })));
  });

  it("says why deletions are not passed on at the source, and never offers to delete outright", async () => {
    accounts = [gmail, { ...work, mirror_deletes: "deleted", mirror_blocked: "no_move" }];
    api.post.mockResolvedValue({
      trash: null,
      blocked: null,
      folders: [],
      by_ledger: 0,
      by_local: 0,
      kept: 0,
      not_delivered: 0,
      kept_examples: [],
      capped: false,
      moved: 0,
      mirror: { level: "deleted", trash: null, blocked: "no_trash", deleted: 0, trashed: 0, gone: 0, different: 0, still_here: 0, items: [], capped: false, moved: 0 },
    });
    renderIt();
    const d = await card("Work");
    expect(within(d).getByTestId("mirror-blocked").textContent).toMatch(/neither MOVE nor UIDPLUS/);
    expect(within(d).getByTestId("delivery-hint").textContent).toMatch(/already in the Trash here when this is turned on stays at the source/);
    fireEvent.click(within(d).getByRole("button", { name: "Preview deletions at the source" }));
    const plan = await within(d).findByTestId("mirror-plan");
    expect(plan.textContent).toMatch(/no folder marked as its trash, and mail there is never deleted outright/);
    expect(plan.textContent).not.toMatch(/will be deleted/);
  });

  it("lets the user pick the trash folder at the source when the server marks none, after confirming", async () => {
    accounts = [gmail, { ...work, mirror_deletes: "deleted", mirror_blocked: "no_trash" }];
    const base = api.get.getMockImplementation()!;
    api.get.mockImplementation(async (path: string) =>
      path === "/fetch-accounts/2/trash-folders"
        ? {
            marked: null,
            picked: null,
            picked_present: false,
            folders: [
              { name: "Papierkorb", likely: true },
              { name: "Gel&APY-scht", likely: true },
              { name: "Projects", likely: false },
            ],
          }
        : base(path),
    );
    api.put.mockResolvedValue({ trash_folder: "Gel&APY-scht" });
    renderIt();
    const d = await card("Work");
    const section = within(d).getByTestId("trash-folder");
    expect(section.textContent).toMatch(/marks no folder as its trash/);
    fireEvent.click(within(section).getByRole("button", { name: "Choose trash folder" }));
    const select = (await within(section).findByRole("combobox", { name: "Trash folder at the source" })) as HTMLSelectElement;
    // Likely trash folders first, names decoded; the first of them preselected.
    expect(Array.from(select.querySelectorAll("optgroup")).map((g) => g.label)).toEqual(["Likely trash folders", "Other folders"]);
    expect(Array.from(select.options).map((o) => o.textContent)).toEqual(["Papierkorb", "Gelöscht", "Projects"]);
    expect(select.value).toBe("Papierkorb");
    fireEvent.change(select, { target: { value: "Gel&APY-scht" } });

    // Cancelling the question changes nothing.
    fireEvent.click(within(section).getByRole("button", { name: "Use as trash" }));
    expect(await answerConfirm("Cancel")).toMatch(/will be moved to Gelöscht at the source\. It is never deleted outright/);
    expect(api.put).not.toHaveBeenCalled();

    fireEvent.click(within(section).getByRole("button", { name: "Use as trash" }));
    await answerConfirm("Use as trash");
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/fetch-accounts/2/trash-folder", { folder: "Gel&APY-scht" }));
  });

  it("hides the trash folder choice when the server marks one, and says when the picked one is gone", async () => {
    accounts = [gmail, { ...work, mirror_deletes: "deleted", mirror_blocked: "trash_missing", trash_folder: "Old" }];
    const base = api.get.getMockImplementation()!;
    api.get.mockImplementation(async (path: string) =>
      path === "/fetch-accounts/2/trash-folders"
        ? { marked: "Trash", picked: "Old", picked_present: false, folders: [{ name: "Old", likely: false }] }
        : base(path),
    );
    renderIt();
    const d = await card("Work");
    expect(within(d).getByTestId("mirror-blocked").textContent).toMatch(/picked as the account's trash is gone there/);
    const section = within(d).getByTestId("trash-folder");
    expect(section.textContent).toMatch(/The folder picked as the trash, Old, is gone at the source/);
    fireEvent.click(within(section).getByRole("button", { name: "Change trash folder" }));
    expect((await within(section).findByTestId("trash-marked")).textContent).toMatch(/marks Trash as its trash: that one is used/);
    expect(within(section).queryByRole("combobox")).toBeNull();
    // Forgetting needs no question: nothing is moved anywhere new.
    api.put.mockResolvedValue({ trash_folder: null });
    fireEvent.click(within(section).getByRole("button", { name: "Cancel" }));
    fireEvent.click(within(section).getByRole("button", { name: "Forget" }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/fetch-accounts/2/trash-folder", { folder: null }));
  });

  it("offers no trash folder choice while nothing is blocked", async () => {
    accounts = [gmail, { ...work, mirror_deletes: "deleted" }];
    renderIt();
    const d = await card("Work");
    expect(within(d).queryByTestId("trash-folder")).toBeNull();
  });

  it("says how a sign-in went when the provider sends the browser back", async () => {
    window.history.replaceState(null, "", "/mail?fetch_oauth=imap#/settings/accounts");
    renderIt();
    await waitFor(() => expect(toast.error).toHaveBeenCalledWith(expect.stringMatching(/refused IMAP access/)));
    expect(window.location.search).toBe("");
    window.history.replaceState(null, "", "/mail?google=connected#/settings/accounts");
    renderIt();
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith(expect.stringMatching(/Google account connected/)));
  });

  it("names the Google account and what the connect turned on", async () => {
    window.history.replaceState(null, "", "/mail?google=connected&account=anna%40example.com&connected=calendar%2Cdrive#/settings/accounts");
    renderIt();
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith("anna@example.com connected: calendars and Google Drive"));
    expect(window.location.search).toBe("");
    toast.success.mockClear();
    window.history.replaceState(null, "", "/mail?google=connected&account=anna%40example.com&connected=contacts#/settings/accounts");
    renderIt();
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith("anna@example.com connected: contacts"));
    // A Drive connect started in Files is announced there, not here.
    toast.success.mockClear();
    window.history.replaceState(null, "", "/mail?google=connected&account=anna%40example.com&connected=drive&google_for=files-import#/files");
    renderIt();
    await new Promise((r) => setTimeout(r, 50));
    expect(toast.success).not.toHaveBeenCalled();
    window.history.replaceState(null, "", "/");
  });

  it("speaks Swedish", async () => {
    renderIt("sv");
    const g = await card("Gmail");
    expect(within(g).getAllByTestId("service-chip").map((c) => c.textContent)).toEqual(["Tar emot", "Skickar", "Kalender"]);
    expect(within(g).getByText(/3 meddelanden i dag/)).toBeDefined();
    expect(within(g).getByTestId("address-summary").textContent).toMatch(/^1 adress/);
    // A Google account's contacts sync with Google; others' come from a calendar & contacts account.
    expect(within(g).getByText("Visa kontots Google-kontakter i Rave")).toBeDefined();
    const d = await card("Work");
    expect(within(d).getAllByText("Kalender- och kontaktkonton (CalDAV/CardDAV) är inte inställda på den här servern.")).toHaveLength(2);
    expect(within(d).getByText(/Hämtad e-post läggs direkt i den här mappen/)).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: /Lägg till konto/ }));
    expect(screen.getByRole("button", { name: /Fortsätt/ })).toBeDefined();
  });
  describe("the overview and the addresses", () => {
    const mailgun = { mode: "custom" as const, account_id: null, host: "smtp.mailgun.org", port: 587, security: "starttls" as const, username: "postmaster@mg.example", has_password: true };
    const info: Identity = { ...ownIdentity, id: 12, email: "info@here.example", display_name: "", is_default: false, signature_html: "", reply_to: "support@here.example", smtp: mailgun };
    // An alias of the Gmail account that goes out through Mailgun.
    const news: Identity = { ...gmailIdentity, id: 13, email: "news@gmail.com", signature_html: "", smtp: mailgun };

    beforeEach(() => {
      identities = [gmailIdentity, ownIdentity, info, news];
    });

    const rowOf = (email: string) =>
      screen.getAllByTestId("overview-row").find((r) => r.textContent?.includes(email))!;

    it("offers a one-off check on the status line of a receiving account", async () => {
      api.post.mockResolvedValue({ fetched: 2 });
      renderIt();
      const g = await card("Gmail");
      const status = within(g).getByTestId("account-status");
      fireEvent.click(within(status).getByRole("button", { name: "Check now" }));
      await waitFor(() => expect(api.post).toHaveBeenCalledWith("/fetch-accounts/1/fetch", {}));
      expect(within(g).queryByRole("button", { name: "Fetch now" })).toBeNull();
    });

    it("lists every address with where it arrives, how it sends, its signature and Reply-To", async () => {
      renderIt();
      const table = await screen.findByTestId("accounts-overview");
      const rows = within(table).getAllByTestId("overview-row");
      // The default address first, with its star.
      expect(rows[0].textContent).toContain("anna@here.example");
      expect(within(rows[0]).getByLabelText("Default address")).toBeDefined();
      expect(within(rowOf("anna@here.example")).getByTestId("route-chip").textContent).toBe("via this server");
      expect(within(rowOf("anna@gmail.com")).getByTestId("route-chip").textContent).toBe("via Gmail");
      // Short in the table, the server and login on hover.
      const mailgunChip = within(rowOf("info@here.example")).getByTestId("route-chip");
      expect(mailgunChip.textContent).toBe("via Mailgun");
      expect(mailgunChip.getAttribute("title")).toBe("via smtp.mailgun.org (postmaster@mg.example)");
      expect(rowOf("anna@gmail.com").textContent).toContain("Gmail");
      expect(rowOf("anna@here.example").textContent).toContain("Mailbox");
      expect(rowOf("anna@gmail.com").textContent).toContain("/Anna");
      expect(rowOf("info@here.example").textContent).toContain("none");
      expect(rowOf("info@here.example").textContent).toContain("support@here.example");
      // The address opens its form, the chip the Send-through form, in place.
      fireEvent.click(within(rowOf("info@here.example")).getByRole("button", { name: "Edit info@here.example" }));
      expect(within(table).getByTestId("identity-form")).toBeDefined();
      fireEvent.click(within(rowOf("info@here.example")).getByTestId("route-chip"));
      expect(within(table).getByTestId("send-through")).toBeDefined();
      expect(within(table).queryByTestId("identity-form")).toBeNull();
    });

    it("groups addresses on one Mailgun login into one outgoing server, used by both", async () => {
      renderIt();
      const server = await closedCard("Mailgun");
      expect(server.textContent).toContain("smtp.mailgun.org · login postmaster@mg.example");
      expect(within(server).getByTestId("used-by").textContent).toBe("Used by:info@here.example,news@gmail.com");
      expect(screen.getAllByRole("article", { name: "Mailgun" })).toHaveLength(1);
      // Following a link points at the address's row in the table on top; no card opens for it.
      const g = await closedCard("Gmail");
      expect(isOpen(g)).toBe(false);
      fireEvent.click(within(server).getByRole("button", { name: "news@gmail.com" }));
      const row = document.getElementById("address-13")!;
      expect(screen.getByTestId("accounts-overview").contains(row)).toBe(true);
      await waitFor(() => expect(row.classList.contains("settings-flash")).toBe(true));
      expect(isOpen(g)).toBe(false);
    });

    it("counts an alias on its own account's card and manages it in the table, with a chip for its route", async () => {
      renderIt();
      const g = await card("Gmail");
      // The card counts its addresses; they are listed only in the table on top.
      expect(within(g).getByTestId("address-summary").textContent).toMatch(/2 addresses.*1 via Mailgun/);
      expect(within(g).queryByText(/news@gmail.com/)).toBeNull();
      const m = await card("Mailbox");
      expect(within(m).getByTestId("address-summary").textContent).toMatch(/2 addresses.*1 via Mailgun/);
      expect(within(m).queryByText(/info@here.example/)).toBeNull();
      const row = rowOf("news@gmail.com");
      expect(row.textContent).toContain("Gmail");
      expect(within(row).getByTestId("route-chip").textContent).toBe("via Mailgun");
      // The chip opens the Send-through form in place.
      fireEvent.click(within(row).getByTestId("route-chip"));
      expect(within(screen.getByTestId("accounts-overview")).getByTestId("send-through")).toBeDefined();
    });

    it("links a card's address count to the table on top", async () => {
      renderIt();
      const g = await card("Gmail");
      const link = within(g).getByRole("button", { name: /2 addresses.*Show in the address table/ });
      fireEvent.click(link);
      const section = document.getElementById("setting-accounts-overview")!;
      expect(section.contains(screen.getByTestId("accounts-overview"))).toBe(true);
      await waitFor(() => expect(section.classList.contains("settings-flash")).toBe(true));
    });

    it("deletes an address from its form in the table, after asking", async () => {
      api.del.mockResolvedValue({ status: "deleted" });
      renderIt();
      await screen.findByTestId("accounts-overview");
      fireEvent.click(within(rowOf("info@here.example")).getByRole("button", { name: "Edit info@here.example" }));
      const form = screen.getByTestId("identity-form");
      fireEvent.click(within(form).getByRole("button", { name: "Delete info@here.example" }));
      expect(await answerConfirm("Delete")).toContain("info@here.example");
      await waitFor(() => expect(api.del).toHaveBeenCalledWith("/identities/12"));
      await waitFor(() => expect(screen.queryByTestId("identity-form")).toBeNull());
      // An alias of a connected account is deleted the same way.
      fireEvent.click(within(rowOf("news@gmail.com")).getByRole("button", { name: "Edit news@gmail.com" }));
      fireEvent.click(within(screen.getByTestId("identity-form")).getByRole("button", { name: "Delete news@gmail.com" }));
      await answerConfirm("Delete");
      await waitFor(() => expect(api.del).toHaveBeenCalledWith("/identities/13"));
    });

    it("keeps the default address and a connected account's own address", async () => {
      renderIt();
      await screen.findByTestId("accounts-overview");
      // The default: the button says why, and nothing is asked or deleted.
      fireEvent.click(within(rowOf("anna@here.example")).getByRole("button", { name: "Edit anna@here.example" }));
      const button = within(screen.getByTestId("identity-form")).getByRole("button", { name: "Delete anna@here.example" });
      expect(button.getAttribute("aria-disabled")).toBe("true");
      expect(button.getAttribute("title")).toBe("Cannot delete default identity");
      fireEvent.click(button);
      expect(toast.error).toHaveBeenCalledWith("Cannot delete the default identity");
      // The account's own address goes with the account: no Delete.
      fireEvent.click(within(rowOf("anna@gmail.com")).getByRole("button", { name: "Edit anna@gmail.com" }));
      expect(within(screen.getByTestId("identity-form")).queryByRole("button", { name: /Delete/ })).toBeNull();
      expect(screen.queryByRole("alertdialog")).toBeNull();
      expect(api.del).not.toHaveBeenCalled();
    });

    it("says an address cannot send yet when this server has no outgoing server", async () => {
      capabilities = ["fetch_accounts", "identity_smtp"];
      renderIt();
      await screen.findByTestId("accounts-overview");
      await waitFor(() => expect(within(rowOf("anna@here.example")).getByTestId("route-chip").textContent).toBe("cannot send yet"));
      expect(within(rowOf("anna@here.example")).getByTestId("route-chip").getAttribute("data-route")).toBe("none");
      // The Send-through form does not offer this server then.
      fireEvent.click(within(rowOf("anna@here.example")).getByTestId("route-chip"));
      const form = screen.getByTestId("send-through");
      expect(within(form).queryByRole("option", { name: /This server's mail server/ })).toBeNull();
    });

    it("lists every address routed through an account before turning sending off", async () => {
      capabilities = ["fetch_accounts", "identity_smtp"];
      const through = { ...gmailIdentity.smtp! };
      identities = [gmailIdentity, { ...ownIdentity, smtp: through }, news];
      renderIt();
      const g = await card("Gmail");
      fireEvent.click(within(g).getByRole("switch", { name: "Send" }));
      const confirm = within(g).getByTestId("send-off-confirm");
      expect(within(confirm).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["anna@gmail.com", "anna@here.example"]);
      expect(confirm.textContent).toMatch(/cannot send until you choose another route/);
      fireEvent.click(within(confirm).getByRole("button", { name: "Cancel" }));
      expect(within(g).queryByTestId("send-off-confirm")).toBeNull();
      expect(api.put).not.toHaveBeenCalled();
    });
  });

  describe("cards that open and close", () => {
    it("opens all cards when there are two or fewer", async () => {
      accounts = [gmail];
      calendars = [];
      renderIt();
      expect(isOpen(await closedCard("Mailbox"))).toBe(true);
      expect(isOpen(await closedCard("Gmail"))).toBe(true);
    });

    it("closes them when there are more, and remembers the ones opened on this device", async () => {
      const first = renderIt();
      const g = await closedCard("Gmail");
      expect(isOpen(g)).toBe(false);
      expect(within(g).queryByTestId("card-body")?.childElementCount).toBe(0);
      // The disclosure is the title, inside the heading; actions are beside it.
      const button = disclosure(g);
      expect(button.closest("h3")).not.toBeNull();
      expect(document.getElementById(button.getAttribute("aria-controls")!)?.hidden).toBe(true);
      expect(button.contains(within(g).getByRole("button", { name: "Remove Gmail" }))).toBe(false);
      fireEvent.click(button);
      expect(isOpen(g)).toBe(true);
      first.unmount();
      renderIt();
      expect(isOpen(await closedCard("Gmail"))).toBe(true);
      expect(isOpen(await closedCard("Work"))).toBe(false);
    });

    it("opens a card once for a new problem, not again for the same one", async () => {
      accounts = [{ ...gmail, last_error: "Login failed", last_error_code: "FETCH_AUTH_FAILED", last_error_at: now }, work];
      const first = renderIt();
      const g = await closedCard("Gmail");
      await waitFor(() => expect(isOpen(g)).toBe(true));
      expect(within(g).getAllByTestId("service-chip")[0].textContent).toBe("Receiving failed");
      expect(within(g).getByTestId("summary-error").textContent).toBe("Login failed");
      fireEvent.click(disclosure(g));
      first.unmount();
      const second = renderIt();
      expect(isOpen(await closedCard("Gmail"))).toBe(false);
      second.unmount();
      accounts = [{ ...gmail, last_error: "Server not found", last_error_code: "SERVER_UNREACHABLE", last_error_at: now }, work];
      renderIt();
      const again = await closedCard("Gmail");
      await waitFor(() => expect(isOpen(again)).toBe(true));
    });

    it("opens a just-added account", async () => {
      const first = renderIt();
      await closedCard("Gmail");
      await waitFor(() => expect(localStorage.getItem(CARDS_STORAGE_KEY)).toContain("mail-2"));
      first.unmount();
      accounts = [gmail, work, { ...work, id: 3, name: "Club", username: "anna@club.example" }];
      renderIt();
      const club = await closedCard("Club");
      await waitFor(() => expect(isOpen(club)).toBe(true));
      expect(isOpen(await closedCard("Work"))).toBe(false);
    });

    it("opens the account a provider's sign-in came back for", async () => {
      window.history.replaceState(null, "", "/mail?fetch_oauth=connected#/settings/accounts");
      renderIt();
      const w = await closedCard("Work");
      await waitFor(() => expect(isOpen(w)).toBe(true));
      expect(isOpen(await closedCard("Gmail"))).toBe(false);
    });

    it("opens a closed card that a search result points into", async () => {
      renderIt();
      const m = await closedCard("Mailbox");
      expect(isOpen(m)).toBe(false);
      act(() => useSettingsTarget.getState().request("setting-mailbox"));
      await waitFor(() => expect(isOpen(m)).toBe(true));
      // An address is a row of the table on top: no card has to open for it.
      const g = await closedCard("Gmail");
      act(() => useSettingsTarget.getState().request("address-10"));
      expect(screen.getByTestId("accounts-overview").contains(document.getElementById("address-10"))).toBe(true);
      expect(isOpen(g)).toBe(false);
    });

    it("works without storage", async () => {
      const spy = vi.spyOn(Storage.prototype, "getItem").mockImplementation(() => {
        throw new Error("blocked");
      });
      const set = vi.spyOn(Storage.prototype, "setItem").mockImplementation(() => {
        throw new Error("blocked");
      });
      try {
        renderIt();
        const g = await closedCard("Gmail");
        fireEvent.click(disclosure(g));
        expect(isOpen(g)).toBe(true);
      } finally {
        spy.mockRestore();
        set.mockRestore();
      }
    });
  });

  describe("the mailbox", () => {
    const mailboxIdentities: Identity[] = [
      { ...ownIdentity, id: 1, display_name: "Anna", signature_html: "", is_default: true },
      { ...ownIdentity, id: 2, email: "info@here.example", is_default: false, reply_to: "support@here.example", signature_html: "" },
    ];

    beforeEach(() => {
      identities = [...mailboxIdentities, gmailIdentity];
    });

    it("shows the mailbox first, counts its own addresses and links to where the rest lives", async () => {
      renderIt();
      const articles = await screen.findAllByRole("article");
      expect(articles[0].getAttribute("aria-label")).toBe("Mailbox");
      const m = await card("Mailbox");
      expect(within(m).getByText("Server: mail.here.example")).toBeDefined();
      // Counted, not listed: the table on top is where addresses are managed.
      expect(within(m).getByTestId("address-summary").textContent).toMatch(/^2 addresses/);
      expect(within(m).queryByText(/info@here.example/)).toBeNull();
      expect(within(m).queryByRole("button", { name: /^Edit / })).toBeNull();
      expect(within(m).queryByText(/anna@gmail.com/)).toBeNull();
      expect(within(m).getByTestId("mailbox-links").textContent).toMatch(/Security.*Filters.*Vacation/);
      expect(within(m).getByRole("button", { name: "Server → Status" })).toBeDefined();
    });

    it("saves a Reply-To", async () => {
      api.put.mockResolvedValue({});
      renderIt();
      const overview = await screen.findByTestId("accounts-overview");
      fireEvent.click(within(overview).getByRole("button", { name: "Edit info@here.example" }));
      fireEvent.change(within(overview).getByLabelText("Reply-To"), { target: { value: "help@here.example" } });
      fireEvent.click(within(overview).getByRole("button", { name: /Save/ }));
      await waitFor(() => expect(api.put).toHaveBeenCalledWith("/identities/2", expect.objectContaining({ reply_to: "help@here.example" })));
    });

    it("adds addresses in one place, the overview, asking where their mail arrives", async () => {
      api.post.mockResolvedValue({});
      renderIt();
      const m = await card("Mailbox");
      const g = await card("Gmail");
      // Neither card has its own button while the overview shows.
      expect(within(m).queryByRole("button", { name: /Add address/ })).toBeNull();
      expect(within(g).queryByRole("button", { name: /Add address/ })).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: /Add address/ }));
      const form = screen.getByTestId("identity-form");
      const receives = within(form).getByLabelText("Receives in") as HTMLSelectElement;
      expect(Array.from(receives.options).map((o) => o.textContent)).toEqual(["Mailbox", "Gmail (anna@gmail.com)", "Work (anna@work.example)"]);
      expect(receives.value).toBe("");
      fireEvent.change(within(form).getByLabelText("Email address"), { target: { value: "anna.news@gmail.com" } });
      fireEvent.change(receives, { target: { value: "1" } });
      fireEvent.click(within(form).getByRole("button", { name: /Save/ }));
      await waitFor(() =>
        expect(api.post).toHaveBeenCalledWith("/identities", expect.objectContaining({ email: "anna.news@gmail.com", account_id: 1 })),
      );
    });

    it("shows the table on top with a single address and no connected account too", async () => {
      accounts = [];
      calendars = [];
      identities = [mailboxIdentities[0]];
      renderIt();
      const overview = await screen.findByTestId("accounts-overview");
      expect(within(overview).getAllByTestId("overview-row")).toHaveLength(1);
      const m = await card("Mailbox");
      expect(within(m).queryByRole("button", { name: /Add address/ })).toBeNull();
      expect(screen.getByRole("button", { name: /Add address/ })).toBeDefined();
    });

    it("moves an address to the account its mail arrives in; an account's own address stays", async () => {
      api.put.mockResolvedValue({});
      renderIt();
      const overview = await screen.findByTestId("accounts-overview");
      fireEvent.click(within(overview).getByRole("button", { name: "Edit info@here.example" }));
      fireEvent.change(within(overview).getByLabelText("Receives in"), { target: { value: "1" } });
      fireEvent.click(within(overview).getByRole("button", { name: /Save/ }));
      await waitFor(() => expect(api.put).toHaveBeenCalledWith("/identities/2", expect.objectContaining({ account_id: 1 })));
      fireEvent.click(within(overview).getByRole("button", { name: "Edit anna@gmail.com" }));
      expect((within(overview).getByLabelText("Receives in") as HTMLSelectElement).disabled).toBe(true);
    });

    it("tells the user an administrator exported the mailbox, at the top, until dismissed", async () => {
      exportedAt = Date.UTC(2026, 11, 3, 12) / 1000;
      api.post.mockResolvedValue({ status: "dismissed" });
      renderIt();
      const notice = await screen.findByText(/Your mailbox was exported by an administrator on/);
      expect(notice.textContent).toMatch(/2026/);
      // Above the overview and the cards.
      expect(notice.compareDocumentPosition(screen.getByTestId("accounts-overview")) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
      fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
      await waitFor(() => expect(api.post).toHaveBeenCalledWith("/account/export-notice/dismiss", {}));
    });

    it("speaks Swedish", async () => {
      exportedAt = Date.UTC(2026, 11, 3, 12) / 1000;
      renderIt("sv");
      expect(await screen.findByText(/Din brevlåda exporterades av en administratör den/)).toBeDefined();
      const m = await card("Brevlåda");
      expect(within(m).getByRole("button", { name: /2 adresser.*Visa i adresstabellen/ })).toBeDefined();
      expect(within(screen.getByTestId("accounts-overview")).getByText(/svar till support@here.example/)).toBeDefined();
      // Addresses are added in the overview on top, not on the card.
      expect(within(m).queryByRole("button", { name: /Lägg till adress/ })).toBeNull();
      expect(screen.getByRole("button", { name: /Lägg till adress/ })).toBeDefined();
      expect(screen.getByText("Tas emot i")).toBeDefined();
    });
  });
});

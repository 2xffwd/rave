import { fireEvent, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { useAuthStore } from "@/stores/useAuthStore";
import type { FetchAccount, ImportJob, SourceCleanupBatch, SourceCleanupView } from "@/hooks/useFetchAccounts";
import { answerConfirm } from "@/test/confirm";
import { ApiRequestError } from "@/lib/apiErrors";
import { AccountsSettings } from "../accounts/AccountsSettings";

const api = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn(), put: vi.fn(), del: vi.fn() }));
vi.mock("@/lib/api", () => ({ apiGet: api.get, apiPost: api.post, apiPut: api.put, apiDelete: api.del }));
const toast = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn() }));
vi.mock("sonner", () => ({ toast }));

const now = Math.floor(Date.now() / 1000);
const MB = 1024 * 1024;
const GB = 1024 * MB;
const gmail: FetchAccount = {
  id: 1,
  name: "Gmail",
  host: "imap.gmail.com",
  port: 993,
  security: "tls",
  username: "anna@gmail.example",
  auth: "google",
  fetch_spam: false,
  enabled: true,
  apply_filters: false,
  cleanup_days: null,
  backfill_pending: false,
  last_ok_at: now - 60,
  last_error: null,
  last_error_code: null,
  last_error_at: null,
  last_cleanup_at: null,
  last_cleanup_moved: null,
  fetched_today: 0,
  not_delivered: 0,
  last_not_delivered: null,
  deliver_folder: null,
  import: null,
};

const counts = { processed: 0, imported: 0, already_here: 0, deleted_here: 0, drafts: 0, too_large: 0, failed: 0, bytes: 0 };
function job(patch: Partial<ImportJob>): ImportJob {
  return {
    state: "running",
    started_at: now - 3600,
    finished_at: null,
    total_estimate: 5000,
    bytes_estimate: 5 * GB,
    tags_ok: true,
    wait_until: null,
    wait_reason: null,
    last_error: null,
    last_error_code: null,
    counts,
    failures: [],
    bytes_today: 300 * MB,
    daily_bytes: 2 * GB,
    ...patch,
  };
}

let accounts: FetchAccount[] = [];
let status: ImportJob | null = null;
let sourceView: SourceCleanupView | null = null;

function renderIt() {
  return renderWithIntl(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <AccountsSettings />
    </QueryClientProvider>,
  );
}

const card = (name: string) => screen.findByRole("article", { name });

describe("Import the whole account", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useAuthStore.setState({ activeAccountId: "acc-1" });
    accounts = [gmail];
    status = null;
    window.history.replaceState(null, "", "/mail#/settings/accounts");
    localStorage.clear();
    api.get.mockImplementation(async (path: string) => {
      if (path === "/health") return { status: "ok", capabilities: ["fetch_accounts", "identity_smtp"] };
      if (path === "/fetch-accounts") return { accounts, lmtp: false, allow_plain: false, oauth: [] };
      if (path === "/identities") return { identities: [] };
      if (path === "/calendar/google") return { configured: false, accounts: [] };
      if (path === "/fetch-accounts/1/import") return status;
      if (path === "/fetch-accounts/1/import/source-cleanup") return sourceView;
      if (path === "/account/export-notice") return { exportedAt: null };
      if (path.startsWith("/fetch-accounts/autoconfig")) {
        const email = decodeURIComponent(path.split("email=")[1]);
        const google = email.endsWith("@gmail.example");
        return {
          server: { source: "ispdb", host: google ? "imap.gmail.com" : "imap.work.example", port: 993, security: "tls", username: email },
          smtp: null,
          provider: google ? "google" : null,
          hint: google ? "app_password" : null,
        };
      }
      throw new Error(`unexpected GET ${path}`);
    });
  });

  it("offers three choices for existing mail, the whole account (Gmail only) not preselected", async () => {
    api.post.mockImplementation(async (path: string) => {
      if (path === "/fetch-accounts") return { ...gmail, id: 3, send_error: null };
      throw new Error(`unexpected POST ${path}`);
    });
    accounts = [];
    renderIt();
    fireEvent.click(await screen.findByRole("button", { name: /Add account/ }));
    fireEvent.change(screen.getByLabelText("Email address"), { target: { value: "anna@gmail.example" } });
    fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
    const choice = await screen.findByTestId("existing-mail");
    const radio = (name: RegExp) => within(choice).getByRole("radio", { name }) as HTMLInputElement;
    expect(radio(/Only new mail/).checked).toBe(true);
    expect(radio(/The last/).checked).toBe(false);
    expect(radio(/The whole account/).checked).toBe(false);
    expect(within(choice).queryByText(/2.5 GB of downloads a day/)).toBeNull();

    fireEvent.click(radio(/The whole account/));
    expect(within(choice).getByText(/2.5 GB of downloads a day/)).toBeDefined();
    fireEvent.change(screen.getByLabelText("Password or app password"), { target: { value: "app-pass" } });
    fireEvent.click(screen.getByRole("button", { name: /^Add account$/ }));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/fetch-accounts", expect.objectContaining({ import_whole: true, backfill_days: null })));
    expect(toast.success).toHaveBeenCalledWith(expect.stringMatching(/Start importing the whole account on its card/));
  });

  it("offers no whole-account import for other providers, and the last N days as before", async () => {
    api.post.mockResolvedValue({ ...gmail, id: 4, send_error: null });
    accounts = [];
    renderIt();
    fireEvent.click(await screen.findByRole("button", { name: /Add account/ }));
    fireEvent.change(screen.getByLabelText("Email address"), { target: { value: "anna@work.example" } });
    fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
    const choice = await screen.findByTestId("existing-mail");
    expect(within(choice).queryByRole("radio", { name: /The whole account/ })).toBeNull();
    fireEvent.change(within(choice).getByLabelText("Days of existing mail"), { target: { value: "30" } });
    expect((within(choice).getByRole("radio", { name: /The last/ }) as HTMLInputElement).checked).toBe(true);
    fireEvent.change(screen.getByLabelText("Password or app password"), { target: { value: "pw" } });
    fireEvent.click(screen.getByRole("button", { name: /^Add account$/ }));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/fetch-accounts", expect.objectContaining({ backfill_days: 30, import_whole: false })));
  });

  it("adds the Google app-password hint when Gmail refuses the password, not for other servers", async () => {
    api.post.mockRejectedValue(new ApiRequestError({ code: "FETCH_AUTH_FAILED", message: "Login failed", status: 400 }));
    accounts = [];
    renderIt();
    fireEvent.click(await screen.findByRole("button", { name: /Add account/ }));
    fireEvent.change(screen.getByLabelText("Email address"), { target: { value: "anna@gmail.example" } });
    fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
    fireEvent.change(await screen.findByLabelText("Password or app password"), { target: { value: "normal-password" } });
    fireEvent.click(screen.getByRole("button", { name: /^Add account$/ }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toMatch(/rejected the username or password/);
    // Once, right after the error (no longer above the fields).
    const hints = screen.getAllByText(/Turn on 2-Step Verification first/);
    expect(hints).toHaveLength(1);
    expect(alert.nextElementSibling).toBe(hints[0]);

    fireEvent.click(screen.getByRole("button", { name: /Change/ }));
    fireEvent.change(screen.getByLabelText("Email address"), { target: { value: "anna@work.example" } });
    fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
    fireEvent.change(await screen.findByLabelText("Password or app password"), { target: { value: "pw" } });
    fireEvent.click(screen.getByRole("button", { name: /^Add account$/ }));
    await waitFor(() => expect(api.post).toHaveBeenCalledTimes(2));
    expect((await screen.findByRole("alert")).textContent).toMatch(/rejected the username or password/);
    expect(screen.queryByText(/2-Step Verification/)).toBeNull();
  });

  it("says about N days when the account is more than a day's quota", async () => {
    accounts = [{ ...gmail, import: job({ state: "offered", started_at: null, total_estimate: null, bytes_estimate: null }) }];
    api.post.mockResolvedValue({ folder: "[Gmail]/All Mail", messages: 3000, bytes: 3 * GB, storage_used: null, days: 2, daily_bytes: 2 * GB, local_free: null, disk_warning: false });
    renderIt();
    const est = await within(await card("Gmail")).findByTestId("import-estimate");
    await waitFor(() => expect(est.textContent).toMatch(/3,000 messages, about 3.0 GB: about 2 days at 2.0 GB a day/));
    expect(est.textContent).not.toMatch(/less than a day/);
  });

  it("shows the estimate before starting, then starts", async () => {
    accounts = [{ ...gmail, import: job({ state: "offered", started_at: null, total_estimate: null, bytes_estimate: null }) }];
    api.post.mockImplementation(async (path: string) => {
      if (path === "/fetch-accounts/1/import/estimate") {
        return { folder: "[Gmail]/All Mail", messages: 124000, bytes: 9.1 * GB, storage_used: 15 * GB, days: 5, daily_bytes: 2 * GB, local_free: 10 * GB, disk_warning: true };
      }
      if (path === "/fetch-accounts/1/import/start") return job({ state: "running" });
      throw new Error(`unexpected POST ${path}`);
    });
    renderIt();
    const g = await card("Gmail");
    const est = await within(g).findByTestId("import-estimate");
    await waitFor(() => expect(est.textContent).toMatch(/124,000 messages, about 9.1 GB: about 5 days at 2.0 GB a day/));
    expect(est.textContent).toMatch(/uses 15.0 GB \(Drive and Photos included\)/);
    expect(est.textContent).toMatch(/has 10.0 GB free/);
    expect(est.textContent).toMatch(/Not imported: chats, drafts/);
    expect(api.post).toHaveBeenCalledTimes(1);
    fireEvent.click(within(est).getByRole("button", { name: "Start import" }));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/fetch-accounts/1/import/start", {}));
    expect(toast.success).toHaveBeenCalledWith("Import started");
  });

  it("opens the import on a Gmail card added earlier", async () => {
    api.post.mockResolvedValue({ folder: "[Gmail]/All Mail", messages: 10, bytes: MB, storage_used: null, days: 1, daily_bytes: 2 * GB, local_free: null, disk_warning: false });
    renderIt();
    const g = await card("Gmail");
    // Older mail offers the last few days first; the whole account is the other choice.
    expect(within(g).queryByTestId("import-panel")).toBeNull();
    fireEvent.click(within(g).getByRole("radio", { name: "The whole account" }));
    const panel = within(g).getByTestId("import-panel");
    expect(api.post).not.toHaveBeenCalled();
    fireEvent.click(within(panel).getByRole("button", { name: "Import the whole account…" }));
    await waitFor(() => expect(within(panel).getByTestId("import-estimate").textContent).toMatch(/10 messages, about 1.0 MB: less than a day \(Gmail allows about 2.0 GB a day\)/));
    fireEvent.click(within(panel).getByRole("button", { name: "Not now" }));
    expect(within(panel).queryByTestId("import-estimate")).toBeNull();
  });

  it("shows progress on the card while it runs, and stops", async () => {
    const running = job({ counts: { ...counts, processed: 1200, imported: 1100, bytes: 800 * MB }, wait_reason: "budget", wait_until: now + 3600 });
    accounts = [{ ...gmail, import: running }];
    status = running;
    api.post.mockImplementation(async (path: string) => {
      if (path === "/fetch-accounts/1/import/stop") return job({ ...running, state: "stopped" });
      throw new Error(`unexpected POST ${path}`);
    });
    renderIt();
    const g = await card("Gmail");
    expect(within(g).getByTestId("account-status").textContent).toMatch(/importing 24%/);
    const progress = await within(g).findByTestId("import-progress");
    expect(progress.textContent).toMatch(/Importing: 1,200 of about 5,000 · 800.0 MB/);
    expect(progress.textContent).toMatch(/Paused for Gmail's daily limit until/);
    expect(progress.textContent).toMatch(/300.0 MB of 2.0 GB downloaded in the last 24 hours/);
    await waitFor(() => expect(api.get).toHaveBeenCalledWith("/fetch-accounts/1/import"));
    fireEvent.click(within(g).getByRole("button", { name: "Stop" }));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/fetch-accounts/1/import/stop", {}));
    // Stopped: what was done, and Resume.
    expect(await within(g).findByText(/Stopped after 1,200 of about 5,000/)).toBeDefined();
    expect(within(g).getByRole("button", { name: "Resume" })).toBeDefined();
  });

  it("resumes a stopped import", async () => {
    accounts = [{ ...gmail, import: job({ state: "stopped", counts: { ...counts, processed: 40, imported: 40 } }) }];
    api.post.mockResolvedValue(job({ state: "running" }));
    renderIt();
    const g = await card("Gmail");
    fireEvent.click(await within(g).findByRole("button", { name: "Resume" }));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/fetch-accounts/1/import/start", {}));
  });

  it("shows the summary when done", async () => {
    accounts = [
      {
        ...gmail,
        import: job({
          state: "done",
          finished_at: now - 60,
          counts: { processed: 5010, imported: 4900, already_here: 80, deleted_here: 2, drafts: 12, too_large: 1, failed: 15, bytes: 4 * GB },
          failures: ["failed: refused here (NO Message too big)"],
          tags_ok: false,
        }),
      },
    ];
    renderIt();
    const g = await card("Gmail");
    const summary = await within(g).findByTestId("import-summary");
    expect(summary.textContent).toMatch(/Imported 4,900 · already here 80 · drafts skipped 12 · too large 1 · failed 15/);
    expect(summary.textContent).toMatch(/2 messages you deleted here were not imported again/);
    expect(summary.textContent).toMatch(/refused here \(NO Message too big\)/);
    expect(summary.textContent).toMatch(/X-Gmail-Labels header only/);
    expect(within(g).getByRole("button", { name: "Import again" })).toBeDefined();
  });

  it("shows why an import stopped", async () => {
    accounts = [{ ...gmail, import: job({ state: "error", last_error: "Gmail does not show All Mail over IMAP", last_error_code: "FETCH_IMPORT_NO_ALL_MAIL" }) }];
    renderIt();
    const g = await card("Gmail");
    expect((await within(g).findByRole("alert")).textContent).toMatch(/The import stopped: Gmail does not show All Mail/);
  });

  describe("Remove imported mail at the source", () => {
    const done = job({ state: "done", finished_at: now - 60, counts: { ...counts, processed: 9, imported: 7, already_here: 1, failed: 1 } });
    const preview = {
      folders: [
        { folder: "Archive", verified: 2, skipped: 2 },
        { folder: "INBOX", verified: 1, skipped: 0 },
        { folder: "Sent", verified: 0, skipped: 1 },
      ],
      verified: 3,
      not_imported: 2,
      no_id: 1,
      ambiguous: 0,
      not_here: 1,
      removed: 0,
      token: "t0k3n",
    };
    const batch = (patch: Partial<SourceCleanupBatch>): SourceCleanupBatch => ({
      state: "running",
      folders: ["Archive"],
      total: 2,
      moved: 1,
      gone: 0,
      skipped: 0,
      trash: "[Gmail]/Trash",
      created_at: now - 30,
      updated_at: now - 10,
      finished_at: null,
      wait_until: null,
      last_error: null,
      remaining: 1,
      ...patch,
    });

    beforeEach(() => {
      accounts = [{ ...gmail, import: done }];
      sourceView = { preview, batch: null };
    });

    it("previews by folder, and cancelling changes nothing", async () => {
      renderIt();
      const g = await card("Gmail");
      const panel = await within(g).findByTestId("source-cleanup");
      expect(api.get).not.toHaveBeenCalledWith("/fetch-accounts/1/import/source-cleanup");
      fireEvent.click(within(panel).getByRole("button", { name: "Remove imported mail at the source…" }));
      const box = await within(panel).findByTestId("source-cleanup-preview");
      await waitFor(() => expect(within(box).getByRole("checkbox", { name: /Archive: 2 can go, 2 stay/ })).toBeDefined());
      expect((within(box).getByRole("checkbox", { name: /Sent: 0 can go, 1 stay/ }) as HTMLInputElement).disabled).toBe(true);
      const skipped = within(box).getByTestId("source-cleanup-skipped").textContent;
      expect(skipped).toMatch(/4 messages stay at the source/);
      expect(skipped).toMatch(/2 were not imported/);
      expect(skipped).toMatch(/1 has no Message-ID/);
      expect(skipped).toMatch(/1 has no copy here any more/);
      expect((within(box).getByRole("button", { name: /Move to the trash at the source/ }) as HTMLButtonElement).disabled).toBe(true);
      fireEvent.click(within(box).getByRole("checkbox", { name: /Archive/ }));
      fireEvent.click(within(box).getByRole("button", { name: "Cancel" }));
      expect(within(panel).queryByTestId("source-cleanup-preview")).toBeNull();
      expect(api.post).not.toHaveBeenCalled();
    });

    it("moves the chosen folders only after Rave's own confirmation", async () => {
      api.post.mockImplementation(async (path: string) => {
        if (path === "/fetch-accounts/1/import/source-cleanup/start") return { preview, batch: batch({}) };
        throw new Error(`unexpected POST ${path}`);
      });
      renderIt();
      const g = await card("Gmail");
      const panel = await within(g).findByTestId("source-cleanup");
      fireEvent.click(within(panel).getByRole("button", { name: "Remove imported mail at the source…" }));
      const box = await within(panel).findByTestId("source-cleanup-preview");
      fireEvent.click(await within(box).findByRole("checkbox", { name: /Archive/ }));
      const move = within(box).getByRole("button", { name: "Move 2 to the trash at the source…" });
      // Cancelled in the dialog: nothing.
      fireEvent.click(move);
      const asked = await answerConfirm("Cancel");
      expect(asked).toMatch(/2 imported messages in Archive go to the trash of Gmail. The copies here stay./);
      expect(api.post).not.toHaveBeenCalled();
      fireEvent.click(move);
      await answerConfirm("Move 2 messages");
      await waitFor(() => expect(api.post).toHaveBeenCalledWith("/fetch-accounts/1/import/source-cleanup/start", { folders: ["Archive"], token: "t0k3n" }));
      expect(toast.success).toHaveBeenCalledWith("Removing 2 messages at the source");
      expect((await within(panel).findByTestId("source-cleanup-batch")).textContent).toMatch(/Moving to the trash at the source: 1 of 2/);
    });

    it("shows a running batch on the card and stops it", async () => {
      accounts = [{ ...gmail, import: done, source_cleanup: batch({ wait_until: now + 120, last_error: "connection reset" }) }];
      sourceView = { preview, batch: batch({ wait_until: now + 120, last_error: "connection reset" }) };
      api.post.mockResolvedValue({ preview, batch: batch({ state: "stopped", finished_at: now, remaining: 0 }) });
      renderIt();
      const g = await card("Gmail");
      const status = await within(g).findByTestId("source-cleanup-batch");
      expect(status.textContent).toMatch(/1 of 2/);
      expect(status.textContent).toMatch(/Moved to \[Gmail\]\/Trash: 1 · already gone: 0 · left at the source: 0/);
      expect(status.textContent).toMatch(/Trying again at .*connection reset/);
      const panel = within(g).getByTestId("source-cleanup");
      fireEvent.click(within(panel).getByRole("button", { name: "Stop" }));
      await waitFor(() => expect(api.post).toHaveBeenCalledWith("/fetch-accounts/1/import/source-cleanup/stop", {}));
      expect(await within(panel).findByText(/Stopped .*; the rest stays at the source./)).toBeDefined();
    });
  });
});

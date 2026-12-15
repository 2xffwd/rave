import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ServerStatus } from "@/hooks/useStatus";
import { StatusSettings, RELEASES_URL, TIKA_OPTIONAL_DOCS_URL } from "../StatusSettings";
import { answerConfirm } from "@/test/confirm";

const h = vi.hoisted(() => ({
  rebuild: vi.fn(),
  reclaim: vi.fn(),
  clear: vi.fn(async () => {}),
  status: null as unknown,
}));

vi.mock("@/hooks/useStatus", () => ({
  useServerStatus: () => ({ data: h.status, isLoading: false, isError: false }),
  useRebuildSearchIndex: () => ({ mutate: h.rebuild, isPending: false }),
  useReclaimSpace: () => ({ mutate: h.reclaim, isPending: false }),
}));
vi.mock("@/hooks/useQuota", () => ({
  useQuota: () => ({ data: { usage_bytes: 3 * 1024 * 1024, limit_bytes: 1024 * 1024 * 1024 }, isLoading: false }),
}));
vi.mock("@/lib/clearLocalCache", () => ({ clearLocalCache: h.clear }));

const now = Math.floor(Date.now() / 1000);
const status = (over: Partial<ServerStatus["storage"]> = {}): ServerStatus => ({
  version: "0.3.0",
  sync: { idle: "connected", idle_since: now - 3600, idle_error: null, worker_running: true, last_sync: now - 30, last_error: null, last_error_at: null },
  background: { enabled: true, remembered: true, watching: true, last_client: now },
  push: { available: true, devices: 2, last_sent: now - 120 },
  storage: { database_bytes: 5 * 1024 * 1024, search_index_bytes: 2048, messages_cached: 1200, bodies_cached: 300, indexed: 1190, rebuild_progress: null, ...over },
});

function renderIt() {
  return render(
    <QueryClientProvider client={new QueryClient()}>
      <StatusSettings />
    </QueryClientProvider>,
  );
}

describe("StatusSettings", () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    h.rebuild.mockReset();
    h.clear.mockClear();
    h.status = status();
  });

  it("shows sync, push, storage and version", () => {
    renderIt();
    expect(screen.getByText("Connected")).toBeDefined();
    expect(screen.getByText("Just now")).toBeDefined();
    expect(screen.getByText("Watching")).toBeDefined();
    expect(screen.getByText("2 devices")).toBeDefined();
    expect(screen.getByText("Last sent 2 min ago")).toBeDefined();
    expect(screen.getByText("3.0 MB of 1.00 GB")).toBeDefined();
    expect(screen.getByText("5.0 MB")).toBeDefined();
    expect(screen.getByText("0.3.0")).toBeDefined();
    expect(screen.getByRole("link", { name: /Open on GitHub/ }).getAttribute("href")).toBe(RELEASES_URL);
  });

  it("rebuilds the search index only after confirming", async () => {
    renderIt();
    const button = screen.getByRole("button", { name: /Rebuild search index/ });
    fireEvent.click(button);
    expect(await answerConfirm("Cancel")).toMatch(/^Rebuild the search index\?/);
    expect(h.rebuild).not.toHaveBeenCalled();
    fireEvent.click(button);
    await answerConfirm("Rebuild search index");
    expect(h.rebuild).toHaveBeenCalled();
  });

  it("shows progress while the index is rebuilt", () => {
    h.status = status({ rebuild_progress: 500 });
    renderIt();
    expect(screen.getByText(/Rebuilding: 500 messages indexed so far/)).toBeDefined();
    expect((screen.getByRole("button", { name: /Rebuilding/ }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("clears the local cache and reloads after confirming", async () => {
    const reload = vi.fn();
    vi.spyOn(window, "location", "get").mockReturnValue({ ...window.location, reload } as Location);
    renderIt();
    fireEvent.click(screen.getByRole("button", { name: /Clear local cache/ }));
    await answerConfirm("Clear local cache");
    await waitFor(() => expect(reload).toHaveBeenCalled());
    expect(h.clear).toHaveBeenCalled();
  });

  it("shows attachment indexing and whether the mail server is still searched", () => {
    h.status = {
      ...status(),
      search: {
        tika: "connected",
        attachments: { messages: 400, done: 150, failed: 2, retrying: 1, attachments: 230 },
        ocr: true,
        recheck: { checked: 120, requeued: 7 },
        files_text: { files: 120, pending: 35, with_text: 80 },
        server_search: "auto",
        index_complete: false,
      },
    };
    const { unmount } = renderIt();
    expect(screen.getByText(/Files: 35 of 120 files are waiting to have their text read for search\./)).toBeDefined();
    expect(screen.getByText(/Scanned pages and images are read too \(OCR\)\./)).toBeDefined();
    expect(screen.getByText(/looking for attachments to read again \(120 of 400 messages checked, 7 queued\)/)).toBeDefined();
    expect(screen.getByText("Tika connected")).toBeDefined();
    expect(screen.getByText(/150 of 400 messages with attachments read, 230 attachments indexed/)).toBeDefined();
    expect(screen.getByText(/2 could not be read\. 1 will be tried again\./)).toBeDefined();
    expect(screen.getByText("Also asked until Rave's own index covers the mailbox")).toBeDefined();
    unmount();

    h.status = {
      ...status(),
      search: {
        tika: "unreachable",
        attachments: { messages: 400, done: 400, failed: 0, retrying: 0, attachments: 512 },
        files_text: { files: 9, pending: 0, with_text: 7 },
        server_search: "auto",
        index_complete: true,
      },
    };
    const second = renderIt();
    expect(screen.getByText(/Files: all 9 files have been read, 7 of them with text that search finds\./)).toBeDefined();
    expect(screen.getByText("Tika unreachable")).toBeDefined();
    expect(screen.getByText(/All 400 messages with attachments read, 512 attachments indexed/)).toBeDefined();
    expect(screen.getByText("Not needed")).toBeDefined();
    second.unmount();

    // Rave's own readers and the built-in OCR, no TIKA_URL: nothing missing.
    h.status = {
      ...status(),
      search: {
        tika: "off",
        builtin_text: true,
        attachments: { messages: 40, done: 10, failed: 0, retrying: 0, attachments: 12 },
        ocr: true,
        builtin_ocr: true,
        ocr_langs: "eng+swe",
        server_search: "auto",
        index_complete: false,
      },
    };
    const third = renderIt();
    expect(screen.getByText("Read by Rave")).toBeDefined();
    expect(screen.getByText(/OCR languages: eng, swe\./)).toBeDefined();
    expect(screen.getByText(/read by Rave itself\..*read by Rave itself \(built-in OCR\)\./)).toBeDefined();
    expect(screen.queryByText(/TIKA_URL/)).toBeNull();
    third.unmount();

    // With Tika as well: it reads the rest.
    h.status = {
      ...status(),
      search: {
        tika: "connected",
        builtin_text: true,
        attachments: { messages: 40, done: 40, failed: 0, retrying: 0, attachments: 12 },
        server_search: "auto",
        index_complete: true,
      },
    };
    const fourth = renderIt();
    expect(screen.getByText("Read by Rave")).toBeDefined();
    expect(screen.getByText(/Tika \(TIKA_URL\) reads the other types/)).toBeDefined();
    fourth.unmount();

    h.status = { ...status(), search: { tika: "off", attachments: null, server_search: "off", index_complete: false } };
    renderIt();
    expect(screen.getByText(/Attachment contents are not read on this server/)).toBeDefined();
    expect(screen.getByText("Not used (SERVER_SEARCH=off)")).toBeDefined();
  });

  it("tells administrators that Tika is optional when Rave reads attachments itself", () => {
    const search = (over: Partial<NonNullable<ServerStatus["search"]>> = {}): NonNullable<ServerStatus["search"]> => ({
      tika: "connected",
      builtin_text: true,
      ocr: true,
      builtin_ocr: true,
      attachments: { messages: 40, done: 40, failed: 0, retrying: 0, attachments: 12 },
      server_search: "auto",
      index_complete: true,
      ...over,
    });
    const note = /Tika is optional since 0\.18: Rave reads attachment text itself\. Tika only adds xlsb and Word\/Excel 95 files\./;

    // An administrator (sign_in is sent to them only) with Tika set up.
    h.status = { ...status(), sign_in: [], search: search() };
    const first = renderIt();
    expect(screen.getByText(note)).toBeDefined();
    expect(screen.getByRole("link", { name: /When you can do without it/ }).getAttribute("href")).toBe(TIKA_OPTIONAL_DOCS_URL);
    expect(TIKA_OPTIONAL_DOCS_URL).toMatch(/docs\/attachment-search\.md#tika-optional$/);
    first.unmount();

    // Unreachable is still set up.
    h.status = { ...status(), sign_in: [], search: search({ tika: "unreachable" }) };
    const second = renderIt();
    expect(screen.getByText(note)).toBeDefined();
    second.unmount();

    // Not for other users.
    h.status = { ...status(), sign_in: null, search: search() };
    const third = renderIt();
    expect(screen.queryByText(note)).toBeNull();
    third.unmount();

    // No Tika: nothing to say.
    h.status = { ...status(), sign_in: [], search: search({ tika: "off" }) };
    const fourth = renderIt();
    expect(screen.queryByText(note)).toBeNull();
    fourth.unmount();

    // A Rave that does not read documents itself: Tika is what reads them.
    h.status = { ...status(), sign_in: [], search: search({ builtin_text: false }) };
    const fifth = renderIt();
    expect(screen.queryByText(note)).toBeNull();
    fifth.unmount();

    // Tika does the OCR (TIKA_OCR, built-in OCR off): it does more than that.
    h.status = { ...status(), sign_in: [], search: search({ builtin_ocr: false }) };
    renderIt();
    expect(screen.queryByText(note)).toBeNull();
  });

  it("shows the body cache and reclaims space after confirming", async () => {
    h.status = status({
      body_cache: {
        recent_days: 30,
        open_days: 14,
        bodies_bytes: 40 * 1024 * 1024,
        reclaimable_bytes: 3 * 1024 * 1024 * 1024,
        auto_vacuum: "none",
        to_index: 12,
        reclaim_needs_bytes: 2 * 1024 * 1024 * 1024,
        reclaim: null,
      },
    });
    renderIt();
    expect(screen.getByText(/40\.0 MB kept\. Mail from the last 30 days and mail opened in the last 14 days stays/)).toBeDefined();
    expect(screen.getByText(/12 still to be read for the search index/)).toBeDefined();
    const button = screen.getByRole("button", { name: "Reclaim 3.00 GB" });
    fireEvent.click(button);
    expect(await answerConfirm("Cancel")).toMatch(/needs about 2\.00 GB of free disk space/);
    expect(h.reclaim).not.toHaveBeenCalled();
    fireEvent.click(button);
    await answerConfirm("Reclaim 3.00 GB");
    expect(h.reclaim).toHaveBeenCalled();
  });

  it("shows a running reclaim and its result", () => {
    const cache = {
      recent_days: null,
      open_days: 14,
      bodies_bytes: 0,
      reclaimable_bytes: 0,
      auto_vacuum: "incremental" as const,
      to_index: 0,
      reclaim_needs_bytes: 0,
      reclaim: { running: true, finished_at: null, freed_bytes: null, error: null },
    };
    h.status = status({ body_cache: cache });
    const { unmount } = renderIt();
    expect(screen.getByText(/Every message text is kept/)).toBeDefined();
    expect((screen.getByRole("button", { name: /Reclaiming/ }) as HTMLButtonElement).disabled).toBe(true);
    unmount();
    h.status = status({ body_cache: { ...cache, reclaim: { running: false, finished_at: now - 60, freed_bytes: 1024 * 1024, error: null } } });
    renderIt();
    expect(screen.getByText(/Last reclaimed 1\.0 MB 1 min ago/)).toBeDefined();
    expect((screen.getByRole("button", { name: "Nothing to reclaim" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("shows the copy on this server only when there is one for the login", () => {
    renderIt();
    expect(screen.queryByText("Copy on this server")).toBeNull();
  });

  it("the copy on this server: up to date, out of date, failed, off", () => {
    const backup = { enabled: true, last_ok_at: now - 600, messages: 1234, last_error: null, last_error_at: null };
    h.status = { ...status(), mail_backup: backup };
    const { unmount } = renderIt();
    expect(screen.getByText("Copy on this server")).toBeDefined();
    expect(screen.getByText("Up to date")).toBeDefined();
    expect(screen.getByText(/1,234 messages, last copied 10 min ago\./)).toBeDefined();
    expect(screen.getByText(/makes a copy of it every hour/)).toBeDefined();
    unmount();

    h.status = { ...status(), mail_backup: { ...backup, last_ok_at: now - 4 * 3600 } };
    const stale = renderIt();
    expect(screen.getByText("Out of date")).toBeDefined();
    stale.unmount();

    h.status = { ...status(), mail_backup: { ...backup, last_error: "no answer from imap.provider.example", last_error_at: now - 60 } };
    const failed = renderIt();
    expect(screen.getByText("Failed")).toBeDefined();
    expect(screen.getByText(/The last copy failed 1 min ago: no answer from imap\.provider\.example/)).toBeDefined();
    failed.unmount();

    // A failure without its time: no date from 1970.
    h.status = { ...status(), mail_backup: { ...backup, last_ok_at: null, last_error: "no answer", last_error_at: null } };
    const untimed = renderIt();
    expect(screen.getByText(/The last copy failed: no answer/)).toBeDefined();
    expect(screen.queryByText(/years ago/)).toBeNull();
    untimed.unmount();

    h.status = { ...status(), mail_backup: { ...backup, enabled: false } };
    const off = renderIt();
    expect(screen.getByText("Off")).toBeDefined();
    expect(screen.getByText(/Switched off on the server/)).toBeDefined();
    off.unmount();

    h.status = { ...status(), mail_backup: { enabled: true, last_ok_at: null, messages: null, last_error: null, last_error_at: null } };
    renderIt();
    expect(screen.getByText("Not yet")).toBeDefined();
    expect(screen.getByText(/No copy made yet/)).toBeDefined();
  });

  it("names a failing live connection", () => {
    h.status = { ...status(), sync: { ...status().sync, idle: "error", idle_error: "connection refused", idle_since: now } };
    renderIt();
    expect(screen.getByText("Reconnecting")).toBeDefined();
    expect(screen.getByText(/connection refused/)).toBeDefined();
  });

  it("shows administrators which sign-ins are offered, and why not", () => {
    h.status = {
      ...status(),
      sign_in: [
        { provider: "google", state: "incomplete", missing: ["GOOGLE_REDIRECT_URI"], redirect_var: "GOOGLE_REDIRECT_URI", redirect_problem: null },
        { provider: "microsoft", state: "offered", missing: [], redirect_var: "MICROSOFT_REDIRECT_URI", redirect_problem: null },
      ],
    };
    renderIt();
    expect(screen.getByText("Sign in with Google / Microsoft")).toBeDefined();
    expect(screen.getByText("Google")).toBeDefined();
    expect(screen.getByText("Not offered")).toBeDefined();
    expect(screen.getByText("Half set up, so not offered: missing GOOGLE_REDIRECT_URI.")).toBeDefined();
    expect(screen.getByText("Microsoft")).toBeDefined();
    expect(screen.getByText("Offered")).toBeDefined();
    expect(screen.getByText("Offered when connecting accounts and calendars.")).toBeDefined();
  });

  it("names a redirect URI the provider would refuse, and a provider not set up", () => {
    h.status = {
      ...status(),
      sign_in: [
        { provider: "google", state: "incomplete", missing: ["GOOGLE_CLIENT_SECRET"], redirect_var: "GOOGLE_REDIRECT_URI", redirect_problem: "no_host" },
        { provider: "microsoft", state: "off", missing: [], redirect_var: "MICROSOFT_REDIRECT_URI", redirect_problem: null },
      ],
    };
    renderIt();
    expect(
      screen.getByText("Half set up, so not offered: missing GOOGLE_CLIENT_SECRET; GOOGLE_REDIRECT_URI has no host (is RAVE_DOMAIN empty?)."),
    ).toBeDefined();
    expect(screen.getByText("Not set up")).toBeDefined();
    expect(
      screen.getByText("Not set up on this server: none of MICROSOFT_CLIENT_ID, MICROSOFT_CLIENT_SECRET is set."),
    ).toBeDefined();
  });

  it("has no sign-in section for others than administrators", () => {
    h.status = { ...status(), sign_in: null };
    renderIt();
    expect(screen.queryByText("Sign in with Google / Microsoft")).toBeNull();
  });
});

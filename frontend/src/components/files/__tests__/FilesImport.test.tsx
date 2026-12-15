import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { expectNoAxeViolations } from "@/test/dialog";
import type { FilesImportView } from "@/types/files";
import { announceDriveConnectReturn, driveConnectReturn, FilesImportDialog } from "../FilesImport";
import { importPercent } from "@/hooks/useFilesImport";

const toasts = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn(), info: vi.fn() }));
vi.mock("sonner", () => ({ toast: toasts }));

const json = (status: number, body: unknown) => new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

function job(p: Partial<FilesImportView> & { id: number }): FilesImportView {
  return {
    kind: "drive",
    state: "running",
    phase: "files",
    google_account_id: 1,
    account_email: "alice@example.com",
    archive_name: null,
    archive_size: null,
    shared: false,
    root_id: 40,
    root_name: "Google Drive (imported 2026-12-14)",
    started_at: 1765000000,
    finished_at: null,
    wait_until: null,
    wait_reason: null,
    error_code: null,
    error: null,
    error_detail: null,
    counts: { files: 10, folders: 2, done: 4, pending: 5, skipped: 1, failed: 0, bytes: 2048, bytes_pending: 0 },
    reasons: { export_too_large: 1 },
    shared_left_out: 0,
    not_imported: [{ name: "Huge doc", state: "skipped", reason: "export_too_large" }],
    ...p,
  };
}

interface Server {
  jobs: FilesImportView[];
  driveScope?: boolean;
  extraAccounts?: { id: number; email: string; drive_scope?: boolean }[];
}

function stub(s: Server) {
  const calls: { method: string; url: string; body?: unknown }[] = [];
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const url = String(input).replace(/^.*\/api/, "");
    const method = init?.method ?? "GET";
    calls.push({ method, url, body: init?.body ? JSON.parse(String(init.body)) : undefined });
    if (url === "/files/import") return json(200, { jobs: s.jobs, google_configured: true, max_archive_bytes: 2 * 1024 * 1024 * 1024 });
    if (url === "/calendar/google")
      return json(200, { configured: true, accounts: [
          { id: 1, email: "alice@example.com", calendars: [], drive_scope: s.driveScope ?? true },
          ...(s.extraAccounts ?? []).map((a) => ({ calendars: [], ...a })),
        ],
      });
    if (url.startsWith("/calendar/google/connect")) return json(200, { url: "https://accounts.google.com/o/oauth2/v2/auth?x" });
    if (url === "/files/import/drive") return json(200, s.driveScope === false ? { needs_scope: true, job: null } : { needs_scope: false, job: job({ id: 9 }) });
    const m = url.match(/^\/files\/import\/(\d+)\/(stop|resume)$/);
    if (m) return json(200, job({ id: Number(m[1]), state: m[2] === "stop" ? "stopped" : "running" }));
    return json(404, { error: { code: "NOT_FOUND" } });
  });
  vi.stubGlobal("fetch", fetchMock);
  return calls;
}

function renderDialog(onOpenFolder = vi.fn(), connected?: string) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <FilesImportDialog onClose={() => {}} onOpenFolder={onOpenFolder} connected={connected} />
    </QueryClientProvider>,
  );
  return onOpenFolder;
}

describe("Files → Import", () => {
  const location = window.location;
  beforeEach(() => {
    Object.defineProperty(window, "location", { configurable: true, value: { ...location, href: "http://localhost/" } });
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    Object.defineProperty(window, "location", { configurable: true, value: location });
  });

  it("shows a running Drive import with its progress, stops it and lists what was not imported", async () => {
    const calls = stub({ jobs: [job({ id: 3 })] });
    const open = renderDialog();
    const card = await screen.findByTestId("files-import-3");
    expect(within(card).getByRole("status").textContent).toContain("4 of 10 files");
    expect(within(card).getByRole("progressbar").getAttribute("aria-valuenow")).toBe("50");
    fireEvent.click(within(card).getByRole("button", { name: "Stop" }));
    await waitFor(() => expect(calls.some((c) => c.method === "POST" && c.url === "/files/import/3/stop")).toBe(true));
    fireEvent.click(within(card).getByRole("button", { name: "What was not imported" }));
    const summary = within(card).getByTestId("files-import-summary");
    expect(summary.textContent).toContain("too large for Google to export (over 10 MB): 1");
    expect(summary.textContent).toContain("Huge doc");
    fireEvent.click(within(card).getByRole("button", { name: "Open Google Drive (imported 2026-12-14)" }));
    expect(open).toHaveBeenCalledWith(40);
    await expectNoAxeViolations(screen.getByTestId("files-import-dialog"));
  });

  it("starts a Drive import with Shared with me and folder names in the user's language", async () => {
    const calls = stub({ jobs: [] });
    renderDialog();
    const controls = await screen.findByTestId("drive-import-1");
    fireEvent.click(within(controls).getByLabelText("Also import Shared with me (into a folder of its own)"));
    fireEvent.click(within(controls).getByRole("button", { name: "Import alice@example.com" }));
    await waitFor(() => expect(calls.find((c) => c.url === "/files/import/drive")).toBeTruthy());
    const body = calls.find((c) => c.url === "/files/import/drive")!.body as Record<string, unknown>;
    expect(body).toMatchObject({ account_id: 1, shared: true, shared_folder: "Shared with me" });
    expect(String(body.folder)).toMatch(/^Google Drive \(imported \d{4}-\d{2}-\d{2}\)$/);
  });

  it("names each Google account when there are several", async () => {
    stub({ jobs: [], driveScope: false, extraAccounts: [{ id: 2, email: "work@example.org", drive_scope: false }] });
    renderDialog();
    expect(within(await screen.findByTestId("drive-import-1")).getByText("alice@example.com")).toBeTruthy();
    expect(within(await screen.findByTestId("drive-import-2")).getByText("work@example.org")).toBeTruthy();
  });

  it("asks Google for Drive access when the grant lacks it", async () => {
    const calls = stub({ jobs: [], driveScope: false });
    renderDialog();
    const controls = await screen.findByTestId("drive-import-1");
    fireEvent.click(within(controls).getByRole("button", { name: "Approve access at Google" }));
    await waitFor(() => expect(calls.some((c) => c.url.startsWith("/calendar/google/connect") && c.url.includes("drive=1") && c.url.includes("hint=alice") && c.url.includes("return=files-import"))).toBe(true));
    await waitFor(() => expect(window.location.href).toContain("accounts.google.com"));
  });

  it("explains a stopped job's error and offers Resume; a done Takeout import can be removed", async () => {
    const calls = stub({
      jobs: [
        job({ id: 5, state: "error", error_code: "FILES_IMPORT_API_DISABLED", error_detail: "https://console.developers.google.com/apis/api/drive.googleapis.com/overview?project=1" }),
        job({ id: 6, kind: "takeout", account_email: null, archive_name: "takeout-001.zip", state: "done", reasons: { unsafe_path: 1 } }),
      ],
    });
    renderDialog();
    const failed = await screen.findByTestId("files-import-5");
    const link = within(failed).getByRole("link", { name: "enable the Drive API" });
    expect(link.getAttribute("href")).toContain("drive.googleapis.com");
    fireEvent.click(within(failed).getByRole("button", { name: "Resume" }));
    await waitFor(() => expect(calls.some((c) => c.url === "/files/import/5/resume")).toBe(true));
    const done = screen.getByTestId("files-import-6");
    expect(within(done).getByText("Takeout: takeout-001.zip")).toBeTruthy();
    expect(within(done).getByRole("button", { name: "Remove" })).toBeTruthy();
    expect(within(done).queryByRole("button", { name: "Stop" })).toBeNull();
  });

  it("explains in the public demo that importing is off, and asks the server nothing", async () => {
    const calls = stub({ jobs: [] });
    const fetchMock = vi.mocked(fetch);
    fetchMock.mockImplementation(async (input: RequestInfo | URL, init?: RequestInit) => {
      const url = String(input).replace(/^.*\/api/, "");
      calls.push({ method: init?.method ?? "GET", url });
      if (url === "/health") return json(200, { status: "ok", capabilities: ["files", "demo"] });
      if (url === "/files/import") return json(200, { jobs: [], google_configured: false, max_archive_bytes: 1024 });
      return json(403, { error: { code: "DEMO_MODE" } });
    });
    // The app has the server's capabilities long before Files → Import opens.
    const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } });
    client.setQueryData(["health"], { status: "ok", capabilities: ["files", "demo"] });
    render(
      <QueryClientProvider client={client}>
        <FilesImportDialog onClose={() => {}} />
      </QueryClientProvider>,
    );
    const note = await screen.findByTestId("files-import-demo");
    expect(note.textContent).toContain("Importing is turned off in the demo");
    const locked = screen.getByTestId("takeout-locked");
    expect(locked.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(locked);
    expect(screen.queryByTestId("takeout-input")).toBeNull();
    expect(calls.some((c) => c.url === "/calendar/google")).toBe(false);
    expect(calls.filter((c) => c.method !== "GET")).toEqual([]);
    expect(toasts.error).not.toHaveBeenCalled();
  });

  it("counts progress by files once the listing is done", () => {
    expect(importPercent(job({ id: 1, phase: "list" }))).toBe(0);
    expect(importPercent(job({ id: 1 }))).toBe(50);
    expect(importPercent(job({ id: 1, state: "done" }))).toBe(100);
  });
});

describe("back from Google's consent for Drive", () => {
  beforeEach(() => Object.values(toasts).forEach((f) => f.mockClear()));
  afterEach(() => {
    vi.unstubAllGlobals();
    window.history.replaceState(null, "", "/");
  });
  /** Read and announce, as the Files view does. */
  const takeDriveConnectReturn = () => {
    const r = driveConnectReturn();
    if (r) announceDriveConnectReturn(r);
    return r?.email ?? null;
  };

  it("names the account and says Google Drive is connected, then drops the note from the URL", () => {
    window.history.replaceState(null, "", "/mail?google=connected&account=alice%40example.com&connected=drive&google_for=files-import#/files");
    expect(takeDriveConnectReturn()).toBe("alice@example.com");
    expect(toasts.success).toHaveBeenCalledWith("Google Drive connected for alice@example.com. You can import it now.");
    expect(toasts.success.mock.calls[0][0]).not.toMatch(/calendar/i);
    expect(window.location.search).toBe("");
    expect(window.location.hash).toBe("#/files");
    // Once only.
    expect(takeDriveConnectReturn()).toBeNull();
  });

  it("says so when Google did not grant Drive, and when it was cancelled or failed", () => {
    window.history.replaceState(null, "", "/mail?google=no_drive&account=alice%40example.com&connected=&google_for=files-import#/files");
    expect(takeDriveConnectReturn()).toBe("alice@example.com");
    expect(toasts.error).toHaveBeenLastCalledWith(expect.stringMatching(/didn't grant access to Drive.*tick/));
    window.history.replaceState(null, "", "/mail?google=cancelled&google_for=files-import#/files");
    expect(takeDriveConnectReturn()).toBe("");
    expect(toasts.error).toHaveBeenLastCalledWith("Connecting Google Drive was cancelled.");
    window.history.replaceState(null, "", "/mail?google=whatever&google_for=files-import#/files");
    takeDriveConnectReturn();
    expect(toasts.error).toHaveBeenLastCalledWith("Google did not accept the sign-in; try again.");
    expect(toasts.success).not.toHaveBeenCalled();
  });

  it("leaves Settings' own returns alone", () => {
    window.history.replaceState(null, "", "/mail?google=connected#/settings/accounts");
    expect(takeDriveConnectReturn()).toBeNull();
    expect(window.location.search).toBe("?google=connected");
    expect(toasts.success).not.toHaveBeenCalled();
  });

  it("marks the account just connected, ready to import", async () => {
    stub({ jobs: [], extraAccounts: [{ id: 2, email: "work@example.org", drive_scope: false }] });
    renderDialog(vi.fn(), "Alice@example.com");
    const controls = await screen.findByTestId("drive-import-1");
    expect(controls.getAttribute("data-highlight")).toBe("true");
    expect((within(controls).getByRole("button", { name: "Import alice@example.com" }) as HTMLButtonElement).disabled).toBe(false);
    expect(screen.getByTestId("drive-import-2").getAttribute("data-highlight")).toBeNull();
  });
});

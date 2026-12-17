import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { json, stubNotebookServer, type Call } from "@/test/notebookServer";
import type { NotebookImportView } from "@/types/generated/NotebookImportView";
import { useUiStore } from "@/stores/useUiStore";
import { NotesSettings } from "../NotesSettings";

const toasts = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn(), info: vi.fn() }));
vi.mock("sonner", () => ({ toast: toasts }));

function job(p: Partial<NotebookImportView>): NotebookImportView {
  return {
    id: 5,
    kind: "trilium",
    state: "running",
    archive_name: "notes.zip",
    archive_size: 4096,
    parent_id: null,
    root_id: null,
    total: 0,
    done: 0,
    summary: { notes: 0, clones: 0, attachments: 0, tags: 0, attributes: 0, day_notes: 0, lossy: 0, unsupported: 0, broken_links: 0, skipped: 0, over_quota: 0, lossy_titles: [] },
    error: null,
    created_at: 1765000000,
    finished_at: null,
    ...p,
  };
}

/** The upload request: the test moves its progress and finishes it. */
class FakeXHR {
  static last: FakeXHR | null = null;
  method = "";
  url = "";
  headers: Record<string, string> = {};
  body: unknown;
  status = 0;
  responseText = "";
  withCredentials = false;
  upload: { onprogress: ((e: { loaded: number; total: number; lengthComputable: boolean }) => void) | null } = { onprogress: null };
  onload: (() => void) | null = null;
  onerror: (() => void) | null = null;
  open(method: string, url: string) {
    this.method = method;
    this.url = url;
  }
  setRequestHeader(k: string, v: string) {
    this.headers[k] = v;
  }
  send(body: unknown) {
    this.body = body;
    FakeXHR.last = this;
  }
  respond(status: number, body: unknown) {
    this.status = status;
    this.responseText = JSON.stringify(body);
    this.onload?.();
  }
}

function renderSettings() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <NotesSettings />
    </QueryClientProvider>,
  );
}

describe("Settings → Notes → Import from Trilium", () => {
  afterEach(() => {
    FakeXHR.last = null;
  });

  it("uploads the zip with its progress, then follows the import until it is done", async () => {
    vi.stubGlobal("XMLHttpRequest", FakeXHR);
    let jobs: NotebookImportView[] = [];
    let polls = 0;
    stubNotebookServer([
      (c: Call) => {
        if (c.method !== "GET" || c.path !== "/notebook/import") return undefined;
        polls += 1;
        return json(200, { jobs, max_archive_bytes: 1024 * 1024 });
      },
    ]);
    renderSettings();
    await screen.findByText(/Up to 1/);

    const file = new File(["PK\u0003\u0004 zip"], "notes.zip", { type: "application/zip" });
    fireEvent.change(screen.getByTestId("notes-import-file"), { target: { files: [file] } });
    const xhr = FakeXHR.last!;
    expect(xhr.method).toBe("POST");
    expect(xhr.url).toMatch(/\/api\/notebook\/import\/trilium\?name=notes.zip$/);
    expect(xhr.headers["Content-Type"]).toBe("application/zip");
    expect(xhr.body).toBe(file);
    expect((screen.getByTestId("notes-import-start") as HTMLButtonElement).disabled).toBe(true);

    xhr.upload.onprogress?.({ loaded: 5, total: 10, lengthComputable: true });
    await waitFor(() => expect(screen.getByRole("progressbar", { name: "Uploading notes.zip…" }).getAttribute("aria-valuenow")).toBe("50"));

    // Uploaded: the import runs on the server; the list shows how far it has come.
    jobs = [job({ total: 10, done: 3 })];
    xhr.respond(200, jobs[0]);
    await waitFor(() => expect(screen.getByTestId("notes-import-status").textContent).toBe("3 of 10 notes"));
    expect(screen.getByRole("progressbar", { name: "Importing notes.zip" }).getAttribute("aria-valuenow")).toBe("30");

    // Polled while it runs, until it is done.
    const before = polls;
    jobs = [
      job({
        state: "done",
        total: 10,
        done: 10,
        root_id: "r1",
        finished_at: 1765000100,
        summary: { ...job({}).summary, notes: 10, attachments: 2, lossy: 1 },
      }),
    ];
    await waitFor(() => expect(screen.getByTestId("notes-import-status").textContent).toContain("10 notes and 2 attachments imported"), { timeout: 3000 });
    expect(polls).toBeGreaterThan(before);
    expect(screen.queryByRole("progressbar")).toBeNull();
    expect(screen.getByTestId("notes-import-status").textContent).toContain("1 note lost some formatting");

    fireEvent.click(screen.getByRole("button", { name: "Open" }));
    expect(useUiStore.getState().notesPlace).toBe("r1");

    // Done: no more polling.
    const settled = polls;
    await new Promise((r) => setTimeout(r, 1300));
    expect(polls).toBe(settled);
  });

  it("refuses a zip over the limit before uploading it", async () => {
    vi.stubGlobal("XMLHttpRequest", FakeXHR);
    stubNotebookServer([(c: Call) => (c.path === "/notebook/import" ? json(200, { jobs: [], max_archive_bytes: 4 }) : undefined)]);
    renderSettings();
    await screen.findByText(/Up to/);
    const file = new File(["too large"], "big.zip", { type: "application/zip" });
    fireEvent.change(screen.getByTestId("notes-import-file"), { target: { files: [file] } });
    expect(FakeXHR.last).toBeNull();
    expect(toasts.error).toHaveBeenCalled();
  });
});

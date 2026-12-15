import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ApiRequestError } from "@/lib/apiErrors";
import { UploadAborted, type UploadItem } from "@/lib/filesUpload";
import { resetUploads, setConflictAsk, useUploadStore } from "@/stores/useUploadStore";
import { answerConfirm } from "@/test/confirm";
import type { UploadConflict } from "@/types/files";
import { TRAY_CLOSE_MS, UploadTray } from "../UploadTray";

/* The requests themselves (XMLHttpRequest) are replaced: each upload waits for the test to finish it. */
type Call = {
  item: UploadItem;
  parent: number | null;
  conflict: UploadConflict;
  progress: (loaded: number, total: number) => void;
  resolve: () => void;
  reject: (e: unknown) => void;
  signal?: AbortSignal;
};
const calls = vi.hoisted(() => [] as Call[]);
vi.mock("@/lib/filesUpload", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/filesUpload")>()),
  uploadOne: (item: UploadItem, parent: number | null, conflict: UploadConflict, progress: Call["progress"], signal?: AbortSignal) =>
    new Promise((resolve, reject) => {
      const call: Call = { item, parent, conflict, progress, resolve: () => resolve({ files: [], folders: [] }), reject, signal };
      signal?.addEventListener("abort", () => reject(new UploadAborted()));
      calls.push(call);
    }),
  createFolderPaths: vi.fn(async () => ({ files: [], folders: [] })),
}));

const item = (path: string, size = 1000): UploadItem => ({ file: new File([new Uint8Array(size)], path.split("/").pop()!), path });
const last = () => calls[calls.length - 1];

describe("the upload tray", () => {
  beforeEach(() => {
    calls.length = 0;
    resetUploads();
  });
  afterEach(() => resetUploads());

  it("sends files one at a time with their progress, and cancels one", async () => {
    render(<UploadTray />);
    act(() => useUploadStore.getState().enqueue({ items: [item("Docs/a.pdf"), item("Docs/b.pdf")], emptyFolders: [] }, 5));
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(last().parent).toBe(5);
    expect(last().item.path).toBe("Docs/a.pdf");
    // At first a name that is taken is refused, to ask.
    expect(last().conflict).toBe("fail");
    expect(screen.getByRole("heading", { name: "Uploading 2 files" })).toBeTruthy();

    act(() => last().progress(500, 1000));
    expect(screen.getByRole("progressbar", { name: "Docs/a.pdf" }).getAttribute("aria-valuenow")).toBe("50");
    expect(screen.getByText(/^50 % of 1,?000 (B|byte)/)).toBeTruthy();

    // b.pdf waits; cancelled, it is never sent.
    fireEvent.click(screen.getByRole("button", { name: "Cancel Docs/b.pdf" }));
    await act(async () => last().resolve());
    await waitFor(() => expect(screen.getByRole("heading", { name: "1 file uploaded" })).toBeTruthy());
    expect(calls).toHaveLength(1);
    const rows = screen.getAllByTestId("upload-row");
    expect(rows.map((r) => r.dataset.status)).toEqual(["done", "cancelled"]);
  });

  it("refuses a drop past the cap as a whole", () => {
    render(<UploadTray />);
    act(() => useUploadStore.getState().enqueue({ items: [item("a.txt")], emptyFolders: [], tooMany: true }, null));
    expect(useUploadStore.getState().entries).toHaveLength(0);
    expect(calls).toHaveLength(0);
  });

  it("closes by itself a while after everything went up, not while the pointer is on it, and stays after a failure", async () => {
    render(<UploadTray />);
    act(() => useUploadStore.getState().enqueue({ items: [item("a.pdf")], emptyFolders: [] }, null));
    await waitFor(() => expect(calls).toHaveLength(1));
    vi.useFakeTimers();
    try {
      await act(async () => last().resolve());
      const tray = screen.getByTestId("upload-tray");
      fireEvent.mouseEnter(tray);
      act(() => vi.advanceTimersByTime(TRAY_CLOSE_MS * 2));
      expect(screen.getByTestId("upload-tray")).toBeTruthy();
      fireEvent.mouseLeave(tray);
      act(() => vi.advanceTimersByTime(TRAY_CLOSE_MS - 100));
      expect(screen.getByTestId("upload-tray")).toBeTruthy();
      act(() => vi.advanceTimersByTime(200));
      expect(screen.queryByTestId("upload-tray")).toBeNull();
    } finally {
      vi.useRealTimers();
    }

    act(() => useUploadStore.getState().enqueue({ items: [item("b.pdf")], emptyFolders: [] }, null));
    await waitFor(() => expect(calls).toHaveLength(2));
    await act(async () => last().reject(new ApiRequestError({ code: "FILES_QUOTA_EXCEEDED", message: "Your files are at their quota" }, 507)));
    vi.useFakeTimers();
    try {
      act(() => vi.advanceTimersByTime(TRAY_CLOSE_MS * 2));
      expect(screen.getByTestId("upload-tray")).toBeTruthy();
    } finally {
      vi.useRealTimers();
    }
  });

  it("shows why an upload failed in words, and tries it again", async () => {
    render(<UploadTray />);
    act(() => useUploadStore.getState().enqueue({ items: [item("big.iso")], emptyFolders: [] }, null));
    await waitFor(() => expect(calls).toHaveLength(1));
    await act(async () => last().reject(new ApiRequestError({ code: "FILES_QUOTA_EXCEEDED", message: "Your files are at their quota" }, 507)));
    const row = await screen.findByTestId("upload-row");
    expect(row.dataset.status).toBe("error");
    expect(within(row).getByText(/Your files are at their quota\. Empty the trash/)).toBeTruthy();
    expect(screen.getByRole("heading", { name: "1 upload failed" })).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Try big.iso again" }));
    await waitFor(() => expect(calls).toHaveLength(2));
    await act(async () => last().resolve());
    await waitFor(() => expect(screen.getByTestId("upload-row").dataset.status).toBe("done"));
  });

  it("asks once what to do with names that are taken, and does that for the rest of the upload", async () => {
    const ask = vi.fn(async () => "rename" as UploadConflict);
    setConflictAsk(ask);
    render(<UploadTray />);
    act(() => useUploadStore.getState().enqueue({ items: [item("a.txt"), item("b.txt")], emptyFolders: [] }, null));
    await waitFor(() => expect(calls).toHaveLength(1));
    await act(async () => last().reject(new ApiRequestError({ code: "FILES_NAME_TAKEN", detail: "a.txt" }, 409)));
    // Sent again, keeping both.
    await waitFor(() => expect(calls).toHaveLength(2));
    expect(ask).toHaveBeenCalledWith("a.txt");
    expect(last().conflict).toBe("rename");
    await act(async () => last().resolve());
    await waitFor(() => expect(calls).toHaveLength(3));
    expect(last().item.path).toBe("b.txt");
    expect(last().conflict).toBe("rename");
    await act(async () => last().resolve());
    expect(ask).toHaveBeenCalledTimes(1);
  });

  it("asks in the app's own dialog; Skip leaves the taken names out", async () => {
    // The question the Files view sets (FilesPanel's useUploadConflictQuestion), here through the shared host.
    const { choose } = await import("@/components/ui/AlertDialog");
    setConflictAsk((name) =>
      choose<UploadConflict>({ title: "A file of that name is already there", message: `“${name}” is already there.`, cancelLabel: "Skip them", choices: [{ value: "rename", label: "Keep both" }] }),
    );
    render(<UploadTray />);
    act(() => useUploadStore.getState().enqueue({ items: [item("a.txt"), item("b.txt")], emptyFolders: [] }, null));
    await waitFor(() => expect(calls).toHaveLength(1));
    await act(async () => last().reject(new ApiRequestError({ code: "FILES_NAME_TAKEN" }, 409)));
    expect(await answerConfirm("Skip them")).toContain("“a.txt” is already there.");
    await waitFor(() => expect(calls).toHaveLength(2));
    await act(async () => last().reject(new ApiRequestError({ code: "FILES_NAME_TAKEN" }, 409)));
    await waitFor(() => expect(screen.getAllByTestId("upload-row").map((r) => r.dataset.status)).toEqual(["skipped", "skipped"]));
  });

  it("a file cancelled while the name question is open is not sent", async () => {
    let answer: (c: UploadConflict) => void = () => {};
    setConflictAsk(() => new Promise((r) => (answer = r)));
    render(<UploadTray />);
    act(() => useUploadStore.getState().enqueue({ items: [item("a.txt")], emptyFolders: [] }, null));
    await waitFor(() => expect(calls).toHaveLength(1));
    await act(async () => last().reject(new ApiRequestError({ code: "FILES_NAME_TAKEN" }, 409)));
    fireEvent.click(screen.getByRole("button", { name: "Cancel a.txt" }));
    await act(async () => answer("rename"));
    await waitFor(() => expect(screen.getByTestId("upload-row").dataset.status).toBe("cancelled"));
    expect(calls).toHaveLength(1);
  });

  it("a full quota fails the rest of the queue at once", async () => {
    render(<UploadTray />);
    act(() => useUploadStore.getState().enqueue({ items: [item("a.iso"), item("b.iso"), item("c.iso")], emptyFolders: [] }, null));
    await waitFor(() => expect(calls).toHaveLength(1));
    await act(async () => last().reject(new ApiRequestError({ code: "FILES_QUOTA_EXCEEDED", message: "Your files are at their quota" }, 507)));
    await waitFor(() => expect(screen.getAllByTestId("upload-row").map((r) => r.dataset.status)).toEqual(["error", "error", "error"]));
    expect(calls).toHaveLength(1);
  });

  it("cancels the file going up", async () => {
    render(<UploadTray />);
    act(() => useUploadStore.getState().enqueue({ items: [item("v.mp4")], emptyFolders: [] }, null));
    await waitFor(() => expect(calls).toHaveLength(1));
    fireEvent.click(screen.getByRole("button", { name: "Cancel v.mp4" }));
    await waitFor(() => expect(screen.getByTestId("upload-row").dataset.status).toBe("cancelled"));
    expect(last().signal?.aborted).toBe(true);
  });
});

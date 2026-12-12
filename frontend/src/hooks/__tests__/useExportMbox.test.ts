import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const apiPost = vi.fn();
const downloadViaLink = vi.fn();
vi.mock("@/lib/api", () => ({
  apiPost: (path: string, body: unknown) => apiPost(path, body),
  downloadViaLink: (path: string, name: string) => downloadViaLink(path, name),
  fetchAccounts: vi.fn(),
}));
const toast = vi.hoisted(() => ({ error: vi.fn(), info: vi.fn() }));
vi.mock("sonner", () => ({ toast }));

import { mboxDownloadPath, useExportMbox } from "../useExportMbox";

beforeEach(() => {
  apiPost.mockReset();
  downloadViaLink.mockReset();
  toast.error.mockReset();
  toast.info.mockReset();
});

describe("export as mbox", () => {
  it("prepares the export, then downloads it by a plain link", async () => {
    apiPost.mockResolvedValue({ token: "t/1", fileName: "Budget 2027.mbox", count: 3 });
    const { result } = renderHook(() => useExportMbox());
    await act(() => result.current({ kind: "thread", folder: "f1", uid: 42 }));

    expect(apiPost).toHaveBeenCalledWith("/export/mbox", { kind: "thread", folder: "f1", uid: 42 });
    expect(downloadViaLink).toHaveBeenCalledWith("/export/mbox/t%2F1", "Budget 2027.mbox");
    expect(toast.info).toHaveBeenCalledWith(expect.stringContaining("Budget 2027.mbox"));
    expect(toast.info).toHaveBeenCalledWith(expect.stringContaining("3"));
    expect(toast.error).not.toHaveBeenCalled();
  });

  it("sends a selection as folder ids and UIDs", async () => {
    apiPost.mockResolvedValue({ token: "t2", fileName: "messages.mbox", count: 2 });
    const { result } = renderHook(() => useExportMbox());
    const selection = { kind: "messages" as const, messages: [{ folder: "f1", uid: 1 }, { folder: "f2", uid: 9 }] };
    await act(() => result.current(selection));
    expect(apiPost).toHaveBeenCalledWith("/export/mbox", selection);
    expect(downloadViaLink).toHaveBeenCalledWith(mboxDownloadPath("t2"), "messages.mbox");
  });

  it("says why when the server refuses (the demo, say) and downloads nothing", async () => {
    apiPost.mockRejectedValue(new Error("Not available in the demo"));
    const { result } = renderHook(() => useExportMbox());
    await act(() => result.current({ kind: "folder", folder: "f1" }));
    expect(downloadViaLink).not.toHaveBeenCalled();
    expect(toast.error).toHaveBeenCalledWith(expect.stringContaining("Not available in the demo"));
  });
});

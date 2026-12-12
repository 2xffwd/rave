import { describe, it, expect, vi, beforeEach } from "vitest";
import type { ReactNode } from "react";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { useUiStore } from "@/stores/useUiStore";
import { selectsAllMatching } from "@/lib/messageSelection";
import { answerConfirm } from "@/test/confirm";
import { SelectAllMatchingBanner } from "../SelectAllMatchingBanner";
import { BulkActionBar } from "../BulkActionBar";

const FOLDERS = ["INBOX", "Archive", "Trash", "Spam", "Work"].map((name) => ({ name, id: `id-${name}`, attributes: [], unread_count: 0, total_count: 0 }));

const api = vi.hoisted(() => ({
  post: vi.fn(async (path: string, body?: unknown): Promise<unknown> => {
    void body;
    if (path === "/bulk-jobs/count") return { count: 5000, capped: false };
    if (path === "/bulk-jobs") return { job_id: "job-1", total: 5000 };
    if (path === "/export/mbox") return { token: "tok", fileName: "INBOX.mbox", count: 5000 };
    return {};
  }),
}));

vi.mock("@/lib/api", async (orig) => ({
  ...(await orig<typeof import("@/lib/api")>()),
  apiPost: (path: string, body?: unknown) => api.post(path, body),
  apiGet: async () => ({ capabilities: [] }),
  downloadViaLink: () => {},
}));
vi.mock("@/hooks/useFolders", () => ({ useFolders: () => ({ data: { folders: FOLDERS } }) }));
vi.mock("@/hooks/useTags", () => ({
  useTags: () => ({ data: { tags: [{ id: "t-1", name: "Work", color: "#0ea5e9" }] } }),
  useBulkAddTag: () => ({ mutate: vi.fn() }),
  useBulkRemoveTag: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/hooks/useSnooze", () => ({ useSnoozedFolder: () => "Snoozed" }));
vi.mock("@/components/mail/SnoozeMenu", () => ({ SnoozePicker: () => null, useSnoozeWithUndo: () => vi.fn(), useUnsnoozeNow: () => vi.fn() }));

function wrapper() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  client.setQueryData(["folders"], { folders: FOLDERS });
  function Wrapper({ children }: { children: ReactNode }) {
    return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
  }
  return Wrapper;
}

/** The body of the last call to `path`. */
function lastBody(path: string): Record<string, unknown> | undefined {
  const call = api.post.mock.calls.filter(([p]) => p === path).at(-1);
  return call?.[1] as Record<string, unknown> | undefined;
}

beforeEach(() => {
  api.post.mockClear();
  useUiStore.setState({
    activeFolder: "INBOX",
    activeYear: null,
    activeSource: null,
    listFilters: [],
    activeTagId: null,
    searchActive: false,
    searchQuery: "",
    selectedMessageUids: [1, 2],
    selectAllMatchingFor: null,
    selectedMessageUid: null,
  });
});

describe("Select all N matching", () => {
  it("is offered once the loaded rows are all selected, and ends with any change of the selection", async () => {
    render(<SelectAllMatchingBanner loaded={2} allLoadedSelected more />, { wrapper: wrapper() });
    const offer = await screen.findByRole("button", { name: "Select all 5,000 matching" });
    expect(screen.getByText("All 2 on screen are selected.")).toBeTruthy();
    expect(lastBody("/bulk-jobs/count")).toEqual({ folder: "id-INBOX", list: "" });

    fireEvent.click(offer);
    expect(selectsAllMatching(useUiStore.getState())).toBe(true);
    expect(await screen.findByText("All 5,000 matching are selected.")).toBeTruthy();

    act(() => useUiStore.getState().toggleBulkSelect(2));
    expect(selectsAllMatching(useUiStore.getState())).toBe(false);
  });

  it("is not offered while rows are left unselected, or when everything is loaded", () => {
    const { rerender } = render(<SelectAllMatchingBanner loaded={2} allLoadedSelected={false} more />, { wrapper: wrapper() });
    rerender(<SelectAllMatchingBanner loaded={2} allLoadedSelected more={false} />);
    expect(screen.queryByTestId("select-all-matching")).toBeNull();
    expect(api.post).not.toHaveBeenCalled();
  });

  it("counts a search with its operators", async () => {
    useUiStore.setState({ searchActive: true, searchQuery: "from:bob is:unread" });
    render(<SelectAllMatchingBanner loaded={2} allLoadedSelected more />, { wrapper: wrapper() });
    await screen.findByRole("button", { name: "Select all 5,000 matching" });
    expect(lastBody("/bulk-jobs/count")).toEqual({ query: "from:bob is:unread" });
  });

  it("runs the selection bar's actions on the server over the whole set", async () => {
    useUiStore.setState({ listFilters: ["unread"] });
    useUiStore.getState().setSelectAllMatching(true);
    render(<BulkActionBar />, { wrapper: wrapper() });
    expect(await screen.findByText("All 5,000 selected")).toBeTruthy();
    // Snoozing stays with the loaded rows.
    expect(screen.queryByRole("button", { name: "Snooze" })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Archive" }));
    await waitFor(() => expect(lastBody("/bulk-jobs")).toBeTruthy());
    expect(lastBody("/bulk-jobs")).toEqual({ set: { folder: "id-INBOX", list: "unread=1" }, action: "archive", to: "id-Archive", expected: 5000 });
    expect(useUiStore.getState().selectedMessageUids).toEqual([]);
  });

  it("Export as mbox takes the whole set too", async () => {
    useUiStore.setState({ listFilters: ["unread"] });
    useUiStore.getState().setSelectAllMatching(true);
    render(<BulkActionBar />, { wrapper: wrapper() });
    await screen.findByText("All 5,000 selected");
    fireEvent.click(screen.getByRole("button", { name: "Export as mbox" }));
    await waitFor(() => expect(lastBody("/export/mbox")).toBeTruthy());
    expect(lastBody("/export/mbox")).toEqual({ kind: "matching", set: { folder: "id-INBOX", list: "unread=1" } });
  });

  it("Delete moves the whole set to the trash; only the trash is deleted for good, after asking (#19)", async () => {
    useUiStore.getState().setSelectAllMatching(true);
    const { unmount } = render(<BulkActionBar />, { wrapper: wrapper() });
    await screen.findByText("All 5,000 selected");
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(lastBody("/bulk-jobs")).toBeTruthy());
    expect(lastBody("/bulk-jobs")).toEqual({ set: { folder: "id-INBOX", list: "" }, action: "trash", to: "id-Trash", expected: 5000 });
    unmount();

    api.post.mockClear();
    useUiStore.setState({ activeFolder: "Trash", selectedMessageUids: [1, 2] });
    useUiStore.getState().setSelectAllMatching(true);
    render(<BulkActionBar />, { wrapper: wrapper() });
    await screen.findByText("All 5,000 selected");
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    expect(await answerConfirm("Cancel")).toContain("5,000 messages");
    expect(lastBody("/bulk-jobs")).toBeUndefined();
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    await answerConfirm("Delete");
    await waitFor(() => expect(lastBody("/bulk-jobs")).toBeTruthy());
    expect(lastBody("/bulk-jobs")).toEqual({ set: { folder: "id-Trash", list: "" }, action: "delete", confirmed: true, expected: 5000 });
  });

  it("asks again with the new count when the set changed before the job started", async () => {
    const { ApiRequestError } = await import("@/lib/apiErrors");
    let refused = false;
    api.post.mockImplementation(async (path: string) => {
      if (path === "/bulk-jobs/count") return { count: 5000, capped: false };
      if (path === "/bulk-jobs" && !refused) {
        refused = true;
        throw new ApiRequestError({ code: "BULK_SET_CHANGED", message: "changed", status: 409, detail: "4990" }, 409);
      }
      if (path === "/bulk-jobs") return { job_id: "job-1", total: 4990 };
      return {};
    });
    useUiStore.getState().setSelectAllMatching(true);
    render(<BulkActionBar />, { wrapper: wrapper() });
    await screen.findByText("All 5,000 selected");
    fireEvent.click(screen.getByRole("button", { name: "Archive" }));
    expect(await answerConfirm("Go on")).toMatch(/4,?990 messages/);
    await waitFor(() => expect(lastBody("/bulk-jobs")).toEqual({ set: { folder: "id-INBOX", list: "" }, action: "archive", to: "id-Archive", expected: 4990 }));
  });
});

import { describe, it, expect, vi, beforeEach } from "vitest";
import type { ReactNode } from "react";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { useUiStore } from "@/stores/useUiStore";
import { answerConfirm } from "@/test/confirm";
import { BulkActionBar } from "../BulkActionBar";

const FOLDERS = ["INBOX", "Archive", "Trash", "Spam", "Homelab", "Snoozed"].map((name) => ({ name, id: `id-${name}`, attributes: [], unread_count: 0, total_count: 0 }));

/*
 * The folder "Homelab" in conversation view: 14 alerts in two conversations
 * (uids 1-11, newest 11, and 12-14, newest 14) between mail of its own (20,
 * 21). The list shows rows 21, 14, 11 and 20; Ctrl-click on the first and the
 * last row of a conversation selects their newest messages only.
 */
const CONVERSATIONS: Record<number, number[]> = {
  11: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11],
  14: [12, 13, 14],
  20: [20],
  21: [21],
};

const api = vi.hoisted(() => ({
  gone: new Set<number>(),
  post: vi.fn(async (path: string, body?: unknown): Promise<unknown> => {
    const { uids } = body as { uids: number[] };
    if (path.endsWith("/conversations")) {
      const present = uids.filter((u) => !api.gone.has(u));
      return {
        uids: present.flatMap((u) => CONVERSATIONS[u] ?? [u]).filter((u) => !api.gone.has(u)),
        missing: uids.filter((u) => api.gone.has(u)),
      };
    }
    if (path === "/export/mbox") return { token: "tok", fileName: "x.mbox", count: 1 };
    if (path === "/messages/move/bulk" || path.endsWith("/delete/bulk")) {
      return { failed_uids: uids.filter((u) => api.gone.has(u)) };
    }
    return {};
  }),
  patch: vi.fn(async (path: string, body?: unknown): Promise<unknown> => {
    void path;
    void body;
    return { failed_uids: [] };
  }),
}));

const toasts = vi.hoisted(() => ({ warning: vi.fn(), error: vi.fn() }));
const unsnoozeNow = vi.hoisted(() => vi.fn());
vi.mock("sonner", async (orig) => {
  const real = await orig<typeof import("sonner")>();
  return { ...real, toast: Object.assign(vi.fn(), real.toast, toasts) };
});

vi.mock("@/lib/api", async (orig) => ({
  ...(await orig<typeof import("@/lib/api")>()),
  apiPost: (path: string, body?: unknown) => api.post(path, body),
  apiPatch: (path: string, body?: unknown) => api.patch(path, body),
  apiGet: async () => ({ capabilities: [] }),
  downloadViaLink: () => {},
}));
vi.mock("@/hooks/useFolders", () => ({ useFolders: () => ({ data: { folders: FOLDERS } }) }));
vi.mock("@/hooks/useTags", () => ({
  useTags: () => ({ data: { tags: [] } }),
  useBulkAddTag: () => ({ mutate: vi.fn() }),
  useBulkRemoveTag: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/hooks/useSnooze", () => ({ useSnoozedFolder: () => "Snoozed" }));
vi.mock("@/components/mail/SnoozeMenu", () => ({ SnoozePicker: () => null, useSnoozeWithUndo: () => vi.fn(), useUnsnoozeNow: () => unsnoozeNow }));

let client: QueryClient;
function wrapper() {
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  client.setQueryData(["folders"], { folders: FOLDERS });
  function Wrapper({ children }: { children: ReactNode }) {
    return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
  }
  return Wrapper;
}

const bodies = (path: string) =>
  api.post.mock.calls.filter(([p]) => p === path).map(([, b]) => b as Record<string, unknown>);

beforeEach(() => {
  api.post.mockClear();
  api.patch.mockClear();
  api.gone.clear();
  toasts.warning.mockClear();
  unsnoozeNow.mockClear();
  useUiStore.setState({
    activeFolder: "Homelab",
    activeYear: null,
    activeSource: null,
    listFilters: [],
    activeTagId: null,
    searchActive: false,
    searchQuery: "",
    conversationView: true,
    selectedMessageUids: [14, 11],
    selectAllMatchingFor: null,
    selectedMessageUid: null,
  });
});

describe("Acting on conversation rows", () => {
  it("Delete moves every message of the selected conversations in the folder to the trash", async () => {
    render(<BulkActionBar />, { wrapper: wrapper() });
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(bodies("/messages/move/bulk")).toHaveLength(1));
    expect(bodies("/messages/id-Homelab/conversations")).toEqual([{ uids: [14, 11], list: "" }]);
    const move = bodies("/messages/move/bulk")[0];
    expect(move.from_folder).toBe("id-Homelab");
    expect(move.to_folder).toBe("id-Trash");
    expect([...(move.uids as number[])].sort((a, b) => a - b)).toEqual([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14]);
    expect(useUiStore.getState().selectedMessageUids).toEqual([]);
    expect(toasts.warning).not.toHaveBeenCalled();
  });

  it("a conversation's row alone takes its whole conversation, with the list's filters", async () => {
    useUiStore.setState({ selectedMessageUids: [11], listFilters: ["unread"] });
    render(<BulkActionBar />, { wrapper: wrapper() });
    fireEvent.click(screen.getByRole("button", { name: "Archive" }));
    await waitFor(() => expect(bodies("/messages/move/bulk")).toHaveLength(1));
    expect(bodies("/messages/id-Homelab/conversations")).toEqual([{ uids: [11], list: "unread=1" }]);
    expect(bodies("/messages/move/bulk")[0]).toMatchObject({ to_folder: "id-Archive", uids: CONVERSATIONS[11] });
  });

  it("rows already gone are reported and the list loaded again instead of nothing happening", async () => {
    api.gone.add(14);
    render(<BulkActionBar />, { wrapper: wrapper() });
    const invalidate = vi.spyOn(client, "invalidateQueries");
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(bodies("/messages/move/bulk")).toHaveLength(1));
    // The row gone already is sent along: the server reports it as not found.
    expect(bodies("/messages/move/bulk")[0].uids).toEqual([...CONVERSATIONS[11], 14]);
    await waitFor(() => expect(toasts.warning).toHaveBeenCalledWith("1 message could not be found and was skipped"));
    expect(invalidate).toHaveBeenCalledWith({ queryKey: ["messages", "Homelab"] });
  });

  it("in the trash the question counts every message deleted for good", async () => {
    useUiStore.setState({ activeFolder: "Trash", selectedMessageUids: [14] });
    render(<BulkActionBar />, { wrapper: wrapper() });
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    expect(await answerConfirm("Delete")).toContain("3 messages");
    await waitFor(() => expect(bodies("/messages/id-Trash/delete/bulk")).toEqual([{ uids: [12, 13, 14] }]));
  });

  it("mark as read takes the conversations; star stays with the row's own message", async () => {
    const { unmount } = render(<BulkActionBar />, { wrapper: wrapper() });
    fireEvent.click(screen.getByRole("button", { name: "Mark as read" }));
    await waitFor(() => expect(api.patch).toHaveBeenCalledTimes(1));
    expect((api.patch.mock.calls[0][1] as { uids: number[] }).uids).toHaveLength(14);
    unmount();

    api.post.mockClear();
    api.patch.mockClear();
    useUiStore.setState({ selectedMessageUids: [14, 11] });
    render(<BulkActionBar />, { wrapper: wrapper() });
    fireEvent.click(screen.getByRole("button", { name: "Star" }));
    await waitFor(() => expect(api.patch).toHaveBeenCalledTimes(1));
    expect(api.patch.mock.calls[0][1]).toEqual({ uids: [14, 11], flags: ["\\Flagged"], add: true });
    expect(bodies("/messages/id-Homelab/conversations")).toEqual([]);
  });

  it("Unsnooze on a conversation row wakes every snoozed message of it", async () => {
    useUiStore.setState({ activeFolder: "Snoozed", selectedMessageUids: [14] });
    render(<BulkActionBar />, { wrapper: wrapper() });
    fireEvent.click(screen.getByRole("button", { name: "Unsnooze" }));
    await waitFor(() => expect(unsnoozeNow).toHaveBeenCalledTimes(1));
    expect(bodies("/messages/id-Snoozed/conversations")).toEqual([{ uids: [14], list: "" }]);
    expect(unsnoozeNow).toHaveBeenCalledWith([12, 13, 14]);
    expect(useUiStore.getState().selectedMessageUids).toEqual([]);
  });

  it("Export as mbox takes each row's whole conversation, across folders (#80)", async () => {
    render(<BulkActionBar />, { wrapper: wrapper() });
    fireEvent.click(screen.getByRole("button", { name: "Export as mbox" }));
    await waitFor(() => expect(bodies("/export/mbox")).toHaveLength(1));
    // The server takes each row's conversation (replies in Sent too); the
    // folder's own grouping is not asked for.
    expect(bodies("/export/mbox")[0]).toEqual({
      kind: "threads",
      messages: [{ folder: "id-Homelab", uid: 14 }, { folder: "id-Homelab", uid: 11 }],
    });
    expect(bodies("/messages/id-Homelab/conversations")).toEqual([]);
  });

  it("with conversations off, Export as mbox takes the selected messages", async () => {
    useUiStore.setState({ conversationView: false });
    render(<BulkActionBar />, { wrapper: wrapper() });
    fireEvent.click(screen.getByRole("button", { name: "Export as mbox" }));
    await waitFor(() => expect(bodies("/export/mbox")).toHaveLength(1));
    expect(bodies("/export/mbox")[0]).toEqual({
      kind: "messages",
      messages: [{ folder: "id-Homelab", uid: 14 }, { folder: "id-Homelab", uid: 11 }],
    });
  });

  it("with conversations off each row is just its message", async () => {
    useUiStore.setState({ conversationView: false });
    render(<BulkActionBar />, { wrapper: wrapper() });
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(bodies("/messages/move/bulk")).toHaveLength(1));
    expect(bodies("/messages/id-Homelab/conversations")).toEqual([]);
    expect(bodies("/messages/move/bulk")[0].uids).toEqual([14, 11]);
  });
});

import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { Folder, FolderId } from "@/types/folder";
import { useUiStore } from "@/stores/useUiStore";

const { mockApiGet, mockApiPost, mockApiPut } = vi.hoisted(() => ({ mockApiGet: vi.fn(), mockApiPost: vi.fn(), mockApiPut: vi.fn() }));
vi.mock("@/lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api")>()),
  apiGet: mockApiGet,
  apiPost: mockApiPost,
  apiPut: mockApiPut,
}));

const folder = (name: string, delimiter: string | null, attributes: string[] = []): Folder => ({
  id: `id-${name}` as FolderId,
  name,
  delimiter,
  attributes,
  is_subscribed: true,
  total_count: 0,
  unread_count: 0,
  recent_messages: [],
});

let folders: Folder[] = [];

vi.mock("@/hooks/useFolders", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useFolders")>()),
  useFolders: () => ({ data: { folders }, isLoading: false, isError: false, refetch: vi.fn() }),
}));
vi.mock("@/hooks/useQuota", () => ({ useQuota: () => ({ data: undefined }) }));
vi.mock("@/hooks/usePgp", () => ({ useServerCapability: () => false }));
vi.mock("@/hooks/useMessages", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useMessages")>()),
  useMoveMessage: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/components/accounts/AccountSwitcher", () => ({ AccountSwitcher: () => null }));
vi.mock("@/components/mail/TagSection", () => ({ TagSection: () => null }));
vi.mock("@/components/mail/SavedSearchSection", () => ({ SavedSearchSection: () => null }));
vi.mock("@/components/shared/OutboxFolderRow", () => ({ OutboxFolderRow: () => null }));

import { FolderTree } from "../FolderTree";
import { MoveToFolderMenu } from "../MoveToFolderMenu";
import { toast } from "sonner";

function renderTree(list: Folder[]) {
  folders = list;
  const queryClient = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  queryClient.setQueryData(["folders"], { folders: list });
  render(createElement(QueryClientProvider, { client: queryClient }, createElement(FolderTree)));
  return queryClient;
}

/** Right-click the folder row showing `label`. */
function openMenu(label: string) {
  fireEvent.contextMenu(screen.getByRole("button", { name: label }));
}

/** Close the open menu and wait for it to leave. */
async function closeMenu() {
  fireEvent.keyDown(document, { key: "Escape" });
  await waitFor(() => expect(screen.queryByRole("button", { name: "Mark all as read" })).toBeNull());
}

/** Pick "New subfolder…", type `name` and create. */
async function createSubfolder(label: string, name: string) {
  openMenu(label);
  fireEvent.click(screen.getByRole("button", { name: "New subfolder…" }));
  const dialog = await screen.findByRole("dialog");
  expect(within(dialog).getByText(`New folder in ${label}`)).toBeTruthy();
  fireEvent.change(within(dialog).getByPlaceholderText("Folder name"), { target: { value: name } });
  fireEvent.click(within(dialog).getByRole("button", { name: "Create" }));
}

describe("FolderTree: new subfolder", () => {
  beforeEach(() => {
    window.localStorage.clear();
    useUiStore.setState({ activeFolder: "INBOX", activeYear: null, activeSource: null, searchQuery: "", searchActive: false });
    mockApiGet.mockImplementation(() => new Promise(() => {}));
    mockApiPost.mockResolvedValue({ status: "created" });
  });
  afterEach(() => {
    mockApiGet.mockReset();
    mockApiPost.mockReset();
  });

  it("offers it on folders that can have children, not on \\NoInferiors ones", async () => {
    renderTree([folder("INBOX", "/"), folder("Projects", "/"), folder("Flat", "/", ["\\NoInferiors"])]);

    openMenu("Projects");
    expect(screen.getByRole("button", { name: "New subfolder…" })).toBeTruthy();
    await closeMenu();
    // The inbox can have subfolders too (Dovecot).
    openMenu("Inbox");
    expect(screen.getByRole("button", { name: "New subfolder…" })).toBeTruthy();
    await closeMenu();

    openMenu("Flat");
    expect(screen.getAllByRole("button", { name: "Mark all as read" }).length).toBeGreaterThan(0);
    expect(screen.queryByRole("button", { name: "New subfolder…" })).toBeNull();
  });

  it("creates parent/name with only the new part encoded, then opens the parent and goes to it", async () => {
    // The parent's own name is already IMAP UTF-7 ("Kvitton Å" = "Kvitton &AMU-").
    renderTree([folder("INBOX", "/"), folder("Kvitton &AMU-", "/"), folder("Kvitton &AMU-/2025", "/")]);
    // Collapsed earlier: its child is hidden.
    fireEvent.click(screen.getByRole("button", { name: "Collapse folder" }));
    expect(screen.queryByRole("button", { name: "2025" })).toBeNull();

    await createSubfolder("Kvitton Å", "Årsvis");

    await waitFor(() =>
      expect(mockApiPost).toHaveBeenCalledWith("/folders", { name: "Kvitton &AMU-/&AMU-rsvis" }),
    );
    await waitFor(() => expect(useUiStore.getState().activeFolder).toBe("Kvitton &AMU-/&AMU-rsvis"));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    expect(screen.getByRole("button", { name: "Collapse folder" }).getAttribute("aria-expanded")).toBe("true");
    expect(screen.getByRole("button", { name: "2025" })).toBeTruthy();
  });

  it("uses the server's delimiter, and refuses a name containing it", async () => {
    renderTree([folder("INBOX", "."), folder("INBOX.Lists", ".")]);

    openMenu("Inbox");
    fireEvent.click(screen.getByRole("button", { name: "New subfolder…" }));
    const dialog = await screen.findByRole("dialog");
    const input = within(dialog).getByPlaceholderText("Folder name");
    const create = within(dialog).getByRole("button", { name: "Create" });

    fireEvent.change(input, { target: { value: "v1.2" } });
    expect(within(dialog).getByText(/can't contain “\.”/)).toBeTruthy();
    expect((create as HTMLButtonElement).disabled).toBe(true);

    fireEvent.change(input, { target: { value: "Work" } });
    fireEvent.click(create);
    await waitFor(() => expect(mockApiPost).toHaveBeenCalledWith("/folders", { name: "INBOX.Work" }));
  });

  it("is not offered when the server has no hierarchy delimiter", () => {
    renderTree([folder("INBOX", null), folder("Flat", null)]);
    openMenu("Flat");
    expect(screen.queryByRole("button", { name: "New subfolder…" })).toBeNull();
  });
});

describe("Unread and pinned sidebar", () => {
  beforeEach(() => {
    window.localStorage.clear();
    useUiStore.setState({ activeFolder: "INBOX", activeYear: null, activeSource: null });
    mockApiGet.mockImplementation(() => new Promise(() => {}));
    mockApiPut.mockReset();
  });

  it("reveals matching paths, keeps the open folder and restores collapsed branches", async () => {
    window.localStorage.setItem("rav-collapsed-folders", JSON.stringify(["Work"]));
    const customers = { ...folder("Work.Customers", "."), unread_count: 1 };
    const list = [folder("INBOX", "."), folder("Work", "."), customers, folder("Work.Quiet", "."),
      { ...folder("Drafts", "."), total_count: 2 }];
    const queryClient = renderTree(list);
    const view = screen.getByRole("combobox", { name: "Folder view" });
    mockApiPut.mockResolvedValue({ folder_view: "unread_pinned", pinned_folders: ["Work"] });
    fireEvent.change(view, { target: { value: "unread_pinned" } });
    expect(await screen.findByText("Customers")).toBeTruthy();
    expect(screen.queryByText("Quiet")).toBeNull();
    // Drafts holds two drafts (always read): waiting work, so it shows too.
    expect(screen.getByText("Drafts")).toBeTruthy();
    fireEvent.click(screen.getByText("Customers"));
    folders = list.map(f => ({ ...f, unread_count: 0 }));
    act(() => { queryClient.setQueryData(["display-preferences"], { folder_view: "unread_pinned", pinned_folders: [] }); });
    await waitFor(() => expect(screen.queryByLabelText("Pinned")).toBeNull());
    expect(screen.getByText("Customers")).toBeTruthy();
    // Inbox is always shown (#131), with nothing unread too.
    expect(screen.getByText("Inbox")).toBeTruthy();
    act(() => useUiStore.getState().setActiveFolder("INBOX"));
    expect(screen.queryByText("Work")).toBeNull();
    mockApiPut.mockResolvedValue({ folder_view: "all", pinned_folders: [] });
    fireEvent.change(view, { target: { value: "all" } });
    expect(await screen.findByText("Work")).toBeTruthy();
    expect(screen.queryByText("Customers")).toBeNull();
    expect(screen.getByText("Drafts")).toBeTruthy();
  });

  it("hides an empty Drafts in the filtered view", async () => {
    const queryClient = renderTree([folder("INBOX", "."), { ...folder("Drafts", "."), total_count: 0 }]);
    act(() => { queryClient.setQueryData(["display-preferences"], { folder_view: "unread_pinned", pinned_folders: [] }); });
    await waitFor(() => expect(screen.queryByText("Drafts")).toBeNull());
  });

  it("keeps the confirmed view when saving fails", async () => {
    const errorToast = vi.spyOn(toast, "error");
    try {
      renderTree([folder("Quiet", "/")]);
      mockApiPut.mockRejectedValue(new Error("offline"));
      const view = screen.getByRole("combobox", { name: "Folder view" }) as HTMLSelectElement;
      fireEvent.change(view, { target: { value: "unread_pinned" } });
      await waitFor(() => expect(errorToast).toHaveBeenCalledWith(expect.stringContaining("offline")));
      expect(view.value).toBe("all");
      expect(screen.getByText("Quiet")).toBeTruthy();
    } finally {
      errorToast.mockRestore();
    }
  });

  it("keeps a hidden folder available in the move menu", async () => {
    const queryClient = renderTree([folder("INBOX", "/"), folder("Quiet", "/")]);
    act(() => { queryClient.setQueryData(["display-preferences"], { folder_view: "unread_pinned" }); });
    await waitFor(() => expect(screen.queryByText("Quiet")).toBeNull());
    const move = vi.fn();
    render(<QueryClientProvider client={queryClient}>
      <MoveToFolderMenu currentFolder="INBOX" onMove={move} open />
    </QueryClientProvider>);
    fireEvent.click(screen.getByRole("button", { name: "Quiet" }));
    expect(move).toHaveBeenCalledWith("Quiet");
  });

  it("pins an optional system folder from its touch menu and unpins it from the context menu", async () => {
    renderTree([folder("Spam", "/")]);
    mockApiPut.mockResolvedValue({ folder_view: "unread_pinned", pinned_folders: ["Spam"] });
    fireEvent.click(screen.getByRole("button", { name: "Folder options" }));
    fireEvent.click(screen.getByRole("button", { name: "Always show" }));
    await waitFor(() => expect(mockApiPut).toHaveBeenCalledWith("/settings/display", { folder_pin: { name: "Spam", pinned: true } }));
    await screen.findByLabelText("Pinned");
    fireEvent.contextMenu(screen.getByText("Spam"));
    mockApiPut.mockResolvedValue({ folder_view: "unread_pinned", pinned_folders: [] });
    fireEvent.click(screen.getByRole("button", { name: "Unpin" }));
    await screen.findByText("No unread or pinned folders.");
    expect(screen.getByRole("option", { name: "All folders" })).toBeTruthy();
  });

  it("always shows Inbox, Sent and Trash, and offers no Unpin for them (#131)", async () => {
    useUiStore.setState({ activeFolder: "Work" });
    const list = [folder("INBOX", "/"), folder("Drafts", "/", ["\\Drafts"]), folder("Sent Items", "/", ["\\Sent"]),
      folder("Junk", "/", ["\\Junk"]), folder("Deleted Items", "/", ["\\Trash"]), folder("Work", "/"), folder("Quiet", "/")];
    const queryClient = renderTree(list);
    // As after a reload: only the server's saved view, no pins at all.
    act(() => { queryClient.setQueryData(["display-preferences"], { folder_view: "unread_pinned", pinned_folders: [] }); });
    await waitFor(() => expect(screen.queryByText("Quiet")).toBeNull());
    for (const name of ["Inbox", "Sent Items", "Deleted Items", "Work"]) expect(screen.getByText(name)).toBeTruthy();
    expect(screen.queryByText("Drafts")).toBeNull();
    expect(screen.queryByText("Junk")).toBeNull();
    expect(screen.queryByLabelText("Pinned")).toBeNull();
    for (const name of ["Inbox", "Sent Items", "Deleted Items"]) {
      fireEvent.contextMenu(screen.getByText(name));
      expect(screen.getAllByRole("button", { name: "Mark all as read" }).length).toBeGreaterThan(0);
      expect(screen.queryByRole("button", { name: "Unpin" })).toBeNull();
      expect(screen.queryByRole("button", { name: "Always show" })).toBeNull();
      fireEvent.mouseDown(document.body);
      fireEvent.keyDown(document, { key: "Escape" });
    }
    const row = screen.getByText("Sent Items").closest("div")!;
    fireEvent.click(within(row).getByRole("button", { name: "Folder options" }));
    expect(screen.queryByRole("button", { name: "Unpin" })).toBeNull();
  });

  it("puts the pin in an ordinary folder's icon, never beside the row or on a special folder (#132)", async () => {
    useUiStore.setState({ activeFolder: "INBOX" });
    const list = [folder("INBOX", "/"), folder("Drafts", "/", ["\\Drafts"]), folder("Projects", "/"),
      folder("Projects/Receipts", "/"), folder("Work", "/")];
    const queryClient = renderTree(list);
    const rowOf = (name: string) => screen.getByText(name).closest("button")!;
    const prefs = (pins: string[]) => act(() => {
      queryClient.setQueryData(["display-preferences"], { folder_view: "unread_pinned", pinned_folders: pins });
    });
    prefs(["Work", "Drafts", "Projects/Receipts"]);
    await screen.findByText("Receipts");
    // No separate pin beside any row.
    expect(document.querySelector(".lucide-pin")).toBeNull();
    // An ordinary folder: the pinned folder icon, named for screen readers.
    const work = within(rowOf("Work")).getByLabelText("Pinned");
    expect(work.getAttribute("data-icon")).toBe("folder-pin");
    expect(within(rowOf("Receipts")).getByLabelText("Pinned").getAttribute("data-icon")).toBe("folder-pin");
    // Drafts keeps its own icon; it is pinned all the same.
    const drafts = within(rowOf("Drafts")).getByLabelText("Pinned");
    expect(drafts.getAttribute("data-icon")).toBeNull();
    expect(drafts.classList.contains("lucide-file-text")).toBe(true);
    // Inbox is always pinned, and nothing marks it.
    expect(within(rowOf("Inbox")).queryByLabelText("Pinned")).toBeNull();
    // Projects shows only as the path to Receipts: not pinned itself.
    expect(within(rowOf("Projects")).queryByLabelText("Pinned")).toBeNull();
    expect(rowOf("Projects").querySelector("[data-icon=folder-pin]")).toBeNull();
    // Unpinned again: the plain folder icon.
    prefs(["Work"]);
    await waitFor(() => expect(screen.queryByText("Receipts")).toBeNull());
    mockApiPut.mockResolvedValue({ folder_view: "all", pinned_folders: [] });
    fireEvent.change(screen.getByRole("combobox", { name: "Folder view" }), { target: { value: "all" } });
    await screen.findByText("Projects");
    await waitFor(() => expect(within(rowOf("Work")).queryByLabelText("Pinned")).toBeNull());
    expect(rowOf("Work").querySelector(".lucide-folder")).toBeTruthy();
    expect(rowOf("Work").querySelector("[data-icon=folder-pin]")).toBeNull();
  });

  it("drops ancestors with no reason left to show as soon as a nested folder is unpinned (#133)", async () => {
    useUiStore.setState({ activeFolder: "INBOX" });
    const list = [folder("INBOX", "/"), folder("Projects", "/"), folder("Projects/Receipts", "/"),
      folder("Projects/Receipts/2026", "/"), folder("Projects/Plans", "/")];
    const queryClient = renderTree(list);
    act(() => {
      queryClient.setQueryData(["display-preferences"], { folder_view: "unread_pinned", pinned_folders: ["Projects/Receipts/2026"] });
    });
    expect(await screen.findByText("2026")).toBeTruthy();
    expect(screen.getByText("Projects")).toBeTruthy();
    expect(screen.getByText("Receipts")).toBeTruthy();
    mockApiPut.mockResolvedValue({ folder_view: "unread_pinned", pinned_folders: [] });
    fireEvent.contextMenu(screen.getByText("2026"));
    fireEvent.click(screen.getByRole("button", { name: "Unpin" }));
    await waitFor(() => expect(screen.queryByText("2026")).toBeNull());
    expect(screen.queryByText("Receipts")).toBeNull();
    expect(screen.queryByText("Projects")).toBeNull();
    expect(screen.getByText("Inbox")).toBeTruthy();
  });

  it("keeps an ancestor that still has a reason of its own or another child to show (#133)", async () => {
    const list = [folder("INBOX", "/"), folder("Projects", "/"), folder("Projects/Receipts", "/"),
      folder("Projects/Plans", "/"), folder("Clients", "/"), folder("Clients/Acme", "/"),
      { ...folder("Home", "/"), unread_count: 2 }, folder("Home/Bills", "/"), folder("Open", "/"), folder("Open/Child", "/")];
    useUiStore.setState({ activeFolder: "Open" });
    const queryClient = renderTree(list);
    const prefs = (pins: string[]) => act(() => {
      queryClient.setQueryData(["display-preferences"], { folder_view: "unread_pinned", pinned_folders: pins });
    });
    prefs(["Projects/Receipts", "Projects/Plans", "Clients", "Clients/Acme", "Home/Bills", "Open/Child"]);
    expect(await screen.findByText("Receipts")).toBeTruthy();
    prefs(["Projects/Plans", "Clients"]);
    await waitFor(() => expect(screen.queryByText("Receipts")).toBeNull());
    // Another pinned child, its own pin, its own unread mail, the open folder.
    expect(screen.getByText("Projects")).toBeTruthy();
    expect(screen.getByText("Plans")).toBeTruthy();
    expect(screen.getByText("Clients")).toBeTruthy();
    expect(screen.queryByText("Acme")).toBeNull();
    expect(screen.getByText("Home")).toBeTruthy();
    expect(screen.queryByText("Bills")).toBeNull();
    expect(screen.getByText("Open")).toBeTruthy();
    expect(screen.queryByText("Child")).toBeNull();
    prefs([]);
    await waitFor(() => expect(screen.queryByText("Projects")).toBeNull());
    expect(screen.queryByText("Clients")).toBeNull();
  });
});

import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAuthStore } from "@/stores/useAuthStore";
import { useUiStore } from "@/stores/useUiStore";
import { resetUploads, useUploadStore } from "@/stores/useUploadStore";
import { closesOnEscape, expectFocusTrapped, expectNoAxeViolations, openDialog } from "@/test/dialog";
import { entry, requests, stubFilesServer } from "@/test/filesServer";
import { fakeViewport, resetViewport } from "@/test/viewport";
import { FilesPanel } from "../FilesPanel";

const toasts = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn(), info: vi.fn() }));
vi.mock("sonner", () => ({ toast: toasts }));

const ITEMS = [
  entry({ id: 1, name: "Projects", kind: "folder" }),
  entry({ id: 2, name: "Specs", kind: "folder", parent_id: 1 }),
  entry({ id: 3, name: "budget.xlsx", file_type: "sheets", size: 4096, mime: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" }),
  entry({ id: 4, name: "Archive", kind: "folder" }),
  entry({ id: 5, name: "notes.txt", file_type: "other", mime: "text/plain", parent_id: 1 }),
];

function renderPanel() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <FilesPanel />
    </QueryClientProvider>,
  );
}

const names = () => screen.getAllByTestId("file-name").map((b) => b.textContent);

describe("the Files view", () => {
  beforeEach(() => {
    fakeViewport(1280, 800);
    useAuthStore.setState({ accounts: [{ id: "a1", email: "alice@example.com", imapHost: "imap", smtpHost: "smtp" }], activeAccountId: "a1" });
    act(() => useUiStore.setState({ viewMode: "files", filesPlace: null }));
    resetUploads();
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    resetViewport();
  });

  it("lists My files with folders first, and opens a folder with its path", async () => {
    stubFilesServer({ items: ITEMS });
    renderPanel();
    await waitFor(() => expect(names()).toEqual(["Archive", "Projects", "budget.xlsx"]));
    // The tree in the sidebar has the top folders.
    const sidebar = screen.getByTestId("files-sidebar");
    expect(within(sidebar).getByRole("button", { name: "Projects" })).toBeTruthy();
    fireEvent.click(screen.getAllByTestId("file-name")[1]);
    expect(useUiStore.getState().filesPlace).toBe("1");
    await waitFor(() => expect(names()).toEqual(["Specs", "notes.txt"]));
    const path = screen.getByRole("navigation", { name: "Path" });
    expect(within(path).getByRole("button", { name: "Projects" }).getAttribute("aria-current")).toBe("location");
  });

  it("sorts by a column", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS });
    renderPanel();
    await waitFor(() => expect(names()).toHaveLength(3));
    fireEvent.click(screen.getByRole("button", { name: "Size" }));
    await waitFor(() => expect(requests(fetchMock, "GET", /^\/files\?.*sort=size/)).not.toHaveLength(0));
    expect(screen.getByRole("columnheader", { name: /Size/ }).getAttribute("aria-sort")).toBe("ascending");
  });

  it("makes a new folder in the shared dialog", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS });
    renderPanel();
    await waitFor(() => expect(names()).toHaveLength(3));
    const opener = screen.getByRole("button", { name: "New folder" });
    const dialog = await openDialog(opener, "New folder");
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    fireEvent.change(within(dialog).getByLabelText("Folder name"), { target: { value: "Receipts" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(requests(fetchMock, "POST", "/files/folders")).toEqual([{ url: "/files/folders", body: { name: "Receipts" } }]));
    await waitFor(() => expect(names()).toContain("Receipts"));
  });

  it("renames from the row's menu, and Escape closes the dialog back to the list", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS });
    renderPanel();
    await waitFor(() => expect(names()).toHaveLength(3));
    const menu = screen.getByRole("button", { name: "Actions for budget.xlsx" });
    fireEvent.pointerDown(menu, { button: 0, pointerType: "mouse" });
    fireEvent.click(await screen.findByRole("menuitem", { name: "Rename" }));
    const dialog = await screen.findByRole("dialog", { name: "Rename budget.xlsx" });
    await expectNoAxeViolations(dialog);
    const input = within(dialog).getByLabelText("Name") as HTMLInputElement;
    expect(input.value).toBe("budget.xlsx");
    fireEvent.change(input, { target: { value: "budget 2027.xlsx" } });
    fireEvent.submit(input.closest("form")!);
    await waitFor(() => expect(requests(fetchMock, "PATCH", "/files/3")[0]?.body).toEqual({ name: "budget 2027.xlsx" }));
    await waitFor(() => expect(names()).toContain("budget 2027.xlsx"));

    fireEvent.pointerDown(screen.getByRole("button", { name: "Actions for Archive" }), { button: 0, pointerType: "mouse" });
    fireEvent.click(await screen.findByRole("menuitem", { name: "Rename" }));
    await closesOnEscape(await screen.findByRole("dialog", { name: "Rename Archive" }));
  });

  it("moves the selection into a folder picked in the folder dialog", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS });
    renderPanel();
    await waitFor(() => expect(names()).toHaveLength(3));
    fireEvent.click(screen.getByRole("checkbox", { name: "Select budget.xlsx" }));
    fireEvent.click(screen.getByRole("checkbox", { name: "Select Archive" }));
    const bar = screen.getByTestId("files-selection-bar");
    expect(within(bar).getByText("2 selected")).toBeTruthy();
    const dialog = await openDialog(within(bar).getByRole("button", { name: "Move to…" }), "Move 2 items");
    await expectNoAxeViolations(dialog);
    // The folder being moved cannot be chosen.
    await waitFor(() => expect((within(dialog).getByRole("button", { name: "Archive" }) as HTMLButtonElement).disabled).toBe(true));
    fireEvent.click(within(dialog).getByRole("button", { name: "Projects" }));
    await waitFor(() => expect(within(dialog).getByRole("button", { name: "Specs" })).toBeTruthy());
    fireEvent.click(within(dialog).getByRole("button", { name: "Move here" }));
    await waitFor(() => expect(requests(fetchMock, "PATCH", /^\/files\/\d+$/).map((r) => [r.url, r.body.parent_id])).toEqual([["/files/3", 1], ["/files/4", 1]]));
    await waitFor(() => expect(names()).toEqual(["Projects"]));
  });

  it("puts deleted items in the trash, where they are restored or deleted forever after asking", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS });
    renderPanel();
    await waitFor(() => expect(names()).toHaveLength(3));
    fireEvent.click(screen.getByRole("checkbox", { name: "Select budget.xlsx" }));
    fireEvent.click(within(screen.getByTestId("files-selection-bar")).getByRole("button", { name: "Move to trash" }));
    await waitFor(() => expect(requests(fetchMock, "DELETE", "/files/3")).toHaveLength(1));
    await waitFor(() => expect(names()).toEqual(["Archive", "Projects"]));

    fireEvent.click(within(screen.getByTestId("files-sidebar")).getByRole("button", { name: "Trash" }));
    await waitFor(() => expect(names()).toEqual(["budget.xlsx"]));
    const dialog = await openDialog(screen.getByRole("button", { name: "Empty trash" }), "Empty the trash?", "alertdialog");
    await expectNoAxeViolations(dialog);
    expect(dialog.textContent).toContain("1 item is deleted forever");
    fireEvent.click(within(dialog).getByRole("button", { name: "Empty trash" }));
    await waitFor(() => expect(requests(fetchMock, "POST", "/files/trash/empty")).toEqual([{ url: "/files/trash/empty", body: {} }]));
    await waitFor(() => expect(screen.getByTestId("files-empty").textContent).toContain("The trash is empty"));
  });

  it("restores from the trash", async () => {
    const { fetchMock } = stubFilesServer({ items: [...ITEMS, entry({ id: 9, name: "old.pdf", file_type: "pdf", trashed_at: 1765000000 })] });
    act(() => useUiStore.setState({ filesPlace: "trash" }));
    renderPanel();
    await waitFor(() => expect(names()).toEqual(["old.pdf"]));
    fireEvent.pointerDown(screen.getByRole("button", { name: "Actions for old.pdf" }), { button: 0, pointerType: "mouse" });
    fireEvent.click(await screen.findByRole("menuitem", { name: "Restore" }));
    await waitFor(() => expect(requests(fetchMock, "POST", "/files/9/restore")).toHaveLength(1));
  });

  it("tags the selection with the mail tags", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS });
    renderPanel();
    await waitFor(() => expect(names()).toHaveLength(3));
    fireEvent.click(screen.getByRole("checkbox", { name: "Select budget.xlsx" }));
    fireEvent.pointerDown(within(screen.getByTestId("files-selection-bar")).getByRole("button", { name: "Tag the selected items" }), { button: 0, pointerType: "mouse" });
    fireEvent.click(await screen.findByRole("menuitemcheckbox", { name: "Receipts" }));
    await waitFor(() => expect(requests(fetchMock, "PUT", "/files/3/tags/t1")).toHaveLength(1));
  });

  it("shows a file's details with its versions, the conflict one marked", async () => {
    stubFilesServer({ items: ITEMS });
    renderPanel();
    await waitFor(() => expect(names()).toHaveLength(3));
    fireEvent.click(screen.getByRole("checkbox", { name: "Select budget.xlsx" }));
    fireEvent.click(screen.getByRole("button", { name: "Details", pressed: false }));
    const details = await screen.findByTestId("file-details");
    expect(within(details).getByRole("heading", { name: "budget.xlsx" })).toBeTruthy();
    await waitFor(() => expect(within(details).getAllByTestId("file-version")).toHaveLength(2));
    const [current, conflict] = within(details).getAllByTestId("file-version");
    expect(within(current).getByText("Current")).toBeTruthy();
    expect(within(conflict).getByText("Conflict")).toBeTruthy();
    expect(within(conflict).getByRole("button", { name: /^Make the version of .* current$/ })).toBeTruthy();
    expect(within(current).queryByRole("button", { name: /^Make the version/ })).toBeNull();
  });

  it("searches with the Files syntax, shown as chips", async () => {
    stubFilesServer({ items: ITEMS });
    renderPanel();
    await waitFor(() => expect(names()).toHaveLength(3));
    const input = screen.getByRole("searchbox", { name: "Search files" });
    fireEvent.change(input, { target: { value: "type:sheets -tag:work budget" } });
    const chips = screen.getByTestId("files-search-chips");
    expect(within(chips).getByText("type: sheets")).toBeTruthy();
    expect(within(chips).getByText("not tag: work")).toBeTruthy();
    fireEvent.keyDown(input, { key: "Enter" });
    expect(useUiStore.getState().filesPlace).toBe("search:type:sheets -tag:work budget");
    await waitFor(() => expect(names()).toEqual(["budget.xlsx"]));
    // Taking a chip away searches again without it.
    fireEvent.click(within(chips).getByRole("button", { name: /type/ }));
    expect(useUiStore.getState().filesPlace).toBe("search:-tag:work budget");
  });

  it("goes from a search hit to its folder, the tree open down to it and the file selected, and back up a folder", async () => {
    stubFilesServer({ items: ITEMS });
    renderPanel();
    await waitFor(() => expect(names()).toHaveLength(3));
    const sidebar = screen.getByTestId("files-sidebar");
    expect(within(sidebar).getByRole("button", { name: "Expand Projects" })).toBeTruthy();
    const input = screen.getByRole("searchbox", { name: "Search files" });
    fireEvent.change(input, { target: { value: "notes" } });
    fireEvent.keyDown(input, { key: "Enter" });
    await waitFor(() => expect(names()).toEqual(["notes.txt"]));
    // The hit's folder is a link to it.
    fireEvent.click(within(screen.getByTestId("files-list")).getByRole("button", { name: "Projects" }));
    expect(useUiStore.getState().filesPlace).toBe("1");
    await waitFor(() => expect(names()).toEqual(["Specs", "notes.txt"]));
    expect(screen.getAllByTestId("file-name")[1].closest("tr")!.getAttribute("aria-selected")).toBe("true");
    expect(await within(sidebar).findByRole("button", { name: "Collapse Projects" })).toBeTruthy();

    // Up a folder: the button and Backspace, the folder one came from selected.
    fireEvent.click(screen.getByTestId("files-up"));
    expect(useUiStore.getState().filesPlace).toBeNull();
    await waitFor(() => expect(names()).toEqual(["Archive", "Projects", "budget.xlsx"]));
    expect(screen.getAllByTestId("file-name")[1].closest("tr")!.getAttribute("aria-selected")).toBe("true");
    expect(screen.queryByTestId("files-up")).toBeNull();
    fireEvent.click(screen.getAllByTestId("file-name")[1]);
    await waitFor(() => expect(names()).toEqual(["Specs", "notes.txt"]));
    fireEvent.keyDown(screen.getByTestId("files-list"), { key: "Backspace" });
    await waitFor(() => expect(names()).toEqual(["Archive", "Projects", "budget.xlsx"]));
  });

  it("a double click on a folder opens it without previewing what lands under the pointer", async () => {
    stubFilesServer({ items: ITEMS });
    renderPanel();
    await waitFor(() => expect(names()).toHaveLength(3));
    fireEvent.click(screen.getAllByTestId("file-name")[1]);
    await waitFor(() => expect(names()).toEqual(["Specs", "notes.txt"]));
    // The second click of the double click, now on notes.txt.
    fireEvent.click(screen.getAllByTestId("file-name")[1]);
    fireEvent.doubleClick(screen.getAllByTestId("file-name")[1].closest("tr")!);
    expect(screen.queryByRole("dialog")).toBeNull();
    // A moment later a click previews as usual.
    const now = Date.now();
    vi.spyOn(Date, "now").mockReturnValue(now + 1000);
    fireEvent.click(screen.getAllByTestId("file-name")[1]);
    expect(await screen.findByRole("dialog")).toBeTruthy();
    vi.restoreAllMocks();
  });

  it("Details with nothing selected at the top says what it is for", async () => {
    stubFilesServer({ items: ITEMS });
    renderPanel();
    await waitFor(() => expect(names()).toHaveLength(3));
    fireEvent.click(screen.getByRole("button", { name: "Details" }));
    expect(within(screen.getByTestId("file-details-empty")).getByText("Select a file or folder to see its details.")).toBeTruthy();
  });

  it("pages through a large folder and a long search, with a count", async () => {
    const many = Array.from({ length: 520 }, (_, i) => entry({ id: 1000 + i, name: `photo ${String(i).padStart(4, "0")}.jpg` }));
    const { fetchMock } = stubFilesServer({ items: many });
    renderPanel();
    await waitFor(() => expect(names()).toHaveLength(500));
    const more = screen.getByTestId("files-load-more");
    expect(within(more).getByText("500 of 520")).toBeTruthy();
    fireEvent.click(within(more).getByRole("button", { name: "Load more" }));
    await waitFor(() => expect(names()).toHaveLength(520));
    expect(names()[519]).toBe("photo 0519.jpg");
    expect(requests(fetchMock, "GET", /^\/files\?.*offset=500/)).toHaveLength(1);
    // All there: no count, no button.
    await waitFor(() => expect(screen.queryByTestId("files-load-more")).toBeNull());

    act(() => useUiStore.setState({ filesPlace: "search:photo" }));
    await waitFor(() => expect(names()).toHaveLength(200));
    expect(within(screen.getByTestId("files-load-more")).getByText("200 of 520")).toBeTruthy();
    fireEvent.click(within(screen.getByTestId("files-load-more")).getByRole("button", { name: "Load more" }));
    await waitFor(() => expect(names()).toHaveLength(400));
  }, 30000);

  it("uploads a dropped folder into the folder row it is dropped on", async () => {
    stubFilesServer({ items: ITEMS });
    renderPanel();
    await waitFor(() => expect(names()).toHaveLength(3));
    const enqueue = vi.spyOn(useUploadStore.getState(), "enqueue").mockImplementation(() => {});
    const file = { isFile: true, isDirectory: false, name: "a.pdf", file: (ok: (f: File) => void) => ok(new File(["x"], "a.pdf")) };
    let read = false;
    const dir = { isFile: false, isDirectory: true, name: "Scans", createReader: () => ({ readEntries: (ok: (e: unknown[]) => void) => ok(read ? [] : ((read = true), [file])) }) };
    const dataTransfer = { types: ["Files"], items: [{ kind: "file", webkitGetAsEntry: () => dir, getAsFile: () => null }], files: [], dropEffect: "" };
    const row = screen.getAllByTestId("file-row").find((r) => r.textContent?.includes("Projects"))!;
    fireEvent.dragOver(row, { dataTransfer });
    fireEvent.drop(row, { dataTransfer });
    await waitFor(() => expect(enqueue).toHaveBeenCalled());
    const [upload, parent] = enqueue.mock.calls[0];
    expect(parent).toBe(1);
    expect(upload.items.map((i) => i.path)).toEqual(["Scans/a.pdf"]);
    enqueue.mockRestore();
  });

  it("in the public demo shows Upload locked, and a drop only says why", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS, capabilities: ["files", "demo"] });
    renderPanel();
    await waitFor(() => expect(names()).toHaveLength(3));
    await waitFor(() => expect(screen.getByRole("button", { name: "Upload" }).getAttribute("aria-disabled")).toBe("true"));
    const file = { isFile: true, isDirectory: false, name: "a.pdf", file: (ok: (f: File) => void) => ok(new File(["x"], "a.pdf")) };
    const dataTransfer = { types: ["Files"], items: [{ kind: "file", webkitGetAsEntry: () => file, getAsFile: () => null }], files: [], dropEffect: "" };
    const list = screen.getByTestId("files-list");
    fireEvent.dragOver(list, { dataTransfer });
    fireEvent.drop(list, { dataTransfer });
    await waitFor(() => expect(toasts.info).toHaveBeenCalledWith("Not available in the demo: uploads are turned off"));
    expect(useUploadStore.getState().entries).toEqual([]);
    expect(requests(fetchMock, "POST", "/files")).toEqual([]);
  });

  it("fits a phone: the places in the drawer and the actions in a sheet", async () => {
    fakeViewport(390, 844);
    stubFilesServer({ items: ITEMS });
    renderPanel();
    await waitFor(() => expect(names()).toHaveLength(3));
    expect(screen.queryByTestId("files-sidebar")).toBeNull();
    expect(screen.queryByRole("checkbox", { name: "Select budget.xlsx" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Actions for budget.xlsx" }));
    const sheet = await screen.findByRole("dialog", { name: "Actions for budget.xlsx" });
    await expectNoAxeViolations(sheet);
    expect(within(sheet).getAllByRole("button").map((b) => b.textContent)).toEqual(["Preview", "Download", "Rename", "Move to…", "Details and tags", "Select", "Move to trash"]);
    expect(screen.getByTestId("files-fab")).toBeTruthy();
  });
});

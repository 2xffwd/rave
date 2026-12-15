import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAuthStore } from "@/stores/useAuthStore";
import { useEditorStore } from "@/stores/useEditorStore";
import { useUiStore } from "@/stores/useUiStore";
import { resetUploads } from "@/stores/useUploadStore";
import { expectNoAxeViolations } from "@/test/dialog";
import { entry, requests, stubFilesServer } from "@/test/filesServer";
import { fakeViewport, resetViewport } from "@/test/viewport";
import { FilesPanel } from "../FilesPanel";

const toasts = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn(), info: vi.fn() }));
vi.mock("sonner", () => ({ toast: toasts }));

const EDITOR = "https://office.example.com";
const ITEMS = [
  entry({ id: 1, name: "Projects", kind: "folder" }),
  entry({ id: 3, name: "Untitled document.docx", file_type: "docs" }),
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

/** Opens the New menu (Radix opens on pointer down, or Enter from the keyboard). */
async function openNewMenu() {
  const button = await screen.findByTestId("files-new-button");
  fireEvent.pointerDown(button, { button: 0, pointerType: "mouse" });
  return screen.findByTestId("files-new-menu");
}

describe("New in Files", () => {
  beforeEach(() => {
    fakeViewport(1280, 800);
    useAuthStore.setState({ accounts: [{ id: "a1", email: "alice@example.com", imapHost: "imap", smtpHost: "smtp" }], activeAccountId: "a1" });
    act(() => useUiStore.setState({ viewMode: "files", filesPlace: null }));
    act(() => useEditorStore.setState({ session: null }));
    resetUploads();
    localStorage.clear();
    Object.values(toasts).forEach((f) => f.mockClear());
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    resetViewport();
  });

  it("offers a document, a spreadsheet and a presentation with their editor", async () => {
    stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    renderPanel();
    const menu = await openNewMenu();
    const items = within(menu).getAllByRole("menuitem");
    expect(items.map((i) => i.textContent)).toEqual(["DocumentWordCraft", "SpreadsheetGridCraft", "PresentationDeckCraft"]);
    expect(items.map((i) => i.querySelector("img")?.getAttribute("src"))).toEqual(["/editors/wordcraft.png", "/editors/gridcraft.png", "/editors/deckcraft.png"]);
    await expectNoAxeViolations(menu);
  });

  it("asks for a name, creates the file in the folder open and opens it in its editor", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    renderPanel();
    await waitFor(() => expect(names()).toEqual(["Projects", "Untitled document.docx"]));
    // A taken name: the server numbers it.
    fireEvent.click(within(await openNewMenu()).getByRole("menuitem", { name: /Document/ }));
    const dialog = await screen.findByRole("dialog", { name: "New document" });
    await expectNoAxeViolations(dialog);
    const input = within(dialog).getByLabelText("Name") as HTMLInputElement;
    expect(input.value).toBe("Untitled document.docx");
    fireEvent.click(within(dialog).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(requests(fetchMock, "POST", "/files/new")).toEqual([{ url: "/files/new", body: { type: "document", name: "Untitled document.docx" } }]));
    await waitFor(() => expect(useEditorStore.getState().session?.editor.app).toBe("wordcraft"));
    const session = useEditorStore.getState().session!;
    expect(session.source).toMatchObject({ kind: "file", file: { name: "Untitled document (2).docx", parent_id: null } });
    expect(screen.queryByRole("dialog", { name: "New document" })).toBeNull();

    // In a folder, with a name of one's own.
    act(() => useEditorStore.setState({ session: null }));
    act(() => useUiStore.setState({ filesPlace: "1" }));
    await waitFor(() => expect(screen.getByRole("navigation", { name: "Path" }).textContent).toContain("Projects"));
    fireEvent.click(within(await openNewMenu()).getByRole("menuitem", { name: /Spreadsheet/ }));
    const sheetDialog = await screen.findByRole("dialog", { name: "New spreadsheet" });
    const name = within(sheetDialog).getByLabelText("Name") as HTMLInputElement;
    expect(name.value).toBe("Untitled spreadsheet.xlsx");
    fireEvent.change(name, { target: { value: "Budget" } });
    fireEvent.submit(name.closest("form")!);
    await waitFor(() => expect(requests(fetchMock, "POST", "/files/new")[1]?.body).toEqual({ type: "spreadsheet", parent_id: 1, name: "Budget" }));
    await waitFor(() => expect(useEditorStore.getState().session?.source).toMatchObject({ kind: "file", file: { name: "Budget.xlsx", parent_id: 1 } }));
    expect(useEditorStore.getState().session?.editor.app).toBe("gridcraft");
  });

  it("is keyboard accessible: Enter opens the menu, arrows move, Escape cancels the name", async () => {
    stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    renderPanel();
    const button = await screen.findByTestId("files-new-button");
    act(() => button.focus());
    fireEvent.keyDown(button, { key: "Enter" });
    const menu = await screen.findByTestId("files-new-menu");
    await waitFor(() => expect(document.activeElement).toBe(within(menu).getAllByRole("menuitem")[0]));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    await waitFor(() => expect(document.activeElement?.textContent).toBe("SpreadsheetGridCraft"));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    await waitFor(() => expect(document.activeElement?.textContent).toBe("PresentationDeckCraft"));
    fireEvent.keyDown(document.activeElement!, { key: "Enter" });
    const dialog = await screen.findByRole("dialog", { name: "New presentation" });
    fireEvent.keyDown(dialog, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "New presentation" })).toBeNull());
    expect(useEditorStore.getState().session).toBeNull();
  });

  it("is not there without the editors, in the trash, in a search or in mail attachments", async () => {
    stubFilesServer({ items: ITEMS });
    const { unmount } = renderPanel();
    await waitFor(() => expect(names()).toHaveLength(2));
    expect(screen.getByRole("button", { name: /Upload/ })).toBeTruthy();
    expect(screen.queryByTestId("files-new-button")).toBeNull();
    unmount();

    stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    renderPanel();
    expect(await screen.findByTestId("files-new-button")).toBeTruthy();
    for (const place of ["trash", "search:report", "recent", "mail"]) {
      act(() => useUiStore.setState({ filesPlace: place }));
      await waitFor(() => expect(screen.queryByTestId("files-new-button")).toBeNull());
    }
  });

  it("is locked in the public demo, as Upload", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS, editorUrl: EDITOR, capabilities: ["files", "demo"] });
    renderPanel();
    await waitFor(() => expect(screen.getByRole("button", { name: "New" }).getAttribute("aria-disabled")).toBe("true"));
    fireEvent.click(screen.getByRole("button", { name: "New" }));
    expect(screen.queryByTestId("files-new-menu")).toBeNull();
    expect(requests(fetchMock, "POST", "/files/new")).toEqual([]);
  });

  it("puts Upload and the new documents behind the ＋ on a phone", async () => {
    fakeViewport(390, 844);
    localStorage.setItem("rave.editorSizeOk.deckcraft", "1");
    const { fetchMock } = stubFilesServer({ items: ITEMS, editorUrl: EDITOR });
    renderPanel();
    await waitFor(() => expect(names()).toHaveLength(2));
    await waitFor(() => expect(screen.getByTestId("files-fab").getAttribute("aria-label")).toBe("Upload or create"));
    fireEvent.click(screen.getByTestId("files-fab"));
    const sheet = await screen.findByRole("dialog", { name: "Upload or create" });
    await expectNoAxeViolations(sheet);
    expect(within(sheet).getAllByRole("button").map((b) => b.textContent)).toEqual(["Upload files", "DocumentWordCraft", "SpreadsheetGridCraft", "PresentationDeckCraft"]);
    expect(screen.queryByTestId("files-fab")).toBeNull();
    fireEvent.click(within(sheet).getByRole("button", { name: /Presentation/ }));
    const dialog = await screen.findByRole("dialog", { name: "New presentation" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Create" }));
    await waitFor(() => expect(requests(fetchMock, "POST", "/files/new")[0]?.body).toEqual({ type: "presentation", name: "Untitled presentation.pptx" }));
    await waitFor(() => expect(useEditorStore.getState().session?.editor.app).toBe("deckcraft"));
  });

  it("keeps the ＋ an upload on a phone without the editors, and says why in the demo", async () => {
    fakeViewport(390, 844);
    stubFilesServer({ items: ITEMS, capabilities: ["files", "demo"] });
    renderPanel();
    await waitFor(() => expect(names()).toHaveLength(2));
    expect(screen.getByTestId("files-fab").getAttribute("aria-label")).toBe("Upload files");
    fireEvent.click(screen.getByTestId("files-fab"));
    await waitFor(() => expect(toasts.info).toHaveBeenCalledWith("Not available in the demo: uploads are turned off"));
    expect(screen.queryByRole("dialog")).toBeNull();
  });
});

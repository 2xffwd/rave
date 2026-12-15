import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { useState } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAuthStore } from "@/stores/useAuthStore";
import { useUiStore } from "@/stores/useUiStore";
import { resetUploads } from "@/stores/useUploadStore";
import { expectNoAxeViolations } from "@/test/dialog";
import { entry, requests, stubFilesServer } from "@/test/filesServer";
import { fakeViewport, resetViewport } from "@/test/viewport";
import type { FileEntry } from "@/types/files";
import { FileGrid, gridMove } from "../FileGrid";
import { FilesPanel } from "../FilesPanel";

const toasts = vi.hoisted(() => ({ success: vi.fn(), error: vi.fn(), info: vi.fn() }));
vi.mock("sonner", () => ({ toast: toasts }));

const ITEMS = [
  entry({ id: 4, name: "Archive", kind: "folder" }),
  entry({ id: 1, name: "Projects", kind: "folder" }),
  entry({ id: 6, name: "beach.jpg", file_type: "images", mime: "image/jpeg" }),
  entry({ id: 3, name: "budget.xlsx", file_type: "sheets", size: 4096 }),
  entry({ id: 7, name: "notes.txt", file_type: "other", mime: "text/plain" }),
];

const tile = (name: string) => screen.getAllByTestId("file-tile").find((t) => within(t).getByTestId("file-tile-name").textContent === name)!;
const tileNames = () => screen.getAllByTestId("file-tile-name").map((n) => n.textContent);
const selectedNames = () => screen.getAllByTestId("file-tile").filter((t) => t.getAttribute("aria-selected") === "true").map((t) => t.getAttribute("aria-label"));

/** The grid alone, its selection kept as the panel keeps it. */
function renderGrid(items: FileEntry[] = ITEMS, props: Partial<Parameters<typeof FileGrid>[0]> = {}) {
  const onOpen = vi.fn();
  const onMoveInto = vi.fn();
  function Harness() {
    const [selected, setSelected] = useStateSet();
    return (
      <FileGrid
        items={items}
        isMobile={false}
        selected={selected}
        onSelect={setSelected}
        onOpen={onOpen}
        actionsFor={(i) => [{ key: "preview", label: `Open ${i.name}`, icon: null, onSelect: () => onOpen(i) }]}
        label="My files"
        onMoveInto={onMoveInto}
        {...props}
      />
    );
  }
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <Harness />
    </QueryClientProvider>,
  );
  return { onOpen, onMoveInto };
}

function useStateSet() {
  return useState<Set<number>>(new Set());
}

describe("gridMove", () => {
  it("moves through the order and a row up or down", () => {
    // 7 tiles in rows of 3: 0 1 2 / 3 4 5 / 6
    expect(gridMove("ArrowRight", 2, 7, 3)).toBe(3);
    expect(gridMove("ArrowLeft", 0, 7, 3)).toBeNull();
    expect(gridMove("ArrowDown", 1, 7, 3)).toBe(4);
    // From the row above a short last row: its last tile.
    expect(gridMove("ArrowDown", 5, 7, 3)).toBe(6);
    expect(gridMove("ArrowDown", 6, 7, 3)).toBeNull();
    expect(gridMove("ArrowUp", 4, 7, 3)).toBe(1);
    expect(gridMove("ArrowUp", 2, 7, 3)).toBeNull();
    expect(gridMove("Home", 5, 7, 3)).toBe(0);
    expect(gridMove("End", 0, 7, 3)).toBe(6);
  });
});

describe("FileGrid", () => {
  beforeEach(() => {
    useAuthStore.setState({ accounts: [{ id: "a1", email: "alice@example.com", imapHost: "imap", smtpHost: "smtp" }], activeAccountId: "a1" });
  });
  afterEach(() => vi.restoreAllMocks());

  it("shows tiles in order with a thumbnail for pictures and the type's icon otherwise", async () => {
    stubFilesServer();
    renderGrid();
    expect(tileNames()).toEqual(["Archive", "Projects", "beach.jpg", "budget.xlsx", "notes.txt"]);
    const thumbs = (await screen.findAllByTestId("file-thumb")) as HTMLImageElement[];
    expect(thumbs).toHaveLength(1);
    expect(thumbs[0].getAttribute("data-src")).toBe("/api/files/6/thumb?v=e6&account_id=a1");
    expect(thumbs[0].getAttribute("src")).toMatch(/^blob:/);
    // Not a picture after all: the icon instead.
    fireEvent.error(thumbs[0]);
    expect(screen.queryByTestId("file-thumb")).toBeNull();
    expect(within(tile("budget.xlsx")).getByText(/4 kB/)).toBeTruthy();
    await expectNoAxeViolations(screen.getByTestId("file-grid"));
  });

  it("asks the server for a PDF's first page as its thumbnail, the icon when there is none", async () => {
    stubFilesServer();
    renderGrid([entry({ id: 8, name: "report.pdf", file_type: "pdf", mime: "application/pdf" }), ...ITEMS.slice(3)]);
    const thumbs = (await screen.findAllByTestId("file-thumb")) as HTMLImageElement[];
    expect(thumbs).toHaveLength(1);
    expect(thumbs[0].getAttribute("data-src")).toBe("/api/files/8/thumb?v=e8&account_id=a1");
    expect(thumbs[0].className).toContain("object-contain");
  });

  it("keeps the icon when the server has no thumbnail (415)", async () => {
    const { fetchMock } = stubFilesServer({ noThumbs: ["/files/8/thumb"] });
    renderGrid([entry({ id: 8, name: "report.pdf", file_type: "pdf", mime: "application/pdf" })]);
    await waitFor(() => expect(requests(fetchMock, "GET", "/files/8/thumb")).toHaveLength(1));
    await act(async () => {});
    expect(screen.queryByTestId("file-thumb")).toBeNull();
    expect(tile("report.pdf").querySelector("svg")).not.toBeNull();
  });

  const OFFICE_AND_VIDEO = [
    entry({ id: 11, name: "letter.docx", file_type: "docs", mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document" }),
    entry({ id: 12, name: "budget.xlsx", file_type: "sheets" }),
    entry({ id: 13, name: "deck.pptx", file_type: "slides", mime: "application/vnd.openxmlformats-officedocument.presentationml.presentation" }),
    entry({ id: 14, name: "holiday.mp4", mime: "video/mp4" }),
    entry({ id: 15, name: "IMG_0042.MOV" }),
    entry({ id: 16, name: "notes.txt", file_type: "docs", mime: "text/plain" }),
    entry({ id: 17, name: "data.csv", file_type: "sheets", mime: "text/csv" }),
  ];
  const thumbSrcs = () => (screen.queryAllByTestId("file-thumb") as HTMLImageElement[]).map((i) => i.getAttribute("data-src"));

  it("asks for thumbnails of Office documents and videos when the server makes them, the icon until they load", async () => {
    stubFilesServer({ capabilities: ["files", "office_preview", "video_thumbs"], noThumbs: ["/files/14/thumb"] });
    renderGrid(OFFICE_AND_VIDEO);
    await waitFor(() => expect(screen.getAllByTestId("file-thumb")).toHaveLength(4));
    // holiday.mp4 (14): none from the server, so no picture at all.
    expect(thumbSrcs()).toEqual([11, 12, 13, 15].map((id) => `/api/files/${id}/thumb?v=e${id}&account_id=a1`));
    // Office pages whole, video frames fill the tile.
    const img = (name: string) => within(tile(name)).getByTestId("file-thumb");
    expect(img("letter.docx").className).toContain("object-contain");
    expect(img("deck.pptx").className).toContain("object-contain");
    expect(img("IMG_0042.MOV").className).toContain("object-cover");
    // Still being made: the icon shows, the picture waits unseen; then it swaps in.
    const sheet = () => img("letter.docx").parentElement!;
    const box = sheet().parentElement!;
    expect(sheet().className).toContain("opacity-0");
    expect(box.querySelector("svg")).not.toBeNull();
    fireEvent.load(img("letter.docx"));
    expect(sheet().className).not.toContain("opacity-0");
    expect(box.querySelector("svg")).toBeNull();
    const clip = img("IMG_0042.MOV");
    expect(clip.className).toContain("opacity-0");
    fireEvent.load(clip);
    expect(img("IMG_0042.MOV").className).not.toContain("opacity-0");
    // A page is a framed sheet on a darker backdrop; a video frame or picture is not.
    expect(img("letter.docx").className).toContain("ring-1");
    expect(sheet().className).toContain("bg-foreground/[0.07]");
    expect(img("IMG_0042.MOV").className).not.toContain("ring-1");
    expect(img("IMG_0042.MOV").parentElement!.className).not.toContain("bg-foreground/[0.07]");
    // None from the server: the icon stays.
    expect(within(tile("holiday.mp4")).queryByTestId("file-thumb")).toBeNull();
    expect(tile("holiday.mp4").querySelector("svg")).not.toBeNull();
  });

  it("asks for the thumbnail of a Photoshop file, a picture to the server", async () => {
    stubFilesServer();
    renderGrid([entry({ id: 21, name: "poster.psd", file_type: "images", mime: "image/vnd.adobe.photoshop" })]);
    await waitFor(() => expect(thumbSrcs()).toEqual(["/api/files/21/thumb?v=e21&account_id=a1"]));
  });

  it("keeps the icon of Office documents and videos when the server has no converter or ffmpeg", async () => {
    const { fetchMock } = stubFilesServer({ capabilities: ["files"] });
    renderGrid(OFFICE_AND_VIDEO);
    await waitFor(() => expect(fetchMock.mock.calls.some(([u]) => String(u).includes("/health"))).toBe(true));
    await act(async () => {});
    expect(thumbSrcs()).toEqual([]);
  });

  it("selects with clicks: alone, Ctrl adds, Shift a range", () => {
    const { onOpen } = renderGrid();
    fireEvent.click(tile("Projects"));
    expect(selectedNames()).toEqual(["Projects"]);
    fireEvent.click(tile("notes.txt"), { ctrlKey: true });
    expect(selectedNames()).toEqual(["Projects", "notes.txt"]);
    fireEvent.click(tile("notes.txt"), { ctrlKey: true });
    expect(selectedNames()).toEqual(["Projects"]);
    // The range from the last one clicked (notes.txt, Ctrl).
    fireEvent.click(tile("budget.xlsx"), { shiftKey: true });
    expect(selectedNames()).toEqual(["budget.xlsx", "notes.txt"]);
    fireEvent.click(tile("Projects"));
    fireEvent.click(tile("budget.xlsx"), { shiftKey: true });
    expect(selectedNames()).toEqual(["Projects", "beach.jpg", "budget.xlsx"]);
    // A click selects, it does not open.
    expect(onOpen).not.toHaveBeenCalled();
    // The checkbox toggles too.
    fireEvent.click(within(tile("Archive")).getByRole("checkbox", { name: "Select Archive" }));
    expect(selectedNames()).toEqual(["Archive", "Projects", "beach.jpg", "budget.xlsx"]);
  });

  it("opens with a double click and with Enter", () => {
    const { onOpen } = renderGrid();
    fireEvent.doubleClick(tile("Projects"));
    expect(onOpen).toHaveBeenLastCalledWith(expect.objectContaining({ id: 1 }));
    fireEvent.keyDown(tile("beach.jpg"), { key: "Enter" });
    expect(onOpen).toHaveBeenLastCalledWith(expect.objectContaining({ id: 6 }));
  });

  it("moves across the grid with the arrow keys, selecting; Shift extends, Ctrl only moves, Space toggles", () => {
    // Laid out in rows of 3.
    vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockImplementation(function (this: HTMLElement) {
      const tiles = Array.from(document.querySelectorAll("[data-testid=file-tile]"));
      const i = tiles.indexOf(this);
      const top = i < 0 ? 0 : Math.floor(i / 3) * 100;
      return { top, left: (i % 3) * 100, bottom: top + 100, right: 0, width: 100, height: 100, x: 0, y: top, toJSON: () => ({}) } as DOMRect;
    });
    renderGrid();
    tile("Archive").focus();
    fireEvent.keyDown(tile("Archive"), { key: "ArrowRight" });
    expect(document.activeElement).toBe(tile("Projects"));
    expect(selectedNames()).toEqual(["Projects"]);
    fireEvent.keyDown(tile("Projects"), { key: "ArrowDown" });
    expect(document.activeElement).toBe(tile("notes.txt"));
    expect(selectedNames()).toEqual(["notes.txt"]);
    fireEvent.keyDown(tile("notes.txt"), { key: "ArrowLeft", shiftKey: true });
    expect(selectedNames()).toEqual(["budget.xlsx", "notes.txt"]);
    fireEvent.keyDown(tile("budget.xlsx"), { key: "ArrowUp", ctrlKey: true });
    expect(document.activeElement).toBe(tile("Archive"));
    expect(selectedNames()).toEqual(["budget.xlsx", "notes.txt"]);
    fireEvent.keyDown(tile("Archive"), { key: " " });
    expect(selectedNames()).toEqual(["Archive", "budget.xlsx", "notes.txt"]);
  });

  it("drags tiles onto a folder tile to move them", () => {
    const { onMoveInto } = renderGrid();
    const data = new Map<string, string>();
    const dt = { types: [] as string[], dropEffect: "none", effectAllowed: "all", setData: (k: string, v: string) => (data.set(k, v), dt.types.push(k)), getData: (k: string) => data.get(k) ?? "", setDragImage: vi.fn() };
    expect(tile("beach.jpg").getAttribute("draggable")).toBe("true");
    fireEvent.dragStart(tile("beach.jpg"), { dataTransfer: dt });
    expect(fireEvent.dragOver(tile("Archive"), { dataTransfer: dt })).toBe(false);
    fireEvent.drop(tile("Archive"), { dataTransfer: dt });
    expect(onMoveInto).toHaveBeenCalledWith([6], 4);
  });

  it("gives an outside drop only the file dragged, never a folder (#123)", () => {
    const { onMoveInto } = renderGrid();
    const dragOf = (name: string) => {
      const data = new Map<string, string>();
      const dt = { types: [] as string[], dropEffect: "none", effectAllowed: "all", setData: (k: string, v: string) => (data.set(k, v), dt.types.push(k)), getData: (k: string) => data.get(k) ?? "", setDragImage: vi.fn() };
      fireEvent.dragStart(tile(name), { dataTransfer: dt });
      return dt;
    };
    fireEvent.click(tile("beach.jpg"));
    fireEvent.click(tile("notes.txt"), { ctrlKey: true });
    const dt = dragOf("notes.txt");
    expect(JSON.parse(dt.getData("application/x-rave-files"))).toEqual([6, 7]);
    expect(dt.getData("DownloadURL")).toBe(`text/plain:notes.txt:${window.location.origin}/api/files/7/content?account_id=a1`);
    expect(dt.effectAllowed).toBe("copyMove");
    // Both still move onto a folder.
    expect(fireEvent.dragOver(tile("Archive"), { dataTransfer: dt })).toBe(false);
    expect(dt.dropEffect).toBe("move");
    fireEvent.drop(tile("Archive"), { dataTransfer: dt });
    expect(onMoveInto).toHaveBeenCalledWith([6, 7], 4);
    fireEvent.dragEnd(tile("notes.txt"), { dataTransfer: dt });
    const folder = dragOf("Projects");
    expect(folder.types).toEqual(["application/x-rave-files"]);
    expect(folder.effectAllowed).toBe("move");
  });

  it("opens a tile's actions sheet with a long press on a phone, and a tap opens", async () => {
    vi.useFakeTimers();
    const { onOpen } = renderGrid(ITEMS, { isMobile: true });
    fireEvent.pointerDown(tile("beach.jpg"), { pointerType: "touch" });
    act(() => void vi.advanceTimersByTime(600));
    fireEvent.pointerUp(tile("beach.jpg"), { pointerType: "touch" });
    // The click that ends the long press opens nothing.
    fireEvent.click(tile("beach.jpg"));
    expect(onOpen).not.toHaveBeenCalled();
    vi.useRealTimers();
    const sheet = await screen.findByTestId("file-actions-sheet");
    expect(within(sheet).getByRole("button", { name: "Open beach.jpg" })).toBeTruthy();
    fireEvent.click(tile("notes.txt"));
    expect(onOpen).toHaveBeenCalledWith(expect.objectContaining({ id: 7 }));
  });
});

describe("the Files view as a grid", () => {
  function renderPanel() {
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    return render(
      <QueryClientProvider client={client}>
        <FilesPanel />
      </QueryClientProvider>,
    );
  }

  beforeEach(() => {
    fakeViewport(1280, 800);
    localStorage.clear();
    useAuthStore.setState({ accounts: [{ id: "a1", email: "alice@example.com", imapHost: "imap", smtpHost: "smtp" }], activeAccountId: "a1" });
    act(() => useUiStore.setState({ viewMode: "files", filesPlace: null, filesView: "list" }));
    resetUploads();
    Object.values(toasts).forEach((f) => f.mockClear());
  });
  afterEach(() => {
    act(() => useUiStore.setState({ filesView: "list" }));
    vi.unstubAllGlobals();
    resetViewport();
  });

  it("switches between the list and the grid, remembered", async () => {
    stubFilesServer({ items: ITEMS });
    renderPanel();
    await waitFor(() => expect(screen.getByTestId("file-table")).toBeTruthy());
    const toggle = screen.getByRole("group", { name: "View" });
    expect(within(toggle).getByRole("button", { name: "List view" }).getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(within(toggle).getByRole("button", { name: "Grid view" }));
    expect(screen.getByTestId("file-grid")).toBeTruthy();
    expect(screen.queryByTestId("file-table")).toBeNull();
    expect(useUiStore.getState().filesView).toBe("grid");
    expect(JSON.parse(localStorage.getItem("rav-ui-settings")!).filesView).toBe("grid");
    expect(tileNames()).toEqual(["Archive", "Projects", "beach.jpg", "budget.xlsx", "notes.txt"]);
  });

  it("has the toggle in Mail attachments and Chat files too, each remembered on its own", async () => {
    stubFilesServer({ items: ITEMS, chatGroups: [] });
    act(() => useUiStore.setState({ filesPlace: "mail", filesPlaceViews: { mail: "list", chat: "list" } }));
    renderPanel();
    await screen.findByTestId("mail-attachments-view");
    fireEvent.click(within(screen.getByRole("group", { name: "View" })).getByRole("button", { name: "Grid view" }));
    expect(useUiStore.getState().filesPlaceViews).toEqual({ mail: "grid", chat: "list" });
    expect(useUiStore.getState().filesView).toBe("list");
    expect(JSON.parse(localStorage.getItem("rav-ui-settings")!).filesPlaceViews).toEqual({ mail: "grid", chat: "list" });

    act(() => useUiStore.setState({ filesPlace: "chat" }));
    await screen.findByTestId("chat-files-view");
    const toggle = screen.getByRole("group", { name: "View" });
    expect(within(toggle).getByRole("button", { name: "List view" }).getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(within(toggle).getByRole("button", { name: "Grid view" }));
    expect(useUiStore.getState().filesPlaceViews.chat).toBe("grid");
    act(() => useUiStore.setState({ filesPlaceViews: { mail: "list", chat: "list" } }));
  });

  it("opens a folder tile with a double click, trashes the selection with Delete, and has the list's context menu", async () => {
    act(() => useUiStore.setState({ filesView: "grid" }));
    const { fetchMock } = stubFilesServer({ items: ITEMS });
    renderPanel();
    await waitFor(() => expect(tileNames()).toHaveLength(5));
    fireEvent.contextMenu(tile("budget.xlsx"), { clientX: 200, clientY: 120 });
    const menu = await screen.findByRole("menu", { name: "Actions for budget.xlsx" });
    expect(within(menu).getAllByRole("menuitem").map((i) => i.textContent)).toEqual(["Preview", "Download", "Rename", "Move to…", "Details", "Move to trash"]);
    fireEvent.keyDown(menu, { key: "Escape" });
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());

    fireEvent.click(tile("notes.txt"));
    fireEvent.keyDown(tile("notes.txt"), { key: "Delete" });
    await waitFor(() => expect(requests(fetchMock, "DELETE", /^\/files\/\d+$/).map((r) => r.url)).toEqual(["/files/7"]));

    fireEvent.doubleClick(tile("Projects"));
    expect(useUiStore.getState().filesPlace).toBe("1");
  });

  it("moves a tile dragged onto a folder tile", async () => {
    act(() => useUiStore.setState({ filesView: "grid" }));
    const { fetchMock } = stubFilesServer({ items: ITEMS });
    renderPanel();
    await waitFor(() => expect(tileNames()).toHaveLength(5));
    const data = new Map<string, string>();
    const dt = { types: [] as string[], dropEffect: "none", effectAllowed: "all", files: [], items: [], setData: (k: string, v: string) => (data.set(k, v), dt.types.push(k)), getData: (k: string) => data.get(k) ?? "", setDragImage: vi.fn() };
    fireEvent.dragStart(tile("budget.xlsx"), { dataTransfer: dt });
    fireEvent.dragOver(tile("Projects"), { dataTransfer: dt });
    fireEvent.drop(tile("Projects"), { dataTransfer: dt });
    fireEvent.dragEnd(tile("budget.xlsx"), { dataTransfer: dt });
    await waitFor(() => expect(requests(fetchMock, "PATCH", /^\/files\/\d+$/).map((r) => [r.url, r.body.parent_id])).toEqual([["/files/3", 1]]));
  });
});

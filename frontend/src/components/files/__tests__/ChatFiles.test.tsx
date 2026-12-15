import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAuthStore } from "@/stores/useAuthStore";
import { useUiStore } from "@/stores/useUiStore";
import { chatItem, entry, requests, stubFilesServer } from "@/test/filesServer";
import type { ChatFileGroup } from "@/types/files";
import { ChatFilesView } from "../ChatFilesView";
import { FilesSidebar } from "../FilesSidebar";
import { SaveToFilesDialog } from "../SaveToFilesDialog";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

function renderQ(ui: ReactElement) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(<QueryClientProvider client={client}>{ui}</QueryClientProvider>);
}

/** A drag's data as the browser keeps it (jsdom has no DataTransfer). */
function dataTransfer() {
  const data = new Map<string, string>();
  return { effectAllowed: "uninitialized", dropEffect: "none", types: [] as string[], setData: (k: string, v: string) => void data.set(k, v), getData: (k: string) => data.get(k) ?? "" };
}

const BOOK = "!book:example.com";
const ALICE = "!alice:example.com";

const GROUPS: ChatFileGroup[] = [
  {
    account: "main",
    room_id: BOOK,
    room_name: "Book club",
    network: "signal",
    date: 1765000000,
    files: [
      chatItem({ event_id: "$1", filename: "minutes.pdf" }),
      chatItem({ event_id: "$2", filename: "agenda.docx", file_type: "docs" }),
      chatItem({ event_id: "$3", filename: "cover.jpg", file_type: "images", content_type: "image/jpeg" }),
      chatItem({ event_id: "$4", filename: "reading list.xlsx", file_type: "sheets" }),
      chatItem({ event_id: "$5", filename: "notes.txt", file_type: "docs", own: true }),
    ],
  },
  {
    account: "main",
    room_id: ALICE,
    room_name: "Alice",
    network: "whatsapp",
    date: 1764900000,
    files: [chatItem({ event_id: "$9", room_id: ALICE, room_name: "Alice", network: "whatsapp", filename: "beach.jpg", file_type: "images", sender_name: "Alice" })],
  },
];

const shownNames = (root: HTMLElement) => within(root).queryAllByTestId("chat-file").map((r) => within(r).getAllByRole("button")[0].textContent);

beforeEach(() => {
  useAuthStore.setState({ accounts: [{ id: "a1", email: "alice@example.com", imapHost: "imap", smtpHost: "smtp" }], activeAccountId: "a1" });
});
afterEach(() => vi.unstubAllGlobals());

describe("Chat files", () => {
  it("on a desktop show each chat's first three files at once, then the rest on request", async () => {
    const { fetchMock } = stubFilesServer({ chatGroups: GROUPS });
    renderQ(<ChatFilesView isMobile={false} query="" />);
    const groups = await screen.findAllByTestId("chat-file-group");
    expect(groups).toHaveLength(2);
    expect(requests(fetchMock, "GET", "/files/sources/chat-files")[0].url).toContain("group=chat");
    const book = within(groups[0]);
    expect(book.getByText("Book club")).toBeTruthy();
    expect(book.getByText("5 files")).toBeTruthy();
    expect(shownNames(groups[0])).toEqual(["minutes.pdf", "agenda.docx", "cover.jpg"]);
    fireEvent.click(book.getByRole("button", { name: "Show 2 more files" }));
    expect(shownNames(groups[0])).toEqual(["minutes.pdf", "agenda.docx", "cover.jpg", "reading list.xlsx", "notes.txt"]);
    expect(book.getByText(/You ·/)).toBeTruthy();
    fireEvent.click(book.getByRole("button", { name: "Show fewer" }));
    expect(shownNames(groups[0])).toHaveLength(3);
    expect(shownNames(groups[1])).toEqual(["beach.jpg"]);
    expect(within(groups[1]).queryByRole("button", { name: /more file/ })).toBeNull();
  });

  it("on a phone fold each chat to its newest file's name and how many more", async () => {
    stubFilesServer({ chatGroups: GROUPS });
    renderQ(<ChatFilesView isMobile query="" />);
    const groups = await screen.findAllByTestId("chat-file-group");
    expect(shownNames(groups[0])).toEqual([]);
    expect(within(groups[0]).getByText(/minutes\.pdf \+4/)).toBeTruthy();
    const toggle = within(groups[0]).getByRole("button", { expanded: false });
    fireEvent.click(toggle);
    expect(toggle.getAttribute("aria-expanded")).toBe("true");
    expect(shownNames(groups[0])).toHaveLength(5);
  });

  it("can be one flat list, and filtered by type, sender, chat, network and date", async () => {
    const { fetchMock } = stubFilesServer({ chatGroups: GROUPS });
    renderQ(<ChatFilesView isMobile={false} query="" />);
    await screen.findAllByTestId("chat-file-group");
    fireEvent.click(screen.getByRole("button", { name: "One list" }));
    await waitFor(() => expect(screen.getAllByTestId("chat-file")).toHaveLength(6));
    const last = () => requests(fetchMock, "GET", "/files/sources/chat-files").at(-1)!.url;
    expect(last()).not.toContain("group=");
    // In one list each file names its chat.
    expect(within(screen.getAllByTestId("chat-file")[5]).getByText(/Alice ·/)).toBeTruthy();
    fireEvent.change(screen.getByRole("combobox", { name: "Type" }), { target: { value: "pdf" } });
    await waitFor(() => expect(last()).toContain("type=pdf"));
    fireEvent.change(screen.getByRole("combobox", { name: "Network" }), { target: { value: "whatsapp" } });
    await waitFor(() => expect(last()).toContain("network=whatsapp"));
    fireEvent.change(screen.getByRole("textbox", { name: "Sender" }), { target: { value: "Bob" } });
    await waitFor(() => expect(last()).toContain("sender=Bob"));
    fireEvent.change(screen.getByRole("textbox", { name: "Chat" }), { target: { value: "book" } });
    await waitFor(() => expect(last()).toContain("chat=book"));
    fireEvent.change(screen.getByLabelText("After"), { target: { value: "2026-12-01" } });
    await waitFor(() => expect(last()).toContain("after=2026-12-01"));
  });

  it("show a small thumbnail of a picture or video that has one, else the icon", async () => {
    const files = [
      chatItem({ event_id: "$p", filename: "beach.jpg", file_type: "images", content_type: "image/jpeg", msgtype: "m.image", thumbnail: true }),
      chatItem({ event_id: "$v", filename: "clip.mp4", file_type: "other", content_type: "video/mp4", msgtype: "m.video", thumbnail: true }),
      chatItem({ event_id: "$h", filename: "IMG_1.HEIC", file_type: "images", content_type: "image/heic", msgtype: "m.image", thumbnail: false }),
      chatItem({ event_id: "$d", filename: "minutes.pdf" }),
    ];
    const { fetchMock } = stubFilesServer({ chatGroups: [{ ...GROUPS[0], files }] });
    renderQ(<ChatFilesView isMobile={false} query="" />);
    await screen.findAllByTestId("chat-file-group");
    fireEvent.click(screen.getByRole("button", { name: "Show 1 more file" }));
    const rows = screen.getAllByTestId("chat-file");
    const img = (i: number) => rows[i].querySelector("img");
    // The picture: its list thumbnail, cropped into the icon's slot, named by the row.
    await waitFor(() => expect(img(1)).not.toBeNull());
    const pic = img(0)!;
    expect(pic.getAttribute("data-src")).toContain(`/chat/rooms/${encodeURIComponent(BOOK)}/media/${encodeURIComponent("$p")}?thumbnail=small`);
    expect(pic.getAttribute("alt")).toBe("");
    expect(pic.className).toContain("object-cover");
    expect(within(rows[0]).getByRole("button", { name: "beach.jpg" })).toBeTruthy();
    expect(img(1)!.getAttribute("data-src")).toContain("?thumbnail=small");
    // No thumbnail asked for a HEIC without one, nor for a document.
    expect(img(2)).toBeNull();
    expect(img(3)).toBeNull();
    expect(rows[3].querySelector("svg")).toBeTruthy();
    const media = fetchMock.mock.calls.map(([u]) => String(u)).filter((u) => u.includes("/media/"));
    expect(media).toHaveLength(2);
    expect(media.every((u) => u.includes("thumbnail=small"))).toBe(true);
    // A thumbnail that cannot be shown leaves the icon.
    fireEvent.error(pic);
    expect(img(0)).toBeNull();
    expect(within(rows[0]).getByTestId("chat-file-thumb").querySelector("svg")).toBeTruthy();
  });

  it("as tiles keep the chats as headers, with the grid's thumbnails and the row's menu", async () => {
    useUiStore.setState({ filesPlaceViews: { mail: "list", chat: "grid" } });
    try {
      const files = [chatItem({ event_id: "$p", filename: "beach.jpg", file_type: "images", content_type: "image/jpeg", msgtype: "m.image", thumbnail: true }), ...GROUPS[0].files];
      stubFilesServer({ chatGroups: [{ ...GROUPS[0], files }, GROUPS[1]] });
      renderQ(<ChatFilesView isMobile={false} query="" />);
      const groups = await screen.findAllByTestId("place-grid-group");
      expect(groups).toHaveLength(2);
      expect(within(groups[0]).getByText("Book club")).toBeTruthy();
      // All of a chat's files, not the first three.
      expect(within(groups[0]).getAllByTestId("place-tile")).toHaveLength(6);
      expect(within(groups[1]).getByText("Alice")).toBeTruthy();
      const tiles = within(groups[0]).getAllByTestId("place-tile");
      expect((await within(tiles[0]).findByTestId("file-thumb")).getAttribute("data-src")).toContain(`/media/${encodeURIComponent("$p")}?thumbnail=grid`);
      expect(tiles[1].querySelector("img")).toBeNull();

      fireEvent.pointerDown(within(tiles[0]).getByRole("button", { name: "Actions for beach.jpg" }), { button: 0, ctrlKey: false });
      fireEvent.click(await screen.findByRole("menuitem", { name: "Show in chat" }));
      expect(useUiStore.getState().chatRoomId).toBe(BOOK);

      fireEvent.click(screen.getByRole("button", { name: "One list" }));
      await waitFor(() => expect(screen.getAllByTestId("place-tile")).toHaveLength(7));
      expect(screen.getAllByTestId("place-grid-group")).toHaveLength(1);
    } finally {
      useUiStore.setState({ filesPlaceViews: { mail: "list", chat: "list" } });
    }
  });

  it("drag a row or tile out of the browser as the file's download, a colon in its name kept out of the entry (#123)", async () => {
    const files = [chatItem({ event_id: "$c", filename: "call 10:30.m4a", content_type: "audio/mp4" }), ...GROUPS[0].files];
    stubFilesServer({ chatGroups: [{ ...GROUPS[0], files }, GROUPS[1]] });
    const { unmount } = renderQ(<ChatFilesView isMobile={false} query="" />);
    await waitFor(() => expect(screen.getAllByTestId("chat-file").length).toBeGreaterThan(0));
    const row = screen.getAllByTestId("chat-file")[0];
    expect(row.getAttribute("draggable")).toBe("true");
    const dt = dataTransfer();
    fireEvent.dragStart(row, { dataTransfer: dt });
    const media = `${window.location.origin}/api/chat/rooms/${encodeURIComponent(BOOK)}/media/${encodeURIComponent("$c")}`;
    expect(dt.getData("DownloadURL")).toBe(`audio/mp4:call 10_30.m4a:${media}?download=1&name=${encodeURIComponent("call 10:30.m4a")}&account_id=a1`);
    unmount();

    useUiStore.setState({ filesPlaceViews: { mail: "list", chat: "grid" } });
    try {
      renderQ(<ChatFilesView isMobile={false} query="" />);
      const groups = await screen.findAllByTestId("place-grid-group");
      const tile = within(groups[0]).getAllByTestId("place-tile")[0];
      const tileDt = dataTransfer();
      fireEvent.dragStart(tile, { dataTransfer: tileDt });
      expect(tileDt.getData("DownloadURL")).toBe(dt.getData("DownloadURL"));
    } finally {
      useUiStore.setState({ filesPlaceViews: { mail: "list", chat: "list" } });
    }
  });

  it("load more pages, joining a chat that comes again", async () => {
    const many: ChatFileGroup[] = [
      { ...GROUPS[0], files: Array.from({ length: 150 }, (_, i) => chatItem({ event_id: `$p${i}`, filename: `page${i}.pdf` })) },
    ];
    const { fetchMock } = stubFilesServer({ chatGroups: many });
    renderQ(<ChatFilesView isMobile={false} query="" />);
    const groups = await screen.findAllByTestId("chat-file-group");
    expect(within(groups[0]).getByText("100 files")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Load more" }));
    await waitFor(() => expect(within(screen.getAllByTestId("chat-file-group")[0]).getByText("150 files")).toBeTruthy());
    expect(screen.getAllByTestId("chat-file-group")).toHaveLength(1);
    expect(requests(fetchMock, "GET", "/files/sources/chat-files").at(-1)!.url).toContain("offset=100");
    expect(screen.queryByRole("button", { name: "Load more" })).toBeNull();
  });

  it("saves one to My files, and shows it in its chat", async () => {
    const { fetchMock } = stubFilesServer({ chatGroups: GROUPS });
    renderQ(<ChatFilesView isMobile={false} query="" />);
    await screen.findAllByTestId("chat-file-group");
    fireEvent.click(screen.getByRole("button", { name: "Save beach.jpg to Files" }));
    const dialog = await screen.findByRole("dialog", { name: "Save to Files" });
    expect(within(dialog).getByText("The file keeps a link to its message in the chat.")).toBeTruthy();
    fireEvent.click(await within(dialog).findByRole("button", { name: "Save to “My files › Saved from chat”" }));
    await waitFor(() =>
      expect(requests(fetchMock, "POST", "/files/sources/chat-files/save")).toEqual([{ url: "/files/sources/chat-files/save", body: { room_id: ALICE, event_id: "$9" } }]),
    );

    fireEvent.pointerDown(screen.getByRole("button", { name: "Actions for beach.jpg" }), { button: 0, ctrlKey: false });
    fireEvent.click(await screen.findByRole("menuitem", { name: "Show in chat" }));
    const ui = useUiStore.getState();
    expect(ui.chatRoomId).toBe(ALICE);
    expect(ui.viewMode).toBe("chat");
  });

  it("are a place in the sidebar only when chat is set up", async () => {
    stubFilesServer({});
    const onPlace = vi.fn();
    const { unmount } = renderQ(<FilesSidebar place={{ kind: "folder", id: null }} openPath={[]} onPlace={onPlace} />);
    await screen.findByText("Mail attachments");
    await waitFor(() => expect(screen.queryByRole("button", { name: "Chat files" })).toBeNull());
    unmount();
    stubFilesServer({ chatGroups: GROUPS });
    renderQ(<FilesSidebar place={{ kind: "folder", id: null }} openPath={[]} onPlace={onPlace} />);
    fireEvent.click(await screen.findByRole("button", { name: "Chat files" }));
    expect(onPlace).toHaveBeenCalledWith({ kind: "chat" });
  });
});

describe("Save to Files from a chat", () => {
  it("starts in *Saved from chat* when it is there and sends another name", async () => {
    const { fetchMock } = stubFilesServer({ items: [entry({ id: 2, name: "Saved from chat", kind: "folder" })] });
    renderQ(<SaveToFilesDialog chatFile={{ roomId: BOOK, eventId: "$1", filename: "minutes.pdf" }} onClose={() => {}} />);
    const dialog = await screen.findByRole("dialog", { name: "Save to Files" });
    const path = within(dialog).getByRole("navigation", { name: "Path" });
    await waitFor(() => expect(within(path).getByRole("button", { name: "Saved from chat" }).getAttribute("aria-current")).toBe("location"));
    fireEvent.change(within(dialog).getByLabelText("Name"), { target: { value: "December minutes.pdf" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Save here" }));
    await waitFor(() =>
      expect(requests(fetchMock, "POST", "/files/sources/chat-files/save")[0]?.body).toEqual({ room_id: BOOK, event_id: "$1", parent_id: 2, name: "December minutes.pdf" }),
    );
  });
});

import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAuthStore } from "@/stores/useAuthStore";
import { useUiStore } from "@/stores/useUiStore";
import { expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";
import { TAGS, entry, mailItem, requests, stubFilesServer } from "@/test/filesServer";
import type { MailAttachmentGroup } from "@/types/files";
import { AttachFromFilesDialog, fileForAttaching } from "../AttachFromFilesDialog";
import { setDateFormat } from "@/lib/dateLocale";
import { MailAttachmentsView } from "../MailAttachmentsView";
import { SaveToFilesDialog } from "../SaveToFilesDialog";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

function renderQ(ui: ReactElement) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(<QueryClientProvider client={client}>{ui}</QueryClientProvider>);
}

const GROUPS: MailAttachmentGroup[] = [
  {
    folder_id: "f-inbox",
    uid: 7,
    date: 1765000000,
    subject: "Invoice December",
    from_name: "Alice",
    from_address: "alice@example.com",
    account: null,
    tags: [TAGS[0]],
    attachments: [mailItem({ attachment_id: "1", filename: "invoice.pdf", tags: [TAGS[0]] }), mailItem({ attachment_id: "2", filename: "terms.docx", file_type: "docs", tags: [TAGS[0]] })],
  },
  {
    folder_id: "f-inbox",
    uid: 9,
    date: 1764900000,
    subject: "Photos",
    from_name: "",
    from_address: "bob@example.com",
    account: "Work",
    tags: [],
    attachments: [mailItem({ attachment_id: "1", uid: 9, filename: "beach.jpg", file_type: "images", from_name: "", from_address: "bob@example.com", subject: "Photos" })],
  },
];

beforeEach(() => {
  useAuthStore.setState({ accounts: [{ id: "a1", email: "alice@example.com", imapHost: "imap", smtpHost: "smtp" }], activeAccountId: "a1" });
});
afterEach(() => vi.unstubAllGlobals());

/** A drag's data as the browser keeps it (jsdom has no DataTransfer). */
function dataTransfer() {
  const data = new Map<string, string>();
  return { effectAllowed: "uninitialized", dropEffect: "none", types: [] as string[], setData: (k: string, v: string) => void data.set(k, v), getData: (k: string) => data.get(k) ?? "" };
}

describe("Mail attachments", () => {
  it("are grouped by message with their files listed at once on a desktop, the message's tags marked as inherited", async () => {
    const { fetchMock } = stubFilesServer({ groups: GROUPS });
    renderQ(<MailAttachmentsView isMobile={false} query="" />);
    const groups = await screen.findAllByTestId("mail-attachment-group");
    expect(groups).toHaveLength(2);
    expect(requests(fetchMock, "GET", "/files/sources/mail-attachments")[0].url).toContain("group=message");
    const first = within(groups[0]);
    expect(first.getByText("Alice")).toBeTruthy();
    expect(first.getByText("Invoice December")).toBeTruthy();
    expect(first.getByTitle("Receipts (the message's tag)")).toBeTruthy();
    // The sender's address when there is no name; the account it came from.
    expect(within(groups[1]).getByText("bob@example.com")).toBeTruthy();
    expect(within(groups[1]).getByText(/Work/)).toBeTruthy();
    // No row to open: the names are there.
    expect(first.queryByRole("button", { name: /more files?$/ })).toBeNull();
    expect(first.getAllByTestId("mail-attachment").map((r) => within(r).getAllByRole("button")[0].textContent)).toEqual(["invoice.pdf", "terms.docx"]);
  });

  it("folds files past the third on a desktop", async () => {
    const many = { ...GROUPS[0], attachments: ["a.pdf", "b.pdf", "c.pdf", "d.pdf", "e.pdf"].map((f, i) => mailItem({ attachment_id: String(i + 1), filename: f })) };
    stubFilesServer({ groups: [many] });
    renderQ(<MailAttachmentsView isMobile={false} query="" />);
    const group = within(await screen.findByTestId("mail-attachment-group"));
    expect(group.getAllByTestId("mail-attachment")).toHaveLength(3);
    fireEvent.click(group.getByRole("button", { name: "Show 2 more files" }));
    expect(group.getAllByTestId("mail-attachment")).toHaveLength(5);
    fireEvent.click(group.getByRole("button", { name: "Show fewer" }));
    expect(group.getAllByTestId("mail-attachment")).toHaveLength(3);
  });

  it("on a phone, a folded row names its first file and how many more, and opens to all of them", async () => {
    stubFilesServer({ groups: GROUPS });
    renderQ(<MailAttachmentsView isMobile query="" />);
    const first = within((await screen.findAllByTestId("mail-attachment-group"))[0]);
    expect(first.getByText("invoice.pdf")).toBeTruthy();
    expect(first.getByText("+1")).toBeTruthy();
    expect(first.queryAllByTestId("mail-attachment")).toHaveLength(0);
    fireEvent.click(first.getByRole("button", { expanded: false }));
    expect(first.getByText("2 files")).toBeTruthy();
    expect(first.getAllByTestId("mail-attachment")).toHaveLength(2);
  });

  it("can be one flat list, and filtered by type", async () => {
    const { fetchMock } = stubFilesServer({ groups: GROUPS });
    renderQ(<MailAttachmentsView isMobile={false} query="" />);
    await screen.findAllByTestId("mail-attachment-group");
    fireEvent.click(screen.getByRole("button", { name: "One list" }));
    await waitFor(() => expect(screen.getAllByTestId("mail-attachment")).toHaveLength(3));
    expect(requests(fetchMock, "GET", "/files/sources/mail-attachments").at(-1)!.url).not.toContain("group=");
    fireEvent.change(screen.getByRole("combobox", { name: "Type" }), { target: { value: "pdf" } });
    await waitFor(() => expect(requests(fetchMock, "GET", "/files/sources/mail-attachments").at(-1)!.url).toContain("type=pdf"));
  });

  it("takes the date filters in the ISO format when that is the date format chosen", async () => {
    setDateFormat("iso");
    try {
      const { fetchMock } = stubFilesServer({ groups: GROUPS });
      renderQ(<MailAttachmentsView isMobile={false} query="" />);
      await screen.findAllByTestId("mail-attachment-group");
      const after = screen.getByRole("textbox", { name: "After" }) as HTMLInputElement;
      fireEvent.change(after, { target: { value: "2026-12-01" } });
      fireEvent.blur(after);
      await waitFor(() => expect(requests(fetchMock, "GET", "/files/sources/mail-attachments").at(-1)!.url).toContain("after=2026-12-01"));
      expect(after.value).toBe("2026-12-01");
    } finally {
      setDateFormat("browser");
    }
  });

  it("show an Office document's first page and a video's frame when the server makes them", async () => {
    const docx = "application/vnd.openxmlformats-officedocument.wordprocessingml.document";
    const withVideo: MailAttachmentGroup[] = [
      {
        ...GROUPS[0],
        attachments: [
          GROUPS[0].attachments[0],
          mailItem({ attachment_id: "2", filename: "terms.docx", file_type: "docs", content_type: docx }),
          mailItem({ attachment_id: "3", filename: "clip.mp4", file_type: "other", content_type: "video/mp4" }),
        ],
      },
    ];
    stubFilesServer({ groups: withVideo, capabilities: ["files", "office_preview", "video_thumbs"] });
    renderQ(<MailAttachmentsView isMobile={false} query="" />);
    const rows = await screen.findAllByTestId("mail-attachment");
    const img = (i: number) => within(rows[i]).getByTestId("mail-attachment-thumb").querySelector("img");
    await waitFor(() => expect(img(1)).not.toBeNull());
    await waitFor(() => expect(img(2)).not.toBeNull());
    expect(img(1)!.getAttribute("data-src")).toContain("/messages/f-inbox/7/attachments/2/thumb?size=small");
    expect(img(1)!.className).toContain("object-contain");
    expect(img(2)!.getAttribute("data-src")).toContain("/messages/f-inbox/7/attachments/3/thumb?size=small");
    expect(img(2)!.className).toContain("object-cover");
  });

  it("show a thumbnail of a picture or PDF in the row, the icon for other files and when it fails", async () => {
    const { fetchMock } = stubFilesServer({ groups: GROUPS, noThumbs: ["/messages/f-inbox/9/attachments/1/thumb"] });
    renderQ(<MailAttachmentsView isMobile={false} query="" />);
    const rows = await screen.findAllByTestId("mail-attachment");
    const img = (i: number) => within(rows[i]).getByTestId("mail-attachment-thumb").querySelector("img");
    // The PDF: its first page whole.
    await waitFor(() => expect(img(0)).not.toBeNull());
    expect(img(0)!.getAttribute("data-src")).toContain("/messages/f-inbox/7/attachments/1/thumb?size=small");
    expect(img(0)!.className).toContain("object-contain");
    expect(img(0)!.getAttribute("alt")).toBe("");
    expect(img(1)).toBeNull();
    expect(within(rows[1]).getByTestId("mail-attachment-thumb").querySelector("svg")).toBeTruthy();
    // The picture: none from the server (415), the icon stays.
    await waitFor(() => expect(requests(fetchMock, "GET", /\/9\/attachments\/1\/thumb/)).toHaveLength(1));
    await act(async () => {});
    expect(img(2)).toBeNull();
    expect(within(rows[2]).getByTestId("mail-attachment-thumb").querySelector("svg")).toBeTruthy();
  });

  it("as tiles keep the messages as headers, and a tile has the row's menu", async () => {
    useUiStore.setState({ filesPlaceViews: { mail: "grid", chat: "list" } });
    try {
      stubFilesServer({ groups: GROUPS });
      renderQ(<MailAttachmentsView isMobile={false} query="" />);
      const groups = await screen.findAllByTestId("place-grid-group");
      expect(groups).toHaveLength(2);
      expect(within(groups[0]).getByText("Invoice December")).toBeTruthy();
      expect(within(groups[0]).getByText("Alice")).toBeTruthy();
      expect(within(groups[0]).getAllByTestId("file-tile-name").map((n) => n.textContent)).toEqual(["invoice.pdf", "terms.docx"]);
      expect(within(groups[1]).getByText("Photos")).toBeTruthy();
      const beach = within(groups[1]).getByTestId("place-tile");
      expect((await within(beach).findByTestId("file-thumb")).getAttribute("data-src")).toContain("/messages/f-inbox/9/attachments/1/thumb?size=grid");
      await waitFor(() => expect(within(groups[0]).getAllByTestId("place-tile")[0].querySelector("img")!.className).toContain("object-contain"));
      // The PDF page as a framed sheet, the photo without a frame.
      expect(within(groups[0]).getAllByTestId("place-tile")[0].querySelector("img")!.className).toContain("ring-1");
      expect(within(beach).getByTestId("file-thumb").className).not.toContain("ring-1");
      expect(screen.queryAllByTestId("mail-attachment")).toHaveLength(0);

      fireEvent.pointerDown(within(beach).getByRole("button", { name: "Actions for beach.jpg" }), { button: 0, ctrlKey: false });
      const menu = await screen.findByRole("menu");
      expect(within(menu).getAllByRole("menuitem").map((i) => i.textContent)).toEqual(["Preview", "Download", "Save to Files", "Show message"]);
      fireEvent.keyDown(menu, { key: "Escape" });

      // One list: one run of tiles, no headers.
      fireEvent.click(screen.getByRole("button", { name: "One list" }));
      await waitFor(() => expect(screen.getAllByTestId("place-tile")).toHaveLength(3));
      expect(screen.getAllByTestId("place-grid-group")).toHaveLength(1);
      expect(screen.queryByText("Invoice December")).toBeNull();

      // A tile opens the preview.
      fireEvent.click(screen.getByRole("button", { name: "beach.jpg" }));
      expect(await screen.findByRole("dialog")).toBeTruthy();
    } finally {
      useUiStore.setState({ filesPlaceViews: { mail: "list", chat: "list" } });
    }
  });

  it("saves one to My files from its row", async () => {
    const { fetchMock } = stubFilesServer({ groups: GROUPS });
    renderQ(<MailAttachmentsView isMobile={false} query="" />);
    fireEvent.click(await screen.findByRole("button", { name: "Save beach.jpg to Files" }));
    const dialog = await screen.findByRole("dialog", { name: "Save to Files" });
    fireEvent.click(await within(dialog).findByRole("button", { name: "Save to “My files › Saved from mail”" }));
    await waitFor(() => expect(requests(fetchMock, "POST", /save-to-files$/).map((r) => r.url)).toEqual(["/messages/f-inbox/9/attachments/1/save-to-files"]));
  });

  it("drag a row or tile out of the browser as the attachment's download (#123)", async () => {
    stubFilesServer({ groups: GROUPS });
    const { unmount } = renderQ(<MailAttachmentsView isMobile={false} query="" />);
    const [first] = await screen.findAllByTestId("mail-attachment-group");
    const row = within(first).getAllByTestId("mail-attachment")[0];
    expect(row.getAttribute("draggable")).toBe("true");
    const dt = dataTransfer();
    fireEvent.dragStart(row, { dataTransfer: dt });
    expect(dt.getData("DownloadURL")).toBe(`application/pdf:invoice.pdf:${window.location.origin}/api/messages/f-inbox/7/attachments/1?account_id=a1`);
    unmount();

    useUiStore.setState({ filesPlaceViews: { mail: "grid", chat: "list" } });
    try {
      renderQ(<MailAttachmentsView isMobile={false} query="" />);
      const groups = await screen.findAllByTestId("place-grid-group");
      const beach = within(groups[1]).getByTestId("place-tile");
      expect(beach.getAttribute("draggable")).toBe("true");
      const tileDt = dataTransfer();
      fireEvent.dragStart(beach, { dataTransfer: tileDt });
      expect(tileDt.getData("DownloadURL")).toBe(`application/pdf:beach.jpg:${window.location.origin}/api/messages/f-inbox/9/attachments/1?account_id=a1`);
    } finally {
      useUiStore.setState({ filesPlaceViews: { mail: "list", chat: "list" } });
    }
  });

  it("on a phone a row is not draggable", async () => {
    stubFilesServer({ groups: GROUPS });
    renderQ(<MailAttachmentsView isMobile query="" />);
    const [first] = await screen.findAllByTestId("mail-attachment-group");
    fireEvent.click(within(first).getAllByRole("button")[0]);
    const row = (await within(first).findAllByTestId("mail-attachment"))[0];
    expect(row.getAttribute("draggable")).toBeNull();
  });
});

describe("Save to Files", () => {
  const ATT = { folder: "f-inbox", uid: 7, attachmentId: "1", filename: "invoice.pdf" };

  it("saves to *Saved from mail* by default (made by the server when missing)", async () => {
    const { fetchMock } = stubFilesServer({ items: [entry({ id: 1, name: "Projects", kind: "folder" })] });
    const onClose = vi.fn();
    renderQ(<SaveToFilesDialog attachment={ATT} onClose={onClose} />);
    const dialog = await screen.findByRole("dialog", { name: "Save to Files" });
    await waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));
    expectModalDialog(dialog, { name: "Save to Files" });
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    expect((within(dialog).getByLabelText("Name") as HTMLInputElement).value).toBe("invoice.pdf");
    fireEvent.click(within(dialog).getByRole("button", { name: "Save to “My files › Saved from mail”" }));
    await waitFor(() => expect(requests(fetchMock, "POST", /save-to-files$/)).toEqual([{ url: "/messages/f-inbox/7/attachments/1/save-to-files", body: {} }]));
    await waitFor(() => expect(onClose).toHaveBeenCalled());
  });

  it("starts in *Saved from mail* when it is there, saves to another folder with another name", async () => {
    const { fetchMock } = stubFilesServer({
      items: [entry({ id: 1, name: "Projects", kind: "folder" }), entry({ id: 2, name: "Saved from mail", kind: "folder" }), entry({ id: 3, name: "Bills", kind: "folder", parent_id: 1 })],
    });
    renderQ(<SaveToFilesDialog attachment={ATT} onClose={() => {}} />);
    const dialog = await screen.findByRole("dialog", { name: "Save to Files" });
    const path = within(dialog).getByRole("navigation", { name: "Path" });
    await waitFor(() => expect(within(path).getByRole("button", { name: "Saved from mail" }).getAttribute("aria-current")).toBe("location"));
    fireEvent.click(within(path).getByRole("button", { name: "My files" }));
    fireEvent.click(await within(dialog).findByRole("button", { name: "Projects" }));
    fireEvent.click(await within(dialog).findByRole("button", { name: "Bills" }));
    await waitFor(() => expect(within(path).getByRole("button", { name: "Bills" })).toBeTruthy());
    fireEvent.change(within(dialog).getByLabelText("Name"), { target: { value: "December invoice.pdf" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Save here" }));
    await waitFor(() => expect(requests(fetchMock, "POST", /save-to-files$/)[0]?.body).toEqual({ parent_id: 3, name: "December invoice.pdf" }));
  });
});

describe("Attach from Files", () => {
  const ITEMS = [
    entry({ id: 1, name: "Projects", kind: "folder" }),
    entry({ id: 2, name: "offer.pdf", file_type: "pdf", mime: "application/pdf", parent_id: 1 }),
    entry({ id: 3, name: "logo.png", file_type: "images", mime: "image/png" }),
  ];

  it("picks files from several folders and gives them to the composer", async () => {
    stubFilesServer({ items: ITEMS });
    const onAttach = vi.fn();
    renderQ(<AttachFromFilesDialog onAttach={onAttach} onClose={() => {}} />);
    const dialog = await screen.findByRole("dialog", { name: "Attach from Files" });
    await waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));
    expectModalDialog(dialog, { name: "Attach from Files" });
    await within(dialog).findByText("logo.png");
    await expectNoAxeViolations(dialog);
    const confirm = within(dialog).getByTestId("attach-from-files-confirm") as HTMLButtonElement;
    expect(confirm.disabled).toBe(true);
    fireEvent.click(within(dialog).getByRole("checkbox", { name: /logo\.png/ }));
    fireEvent.click(within(dialog).getByRole("button", { name: "Projects" }));
    fireEvent.click(await within(dialog).findByRole("checkbox", { name: /offer\.pdf/ }));
    expect(within(dialog).getByText("2 selected")).toBeTruthy();
    expect(confirm.textContent).toBe("Attach 2");
    fireEvent.click(confirm);
    expect(onAttach.mock.calls[0][0].map((f: { name: string }) => f.name)).toEqual(["logo.png", "offer.pdf"]);
  });

  it("finds files with the search", async () => {
    stubFilesServer({ items: ITEMS });
    renderQ(<AttachFromFilesDialog onAttach={() => {}} onClose={() => {}} />);
    const dialog = await screen.findByRole("dialog", { name: "Attach from Files" });
    fireEvent.change(within(dialog).getByRole("searchbox", { name: "Search files" }), { target: { value: "offer" } });
    expect(await within(dialog).findByRole("checkbox", { name: /offer\.pdf/ })).toBeTruthy();
    expect(within(dialog).getByText(/Projects$/)).toBeTruthy();
  });

  it("does not let a file over the attachment limit be picked, nor fetches it", async () => {
    const big = entry({ id: 4, name: "video.mp4", mime: "video/mp4", size: 300 * 1024 * 1024 });
    const { fetchMock } = stubFilesServer({ items: [...ITEMS, big] });
    renderQ(<AttachFromFilesDialog onAttach={() => {}} onClose={() => {}} />);
    const dialog = await screen.findByRole("dialog", { name: "Attach from Files" });
    const box = (await within(dialog).findByRole("checkbox", { name: /video\.mp4/ })) as HTMLInputElement;
    expect(box.disabled).toBe(true);
    expect(within(dialog).getByText(/too large to attach/)).toBeTruthy();
    expect((within(dialog).getByRole("checkbox", { name: /logo\.png/ }) as HTMLInputElement).disabled).toBe(false);
    await expect(fileForAttaching(big)).rejects.toThrow(/video\.mp4/);
    expect(requests(fetchMock, "GET", "/files/4/content")).toHaveLength(0);
  });

  it("fetches a picked file's bytes, named and typed as in Files", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS });
    const file = await act(() => fileForAttaching(ITEMS[1]));
    expect(file.name).toBe("offer.pdf");
    expect(file.type).toBe("application/pdf");
    expect(await file.text()).toBe("bytes of offer.pdf");
    expect(requests(fetchMock, "GET", "/files/2/content")).toHaveLength(1);
  });
});

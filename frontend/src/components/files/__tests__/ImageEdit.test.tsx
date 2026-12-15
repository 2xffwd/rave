import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactElement } from "react";
import { toast } from "sonner";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useFileList } from "@/hooks/useFiles";
import { useAuthStore } from "@/stores/useAuthStore";
import { entry, mailItem, requests, stubFilesServer } from "@/test/filesServer";
import { FilePreview } from "../FilePreview";
import { MailAttachmentsView } from "../MailAttachmentsView";

/*
 * Quick edits of pictures (#107) from the previews: a file of My files gets
 * a new version, a mail attachment is saved to Files as an edited copy.
 */

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));
vi.mock("@/lib/imageEdit", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/imageEdit")>()),
  loadImage: vi.fn(async () => ({ naturalWidth: 400, naturalHeight: 300 }) as HTMLImageElement),
  renderPreview: vi.fn(async () => "blob:edited"),
}));

function renderQ(ui: ReactElement) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(<QueryClientProvider client={client}>{ui}</QueryClientProvider>);
}

/** My files' top folder in the preview, as the Files view gives it. */
function Preview({ initial }: { initial: number }) {
  const list = useFileList(null);
  if (!list.data) return null;
  return <FilePreview files={list.data.items} initial={initial} onClose={() => {}} />;
}

const picture = () => within(screen.getByTestId("zoomable-image")).getByRole("img");
const editCalls = (fetchMock: ReturnType<typeof vi.fn>) =>
  fetchMock.mock.calls
    .filter(([input, init]) => String(input).includes("/image-edit") && (init as RequestInit | undefined)?.method === "POST")
    .map(([input, init]) => ({
      url: String(input).replace(/^.*\/api/, ""),
      ifMatch: new Headers((init as RequestInit).headers).get("If-Match"),
      body: JSON.parse(String((init as RequestInit).body)),
    }));

beforeEach(() => {
  vi.clearAllMocks();
  useAuthStore.setState({ accounts: [{ id: "a1", email: "alice@example.com", imapHost: "imap", smtpHost: "smtp" }], activeAccountId: "a1" });
});
afterEach(() => vi.unstubAllGlobals());

describe("Quick edits in Files", () => {
  const ITEMS = [entry({ id: 1, name: "beach.jpg", mime: "image/jpeg", file_type: "images" }), entry({ id: 2, name: "notes.txt", mime: "text/plain" })];

  it("sends the steps with If-Match and shows the new version", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS });
    renderQ(<Preview initial={1} />);
    await waitFor(() => expect(picture().getAttribute("src")).toContain("v=e1"));
    fireEvent.click(screen.getByRole("button", { name: "Quick edit" }));
    fireEvent.click(await screen.findByRole("button", { name: "Rotate left (Shift+R)" }));
    fireEvent.click(screen.getByRole("button", { name: "Crop" }));
    fireEvent.click(screen.getByRole("button", { name: "Apply crop" }));
    fireEvent.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(editCalls(fetchMock)).toHaveLength(1));
    expect(editCalls(fetchMock)[0]).toEqual({
      url: "/files/1/image-edit",
      ifMatch: '"e1"',
      body: { ops: [{ op: "rotate_left" }, { op: "crop", x: 0.1, y: 0.1, width: 0.8, height: 0.8 }] },
    });
    expect(toast.success).toHaveBeenCalledWith("Saved as a new version. The earlier one is in Versions.");
    // The list loads again: the picture of the new version is shown, the edit bar is gone.
    await waitFor(() => expect(picture().getAttribute("src")).toContain("v=e1v11"));
    expect(screen.queryByTestId("image-edit-bar")).toBeNull();
  });

  it("tells when the file changed meanwhile (kept as a conflict version)", async () => {
    const { fetchMock, state } = stubFilesServer({ items: ITEMS });
    renderQ(<Preview initial={1} />);
    fireEvent.click(await screen.findByRole("button", { name: "Quick edit" }));
    fireEvent.click(await screen.findByRole("button", { name: "Flip horizontally" }));
    state.items[0].etag = "e1-elsewhere";
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(toast.error).toHaveBeenCalledWith("The file changed elsewhere in the meantime; your save was kept as a conflict version."));
    expect(editCalls(fetchMock)).toHaveLength(1);
    await waitFor(() => expect(screen.queryByTestId("image-edit-bar")).toBeNull());
  });

  it("says where a GIF's edit went: a PNG beside it", async () => {
    stubFilesServer({ items: [entry({ id: 3, name: "anim.gif", mime: "image/gif", file_type: "images" })] });
    renderQ(<Preview initial={3} />);
    fireEvent.click(await screen.findByRole("button", { name: "Quick edit" }));
    fireEvent.click(await screen.findByRole("button", { name: "Rotate right (R)" }));
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith("Saved as anim.png next to the original (this format cannot be saved back).", expect.anything()));
  });

  it("is not offered for what is not a picture the server edits", async () => {
    stubFilesServer({ items: [entry({ id: 4, name: "logo.svg", mime: "image/svg+xml", file_type: "images" })] });
    renderQ(<Preview initial={4} />);
    await screen.findByRole("toolbar", { name: "Picture view" });
    expect(screen.queryByRole("button", { name: "Quick edit" })).toBeNull();
  });
});

describe("Quick edits of a mail attachment", () => {
  it("save an edited copy to Files", async () => {
    const groups = [
      {
        folder_id: "f-inbox",
        uid: 9,
        date: 1764900000,
        subject: "Photos",
        from_name: "Bob",
        from_address: "bob@example.com",
        account: null,
        tags: [],
        attachments: [mailItem({ attachment_id: "1", uid: 9, filename: "beach.jpg", file_type: "images", content_type: "image/jpeg" })],
      },
    ];
    const { fetchMock } = stubFilesServer({ groups });
    renderQ(<MailAttachmentsView isMobile={false} query="" />);
    const row = await screen.findByTestId("mail-attachment");
    fireEvent.click(within(row).getAllByRole("button")[0]);
    fireEvent.click(await screen.findByRole("button", { name: "Quick edit" }));
    fireEvent.click(await screen.findByRole("button", { name: "Flip vertically" }));
    fireEvent.click(screen.getByRole("button", { name: "Save to Files…" }));

    const dialog = await screen.findByRole("dialog", { name: "Save to Files" });
    expect(within(dialog).getByText("The edited picture is saved as a new file with a link to its message.")).toBeTruthy();
    fireEvent.click(await within(dialog).findByRole("button", { name: "Save to “My files › Saved from mail”" }));
    await waitFor(() =>
      expect(requests(fetchMock, "POST", /save-to-files$/)).toEqual([{ url: "/messages/f-inbox/9/attachments/1/save-to-files", body: { image_ops: [{ op: "flip_vertical" }] } }]),
    );
    await waitFor(() => expect(screen.queryByTestId("image-edit-bar")).toBeNull());
  });

  it("keeps the edit open when Save to Files is cancelled", async () => {
    const groups = [
      {
        folder_id: "f-inbox",
        uid: 9,
        date: 1764900000,
        subject: "Photos",
        from_name: "Bob",
        from_address: "bob@example.com",
        account: null,
        tags: [],
        attachments: [mailItem({ attachment_id: "1", uid: 9, filename: "beach.png", file_type: "images", content_type: "image/png" })],
      },
    ];
    const { fetchMock } = stubFilesServer({ groups });
    renderQ(<MailAttachmentsView isMobile={false} query="" />);
    fireEvent.click(within(await screen.findByTestId("mail-attachment")).getAllByRole("button")[0]);
    fireEvent.click(await screen.findByRole("button", { name: "Quick edit" }));
    fireEvent.click(await screen.findByRole("button", { name: "Rotate right (R)" }));
    fireEvent.click(screen.getByRole("button", { name: "Save to Files…" }));
    const dialog = await screen.findByRole("dialog", { name: "Save to Files" });
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Save to Files" })).toBeNull());
    expect(screen.getByTestId("image-edit-bar")).toBeTruthy();
    expect(requests(fetchMock, "POST", /save-to-files$/)).toEqual([]);
  });
});

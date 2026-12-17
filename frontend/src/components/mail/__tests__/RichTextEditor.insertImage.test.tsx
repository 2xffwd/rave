import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { useState } from "react";
import { afterEach, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { useAuthStore } from "@/stores/useAuthStore";
import { entry, immichAsset, requests, stubFilesServer } from "@/test/filesServer";
import { RichTextEditor, type PickedImage } from "../RichTextEditor";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

// jsdom has no layout; ProseMirror asks for rects when scrolling the cursor into view.
beforeAll(() => {
  const noRects = () => [] as unknown as DOMRectList;
  Range.prototype.getClientRects = noRects;
  Range.prototype.getBoundingClientRect = () => new DOMRect();
  Element.prototype.getClientRects = noRects;
});

beforeEach(() => {
  useAuthStore.setState({ accounts: [{ id: "a1", email: "alice@example.com", imapHost: "imap", smtpHost: "smtp" }], activeAccountId: "a1" });
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

const BEACH = "c4e997f9-d8df-49de-996f-28e9e108c41e";
const CLIP = "d0c9946f-49e1-4a25-aac9-f96b687c068d";

const ITEMS = [
  entry({ id: 1, name: "photo.png", mime: "image/png", file_type: "images" }),
  entry({ id: 2, name: "IMG_0001.heic", mime: "image/heic", file_type: "images", size: 90 * 1024 * 1024 }),
  entry({ id: 3, name: "notes.txt", mime: "text/plain" }),
  entry({ id: 4, name: "huge.jpg", mime: "image/jpeg", file_type: "images", size: 90 * 1024 * 1024 }),
];

function renderEditor(imageSources?: { files: boolean; immich: boolean }, pickedImage?: (pick: PickedImage) => Promise<string | null>) {
  const state = { body: "<p>Hi</p>" };
  let n = 0;
  const onImageUpload = vi.fn(async (file: File): Promise<string | null> => (file ? `/api/drafts/7/attachments/att${++n}/content` : null));
  function Harness() {
    const [b, setB] = useState(state.body);
    state.body = b;
    return <RichTextEditor content={b} onChange={setB} onImageUpload={onImageUpload} imageSources={imageSources} pickedImage={pickedImage} />;
  }
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <Harness />
    </QueryClientProvider>,
  );
  return { state, onImageUpload };
}

async function pressInsertImage() {
  await act(async () => {
    fireEvent.mouseDown(screen.getByTitle("Insert image"));
  });
}

describe("Insert image from Files and Immich", () => {
  it("opens the file picker straight away with neither Files nor Immich", async () => {
    stubFilesServer({ capabilities: [] });
    const click = vi.spyOn(HTMLInputElement.prototype, "click").mockImplementation(() => {});
    renderEditor({ files: false, immich: false });
    await pressInsertImage();
    expect(click).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("offers only the sources there are", async () => {
    stubFilesServer({ items: ITEMS });
    const click = vi.spyOn(HTMLInputElement.prototype, "click").mockImplementation(() => {});
    renderEditor({ files: true, immich: false });
    await pressInsertImage();
    const menu = screen.getByRole("menu", { name: "Insert image" });
    expect(within(menu).getAllByRole("menuitem").map((b) => b.textContent)).toEqual(["From your computer", "From Files"]);
    expect(click).not.toHaveBeenCalled();
    // From your computer: the file picker, as without the menu.
    fireEvent.click(within(menu).getByRole("menuitem", { name: "From your computer" }));
    expect(click).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("lists Immich too when it is connected", async () => {
    stubFilesServer({ items: ITEMS, immich: { assets: [] } });
    renderEditor({ files: true, immich: true });
    await pressInsertImage();
    await within(screen.getByRole("menu")).findByRole("menuitem", { name: "From Immich" });
    expect(within(screen.getByRole("menu")).getAllByRole("menuitem").map((b) => b.textContent)).toEqual([
      "From your computer",
      "From Files",
      "From Immich",
    ]);
  });

  it("leaves Immich out while no account is connected", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS, capabilities: ["files", "immich"] });
    renderEditor({ files: true, immich: true });
    await pressInsertImage();
    await waitFor(() => expect(requests(fetchMock, "GET", "/files/sources/immich/account")).toHaveLength(1));
    expect(within(screen.getByRole("menu")).getAllByRole("menuitem").map((b) => b.textContent)).toEqual(["From your computer", "From Files"]);
  });

  it("inserts pictures from Files through the upload, HEIC as its JPEG preview", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS, capabilities: ["files", "heic_preview"] });
    const { state, onImageUpload } = renderEditor({ files: true, immich: false });
    await pressInsertImage();
    fireEvent.click(screen.getByRole("menuitem", { name: "From Files" }));
    const dialog = await screen.findByRole("dialog", { name: "Insert pictures" });
    const box = (name: string) =>
      within(dialog)
        .getByText(name)
        .closest("label")!
        .querySelector("input") as HTMLInputElement;
    await waitFor(() => expect(box("IMG_0001.heic").disabled).toBe(false));
    // Pictures only, and one from its own bytes only within the attachment limit.
    expect(box("notes.txt").disabled).toBe(true);
    expect(box("huge.jpg").disabled).toBe(true);
    fireEvent.click(box("photo.png"));
    fireEvent.click(box("IMG_0001.heic"));
    const confirm = within(dialog).getByTestId("attach-from-files-confirm");
    expect(confirm.textContent).toBe("Insert 2");
    fireEvent.click(confirm);

    await waitFor(() => expect(onImageUpload).toHaveBeenCalledTimes(2));
    const [png, heic] = onImageUpload.mock.calls.map(([f]) => f);
    expect([png.name, png.type]).toEqual(["photo.png", "image/png"]);
    expect([heic.name, heic.type]).toEqual(["IMG_0001.jpg", "image/jpeg"]);
    expect(requests(fetchMock, "GET", "/files/1/content")).toHaveLength(1);
    expect(requests(fetchMock, "GET", "/files/2/preview.jpg")).toHaveLength(1);
    expect(requests(fetchMock, "GET", "/files/2/content")).toHaveLength(0);
    await waitFor(() => expect(state.body.match(/<img /g)?.length).toBe(2));
    expect(state.body).toContain('src="/api/drafts/7/attachments/att1/content"');
    expect(state.body).toContain('src="/api/drafts/7/attachments/att2/content"');
  });

  it("leaves HEIC out when the server cannot convert it", async () => {
    stubFilesServer({ items: ITEMS });
    renderEditor({ files: true, immich: false });
    await pressInsertImage();
    fireEvent.click(screen.getByRole("menuitem", { name: "From Files" }));
    const dialog = await screen.findByRole("dialog", { name: "Insert pictures" });
    const heic = (await within(dialog).findByText("IMG_0001.heic")).closest("label")!.querySelector("input")!;
    expect(heic.disabled).toBe(true);
  });

  it("inserts an Immich photo's preview, not its original", async () => {
    const { fetchMock } = stubFilesServer({
      items: ITEMS,
      immich: {
        assets: [
          immichAsset({ id: BEACH, filename: "beach.jpg", size: 90 * 1024 * 1024 }),
          immichAsset({ id: CLIP, filename: "clip.mp4", media: "video", content_type: "video/mp4", file_type: "other" }),
        ],
      },
    });
    const { state, onImageUpload } = renderEditor({ files: true, immich: true });
    await pressInsertImage();
    fireEvent.click(await screen.findByRole("menuitem", { name: "From Immich" }));
    const dialog = await screen.findByRole("dialog", { name: "Insert pictures" });
    expect((await within(dialog).findByRole("tab", { name: "Immich" })).getAttribute("aria-selected")).toBe("true");
    // A large photo is fine (its preview goes in); a video is not a picture.
    const beach = (await within(dialog).findByRole("button", { name: "beach.jpg" })) as HTMLButtonElement;
    expect(beach.disabled).toBe(false);
    expect((within(dialog).getByRole("button", { name: "clip.mp4" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(beach);
    fireEvent.click(within(dialog).getByTestId("attach-from-files-confirm"));

    await waitFor(() => expect(onImageUpload).toHaveBeenCalledTimes(1));
    const file = onImageUpload.mock.calls[0][0];
    expect([file.name, file.type]).toEqual(["beach.jpg", "image/jpeg"]);
    // The grid's thumbnails aside, one preview (~1440 px) is fetched.
    const previews = requests(fetchMock, "GET", `/files/sources/immich/assets/${BEACH}/thumb`).filter((r) => r.url.includes("size=preview"));
    expect(previews).toHaveLength(1);
    expect(requests(fetchMock, "GET", `/files/sources/immich/assets/${BEACH}/original`)).toHaveLength(0);
    expect(requests(fetchMock, "GET", "/files/sources/immich/assets")[0].url).toContain("type=image");
    await waitFor(() => expect(state.body).toContain('src="/api/drafts/7/attachments/att1/content"'));
  });

  it("hands picks to pickedImage (Notes attach them on the server) and inserts what it gives", async () => {
    const { fetchMock } = stubFilesServer({ items: ITEMS, immich: { assets: [immichAsset({ id: BEACH, filename: "beach.jpg" })] } });
    const picked = vi.fn(async (pick: PickedImage) => ("file" in pick ? `/api/notebook/attachments/f${pick.file.id}` : `/api/notebook/attachments/${pick.asset.id.slice(0, 4)}`));
    const { state, onImageUpload } = renderEditor({ files: true, immich: true }, picked);
    await pressInsertImage();
    fireEvent.click(await screen.findByRole("menuitem", { name: "From Files" }));
    let dialog = await screen.findByRole("dialog", { name: "Insert pictures" });
    fireEvent.click((await within(dialog).findByText("photo.png")).closest("label")!.querySelector("input")!);
    fireEvent.click(within(dialog).getByTestId("attach-from-files-confirm"));
    await waitFor(() => expect(state.body).toContain('src="/api/notebook/attachments/f1"'));

    await pressInsertImage();
    fireEvent.click(await screen.findByRole("menuitem", { name: "From Immich" }));
    dialog = await screen.findByRole("dialog", { name: "Insert pictures" });
    fireEvent.click(await within(dialog).findByRole("button", { name: "beach.jpg" }));
    fireEvent.click(within(dialog).getByTestId("attach-from-files-confirm"));
    await waitFor(() => expect(state.body).toContain('src="/api/notebook/attachments/c4e9"'));

    expect(picked).toHaveBeenCalledTimes(2);
    // Nothing fetched or uploaded by the editor itself.
    expect(onImageUpload).not.toHaveBeenCalled();
    expect(requests(fetchMock, "GET", "/files/1/content")).toHaveLength(0);
    expect(requests(fetchMock, "GET", `/files/sources/immich/assets/${BEACH}/thumb`).filter((r) => r.url.includes("size=preview"))).toHaveLength(0);
  });
});

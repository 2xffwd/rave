import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { toast } from "sonner";
import { useAuthStore } from "@/stores/useAuthStore";
import { expectNoAxeViolations } from "@/test/dialog";
import { requests, stubFilesServer } from "@/test/filesServer";
import { bodyImageOf, type BodyImage } from "@/lib/bodyImage";
import { BodyImageMenu, useBodyImageSave, type BodyImageMessage } from "../BodyImageMenu";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

const ORIGIN = window.location.origin;
const KEY = "0123456789abcdef0123456789abcdef";
const MESSAGE: BodyImageMessage = { folder: "f-inbox", uid: 7 };
const b64url = (s: string) => btoa(s).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const INLINE = bodyImageOf(`${ORIGIN}/api/inline/${KEY}/2/logo.png`)!;
const PROXY = bodyImageOf(`${ORIGIN}/api/img/abc/1800000000/0a1b/${b64url("https://cdn.example.org/cat.jpg")}`)!;
const DATA = bodyImageOf("data:image/png;base64,iVBORw0KGgo=")!;

/** The menu as the mail's reader shows it: Save to Files with its dialog. */
function Harness({ image, message = MESSAGE, onPreview = () => {}, onClose = () => {}, opener }: { image: BodyImage; message?: BodyImageMessage | null; onPreview?: () => void; onClose?: () => void; opener?: HTMLElement }) {
  const save = useBodyImageSave(message);
  return (
    <>
      <BodyImageMenu image={image} at={{ x: 30, y: 40 }} onClose={onClose} onPreview={onPreview} onSaveToFiles={save.saveToFiles(image)} returnFocus={opener} />
      {save.dialog}
    </>
  );
}

function renderMenu(props: Parameters<typeof Harness>[0], capabilities = ["files"]) {
  const { fetchMock } = stubFilesServer({ capabilities });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <Harness {...props} />
    </QueryClientProvider>,
  );
  return fetchMock;
}

const items = () => within(screen.getByRole("menu", { name: "Picture" })).getAllByRole("menuitem");
const labels = () => items().map((i) => i.textContent);

beforeEach(() => {
  useAuthStore.setState({ accounts: [{ id: "a1", email: "alice@example.com", imapHost: "imap", smtpHost: "smtp" }], activeAccountId: "a1" });
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  Reflect.deleteProperty(navigator, "clipboard");
});

describe("the picture menu of a mail", () => {
  it("offers Save to Files, Save as and Open in preview, from the keyboard too", async () => {
    const opener = document.createElement("button");
    document.body.appendChild(opener);
    const onClose = vi.fn();
    renderMenu({ image: INLINE, onClose, opener });
    await waitFor(() => expect(labels()).toEqual(["Save to Files…", "Save as…", "Open in preview"]));
    const menu = screen.getByRole("menu", { name: "Picture" });
    await expectNoAxeViolations(menu);
    // At the pointer; the first entry has the focus, the arrows move.
    expect([menu.style.left, menu.style.top]).toEqual(["30px", "40px"]);
    await waitFor(() => expect(items()).toContain(document.activeElement));
    const at = items().indexOf(document.activeElement as HTMLElement);
    fireEvent.keyDown(document, { key: "ArrowDown" });
    expect(document.activeElement).toBe(items()[(at + 1) % items().length]);
    // Escape closes it and the focus goes back to the picture.
    fireEvent.keyDown(document, { key: "Escape" });
    expect(onClose).toHaveBeenCalled();
    expect(document.activeElement).toBe(opener);
    opener.remove();
  });

  it("saves an inline picture as the message's attachment, under the name it shows", async () => {
    const fetchMock = renderMenu({ image: INLINE });
    fireEvent.click(await screen.findByRole("menuitem", { name: "Save to Files…" }));
    const dialog = await screen.findByRole("dialog", { name: "Save to Files" });
    expect((within(dialog).getByLabelText("Name") as HTMLInputElement).value).toBe("logo.png");
    fireEvent.click(await within(dialog).findByRole("button", { name: "Save to “My files › Saved from mail”" }));
    await waitFor(() =>
      expect(requests(fetchMock, "POST", /save-to-files$/)).toEqual([{ url: "/messages/f-inbox/7/attachments/2/save-to-files", body: { name: "logo.png" } }]),
    );
  });

  it("saves a remote picture through the server by its image proxy address, and a data: picture by its bytes", async () => {
    let fetchMock = renderMenu({ image: PROXY });
    fireEvent.click(await screen.findByRole("menuitem", { name: "Save to Files…" }));
    let dialog = await screen.findByRole("dialog", { name: "Save to Files" });
    expect((within(dialog).getByLabelText("Name") as HTMLInputElement).value).toBe("cat.jpg");
    fireEvent.click(await within(dialog).findByRole("button", { name: "Save to “My files › Saved from mail”" }));
    await waitFor(() => expect(requests(fetchMock, "POST", /save-to-files$/)).toEqual([{ url: "/messages/f-inbox/7/images/save-to-files", body: { src: PROXY.src } }]));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    cleanup();

    fetchMock = renderMenu({ image: DATA });
    fireEvent.click(await screen.findByRole("menuitem", { name: "Save to Files…" }));
    dialog = await screen.findByRole("dialog", { name: "Save to Files" });
    fireEvent.change(within(dialog).getByLabelText("Name"), { target: { value: "pixel.png" } });
    fireEvent.click(await within(dialog).findByRole("button", { name: "Save to “My files › Saved from mail”" }));
    await waitFor(() => expect(requests(fetchMock, "POST", /save-to-files$/)[0]?.body).toEqual({ src: DATA.src, name: "pixel.png" }));
  });

  it("has no Save to Files without Files, without the message on the server, or for what the server does not keep", async () => {
    renderMenu({ image: INLINE }, []);
    await waitFor(() => expect(labels()).toEqual(["Save as…", "Open in preview"]));
    cleanup();
    renderMenu({ image: INLINE, message: null });
    await waitFor(() => expect(labels()).toEqual(["Save as…", "Open in preview"]));
    cleanup();
    renderMenu({ image: bodyImageOf("data:image/svg+xml;base64,PHN2Zz4=")! });
    await waitFor(() => expect(labels()).toEqual(["Save as…", "Open in preview"]));
    cleanup();
    renderMenu({ image: bodyImageOf(`blob:${ORIGIN}/1`)! });
    await waitFor(() => expect(labels()).toEqual(["Save as…", "Open in preview"]));
  });

  it("offers Copy image where the clipboard takes pictures, and saves as the picture's name", async () => {
    const write = vi.fn(async () => {});
    vi.stubGlobal("ClipboardItem", class {
      constructor(readonly items: Record<string, Promise<Blob>>) {}
    });
    Object.defineProperty(navigator, "clipboard", { value: { write }, configurable: true });
    renderMenu({ image: INLINE });
    await waitFor(() => expect(labels()).toEqual(["Save to Files…", "Save as…", "Copy image", "Open in preview"]));

    const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
      expect([this.href, this.download]).toEqual([INLINE.src, "logo.png"]);
    });
    fireEvent.click(screen.getByRole("menuitem", { name: "Save as…" }));
    expect(click).toHaveBeenCalledTimes(1);
  });

  it("copies the picture and says so", async () => {
    const write = vi.fn(async (items: { items: Record<string, Promise<Blob>> }[]) => {
      expect((await items[0].items["image/png"]).type).toBe("image/png");
    });
    vi.stubGlobal("ClipboardItem", class {
      constructor(readonly items: Record<string, Promise<Blob>>) {}
    });
    Object.defineProperty(navigator, "clipboard", { value: { write }, configurable: true });
    renderMenu({ image: INLINE });
    const copy = await screen.findByRole("menuitem", { name: "Copy image" });
    const png = vi.fn(async () => new Response(new Uint8Array([137, 80, 78, 71]), { headers: { "content-type": "image/png" } }));
    vi.stubGlobal("fetch", png);
    fireEvent.click(copy);
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith("Image copied"));
    expect(write).toHaveBeenCalledTimes(1);
    expect(png).toHaveBeenCalledWith(INLINE.src);
  });

  it("opens the picture in the preview", async () => {
    const onPreview = vi.fn();
    renderMenu({ image: INLINE, onPreview });
    fireEvent.click(await screen.findByRole("menuitem", { name: "Open in preview" }));
    expect(onPreview).toHaveBeenCalledTimes(1);
  });
});

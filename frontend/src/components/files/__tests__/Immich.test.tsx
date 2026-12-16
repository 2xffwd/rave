import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAuthStore } from "@/stores/useAuthStore";
import { useComposeStore } from "@/stores/useComposeStore";
import { immichAsset, requests, stubFilesServer } from "@/test/filesServer";
import { AttachFromFilesDialog } from "../AttachFromFilesDialog";
import { FilesSidebar } from "../FilesSidebar";
import { ImmichView } from "../ImmichView";
import { SaveToFilesDialog } from "../SaveToFilesDialog";
import { ImmichCard } from "@/components/settings/accounts/ImmichCard";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn(), loading: vi.fn(() => "t"), dismiss: vi.fn() } }));

const attachShared = vi.fn(async (files: File[]) => void files);
vi.mock("@/hooks/useShareLaunch", () => ({ attachSharedFiles: (files: File[]) => attachShared(files) }));

function renderQ(ui: ReactElement) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(<QueryClientProvider client={client}>{ui}</QueryClientProvider>);
}

const BEACH = "c4e997f9-d8df-49de-996f-28e9e108c41e";
const CLIP = "d0c9946f-49e1-4a25-aac9-f96b687c068d";
const ASSETS = [
  immichAsset({ id: BEACH, filename: "beach.jpg" }),
  immichAsset({ id: CLIP, filename: "clip.mp4", media: "video", content_type: "video/mp4", file_type: "other", size: 90 * 1024 * 1024 }),
];
const ALBUMS = [{ id: "1d5591ba-d99e-4ba9-ab46-eb1ae474cc84", name: "Summer trip", count: 3, cover: BEACH, shared: false, start: null, end: 1765000000, updated: 1765000000 }];

beforeEach(() => {
  useAuthStore.setState({ accounts: [{ id: "a1", email: "alice@example.com", imapHost: "imap", smtpHost: "smtp" }], activeAccountId: "a1" });
  useComposeStore.setState({ isOpen: false });
  attachShared.mockClear();
});
afterEach(() => vi.unstubAllGlobals());

describe("Immich in Files", () => {
  it("shows the place in the sidebar only once a server is connected", async () => {
    stubFilesServer({ immich: { assets: ASSETS } });
    const onPlace = vi.fn();
    renderQ(<FilesSidebar place={{ kind: "folder", id: null }} openPath={[]} onPlace={onPlace} />);
    fireEvent.click(await screen.findByRole("button", { name: "Immich" }));
    expect(onPlace).toHaveBeenCalledWith({ kind: "immich" });
  });

  it("has no place without a connected server", async () => {
    const { fetchMock } = stubFilesServer({ capabilities: ["files", "immich"] });
    renderQ(<FilesSidebar place={{ kind: "folder", id: null }} openPath={[]} onPlace={vi.fn()} />);
    await waitFor(() => expect(requests(fetchMock, "GET", "/files/sources/immich/account").length).toBe(1));
    expect(screen.queryByRole("button", { name: "Immich" })).toBeNull();
  });

  it("lists the timeline with thumbnails through Rave, and albums", async () => {
    const { fetchMock } = stubFilesServer({ immich: { assets: ASSETS, albums: ALBUMS } });
    renderQ(<ImmichView isMobile={false} query="" />);
    const tiles = await screen.findAllByTestId("place-tile");
    expect(tiles.map((t) => t.getAttribute("title"))).toEqual(["beach.jpg", "clip.mp4"]);
    await waitFor(() => expect(screen.getAllByTestId("file-thumb").length).toBeGreaterThan(0));
    const src = screen.getAllByTestId("file-thumb")[0].getAttribute("data-src");
    expect(src).toContain(`/files/sources/immich/assets/${BEACH}/thumb?size=thumbnail&v=th1`);
    fireEvent.click(screen.getByRole("button", { name: "Albums" }));
    fireEvent.click(await screen.findByRole("button", { name: "Summer trip" }));
    await waitFor(() => expect(requests(fetchMock, "GET", "/files/sources/immich/assets").some((r) => r.url.includes("album=1d5591ba"))).toBe(true));
  });

  it("searches with the Files search box and says how", async () => {
    const { fetchMock } = stubFilesServer({ immich: { assets: ASSETS } });
    renderQ(<ImmichView isMobile={false} query="beach" />);
    expect(await screen.findByText("Smart search")).toBeTruthy();
    expect(requests(fetchMock, "GET", "/files/sources/immich/assets")[0].url).toContain("q=beach");
  });

  it("puts a photo on a new mail, and on the open draft", async () => {
    const { fetchMock } = stubFilesServer({ immich: { assets: ASSETS } });
    renderQ(<ImmichView isMobile={false} query="" />);
    const tile = (await screen.findAllByTestId("place-tile"))[0];
    fireEvent.pointerDown(within(tile).getByRole("button", { name: "Actions for beach.jpg" }), { button: 0, ctrlKey: false });
    fireEvent.click(await screen.findByRole("menuitem", { name: "Send by mail" }));
    await waitFor(() => expect(attachShared).toHaveBeenCalledTimes(1));
    expect(attachShared.mock.calls[0][0][0].name).toBe("beach.jpg");
    expect(useComposeStore.getState().isOpen).toBe(true);
    expect(requests(fetchMock, "GET", `/files/sources/immich/assets/${BEACH}/original`)).toHaveLength(1);
    // With the draft open, "Attach to the open draft" is offered too.
    fireEvent.pointerDown(within(tile).getByRole("button", { name: "Actions for beach.jpg" }), { button: 0, ctrlKey: false });
    expect(await screen.findByRole("menuitem", { name: "Attach to the open draft" })).toBeTruthy();
    // A video over the attachment limit cannot go on a mail.
    const clip = screen.getAllByTestId("place-tile")[1];
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    fireEvent.pointerDown(within(clip).getByRole("button", { name: "Actions for clip.mp4" }), { button: 0, ctrlKey: false });
    await screen.findByRole("menuitem", { name: "Save to Files" });
    expect(screen.queryByRole("menuitem", { name: "Send by mail" })).toBeNull();
  });

  it("is browse only with a key that cannot download", async () => {
    stubFilesServer({ immich: { assets: ASSETS, account: { can_download: false, can_albums: false } } });
    renderQ(<ImmichView isMobile={false} query="" />);
    expect(await screen.findByText(/Browse only/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Albums" })).toBeNull();
    const tile = (await screen.findAllByTestId("place-tile"))[0];
    fireEvent.pointerDown(within(tile).getByRole("button", { name: "Actions for beach.jpg" }), { button: 0, ctrlKey: false });
    await screen.findByRole("menuitem", { name: "Preview" });
    expect(screen.queryByRole("menuitem", { name: "Save to Files" })).toBeNull();
  });

  it("saves a copy (also edited) to Saved from Immich", async () => {
    const { fetchMock } = stubFilesServer({ immich: { assets: ASSETS } });
    const done = vi.fn();
    renderQ(<SaveToFilesDialog immich={{ assetId: BEACH, filename: "beach.jpg", imageOps: [{ op: "rotate_left" }], done }} onClose={vi.fn()} />);
    expect(await screen.findByText(/The photo in Immich is not changed/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Save to Saved from Immich" }));
    await waitFor(() => expect(done).toHaveBeenCalledWith(true));
    const [req] = requests(fetchMock, "POST", "/files/sources/immich/save");
    expect(req.body).toEqual({ asset_id: BEACH, image_ops: [{ op: "rotate_left" }] });
  });

  it("offers an Immich tab in Attach from Files", async () => {
    stubFilesServer({ immich: { assets: ASSETS } });
    const onAttachImmich = vi.fn();
    renderQ(<AttachFromFilesDialog onAttach={vi.fn()} onAttachImmich={onAttachImmich} onClose={vi.fn()} />);
    fireEvent.click(await screen.findByRole("tab", { name: "Immich" }));
    fireEvent.click(await screen.findByRole("button", { name: "beach.jpg" }));
    expect((screen.getByRole("button", { name: "clip.mp4" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByTestId("attach-from-files-confirm"));
    expect(onAttachImmich.mock.calls[0][0].map((a: { id: string }) => a.id)).toEqual([BEACH]);
  });

  it("shows the key's permissions on the account card, and warns about a broad key", async () => {
    stubFilesServer({ immich: { assets: [] } });
    renderQ(
      <ImmichCard
        open
        onToggle={vi.fn()}
        account={{ host: "https://photos.example.com", key_name: "Rave", permissions: ["all"], can_download: true, can_albums: true, broad: true, version: "3.4.2", smart_search: true, connected_at: 1765000000 }}
      />,
    );
    expect(screen.getByText("https://photos.example.com · Immich 3.4.2")).toBeTruthy();
    expect(screen.getByText(/This key may do everything in Immich/)).toBeTruthy();
    expect(screen.queryByTestId("immich-problem")).toBeNull();
  });

  it("says on the account card when Immich no longer accepts the key", () => {
    stubFilesServer({ immich: { assets: [] } });
    renderQ(
      <ImmichCard
        open
        onToggle={vi.fn()}
        problem="key_rejected"
        account={{ host: "https://photos.example.com", key_name: "Rave", permissions: ["asset.read", "asset.view"], can_download: false, can_albums: false, broad: false, version: "3.4.2", smart_search: false, connected_at: 1765000000 }}
      />,
    );
    expect(screen.getByRole("alert").textContent).toMatch(/no longer accepts this API key/);
    expect(screen.getByText("Needs attention")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Change key" })).toBeTruthy();
  });

  it("sends the user to Settings when the saved connection cannot be used", async () => {
    const { fetchMock } = stubFilesServer({ immich: { assets: ASSETS, problem: "address_refused" } });
    renderQ(<ImmichView isMobile={false} query="" />);
    expect((await screen.findByRole("alert")).textContent).toMatch(/Settings → Accounts/);
    expect(requests(fetchMock, "GET", "/files/sources/immich/assets")).toHaveLength(0);
  });
});

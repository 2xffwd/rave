import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { RoomView } from "../RoomView";
import { json } from "@/test/chatServer";
import { entry, immichAsset, stubFilesServer } from "@/test/filesServer";
import { fakeViewport, resetViewport } from "@/test/viewport";
import { refreshLayout } from "@/lib/layout";
import { clearChatDrafts } from "@/lib/chatDrafts";
import type { ChatMessage, ChatRoom } from "@/types/chat";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

const T0 = new Date(2026, 5, 1, 12, 0).getTime();
const ROOM: ChatRoom = {
  id: "!team:chat.example.com",
  name: "Team",
  network: null,
  is_group: true,
  direct: false,
  unread: 0,
  notifications: 0,
  ts: T0,
  last: null,
  avatar: null,
};
const enc = encodeURIComponent(ROOM.id);
const msg = (n: number, over: Partial<ChatMessage> = {}): ChatMessage => ({
  event_id: `$e${n}`,
  sender: "@bob:chat.example.com",
  sender_name: "Bob",
  own: false,
  ts: T0 + n * 60_000,
  body: `message ${n}`,
  formatted: null,
  kind: "message",
  msgtype: "m.text",
  ...over,
});

const ITEMS = [
  entry({ id: 1, name: "report.pdf", mime: "application/pdf", file_type: "pdf" }),
  entry({ id: 2, name: "notes.txt", mime: "text/plain" }),
  entry({ id: 3, name: "movie.mkv", mime: "video/x-matroska", size: 900 * 1024 * 1024 }),
];
const BEACH = immichAsset({ id: "c4e997f9-d8df-49de-996f-28e9e108c41e", filename: "IMG_2001.HEIC", content_type: "image/heic", size: 4_000_000 });
const CLIP = immichAsset({ id: "d0c9946f-49e1-4a25-aac9-f96b687c068d", filename: "clip.mp4", content_type: "video/mp4", media: "video", file_type: "videos" });

/**
 * The room over a Files server (and Immich when given): chat routes here,
 * the rest to the Files stub. Files sent to the room are collected.
 */
function setup({
  messages = [msg(1)],
  room = ROOM,
  capabilities = ["files"],
  immich,
}: {
  messages?: ChatMessage[];
  room?: ChatRoom;
  capabilities?: string[];
  immich?: NonNullable<Parameters<typeof stubFilesServer>[0]>["immich"];
} = {}) {
  const { fetchMock: filesFetch } = stubFilesServer({ items: ITEMS, capabilities, immich });
  const sent: FormData[] = [];
  const chat: Record<string, (body: unknown) => Response> = {
    [`GET /chat/rooms/${enc}/timeline?back=50`]: () => json(200, { messages, utd: 0, prev_available: false }),
    [`POST /chat/rooms/${enc}/read`]: () => json(200, { status: "ok" }),
    [`POST /chat/rooms/${enc}/attachments`]: (body) => {
      sent.push(body as FormData);
      return json(200, { status: "sent" });
    },
    [`POST /chat/rooms/${enc}/messages`]: () => json(200, { status: "queued" }),
    "POST /chat/viewing": () => json(200, { status: "ok" }),
  };
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input).replace(/^.*\/api/, "");
    const handler = chat[`${init?.method ?? "GET"} ${path}`];
    if (handler) return handler(init?.body instanceof FormData ? init.body : init?.body ? JSON.parse(String(init.body)) : undefined);
    return filesFetch(input, init);
  });
  vi.stubGlobal("fetch", fetchMock);
  render(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <RoomView room={room} />
    </QueryClientProvider>,
  );
  return { sent, fetchMock };
}

const fetched = (fetchMock: ReturnType<typeof vi.fn>, re: RegExp) => fetchMock.mock.calls.map(([u]) => String(u)).filter((u) => re.test(u));

afterEach(() => {
  clearChatDrafts();
  localStorage.removeItem("rave.chat.openThreads");
  vi.unstubAllGlobals();
  resetViewport();
  refreshLayout();
});

describe("chat composer: files from Files and Immich", () => {
  it("offers only the computer without Files or Immich", async () => {
    setup({ capabilities: [] });
    await screen.findByText("message 1");
    fireEvent.click(screen.getByTestId("chat-add"));
    const sheet = screen.getByTestId("chat-add-sheet");
    expect(within(sheet).getByTestId("chat-add-file")).toBeTruthy();
    expect(within(sheet).queryByTestId("chat-add-from-files")).toBeNull();
    expect(within(sheet).queryByTestId("chat-add-from-immich")).toBeNull();
  });

  it("offers Files when it is on, and Immich only with an account that may download", async () => {
    setup({ immich: { assets: [], account: { can_download: false } } });
    await screen.findByText("message 1");
    fireEvent.click(screen.getByTestId("chat-add"));
    expect(await screen.findByTestId("chat-add-from-files")).toBeTruthy();
    // The account is loaded, but its key may not download.
    await waitFor(() => expect(screen.getByTestId("chat-add-from-files").textContent).toBe("From Files"));
    expect(screen.queryByTestId("chat-add-from-immich")).toBeNull();
  });

  it("lists Immich in the phone's sheet once an account is connected", async () => {
    fakeViewport(390, 800);
    setup({ immich: { assets: [BEACH] } });
    await screen.findByText("message 1");
    fireEvent.click(screen.getByTestId("chat-add"));
    const sheet = await screen.findByRole("dialog", { name: "Add" });
    expect(sheet.getAttribute("aria-modal")).toBe("true");
    expect(await within(sheet).findByTestId("chat-add-from-immich")).toBeTruthy();
    expect(within(sheet).getByTestId("chat-add-from-files")).toBeTruthy();
    // Picking a place closes the sheet and opens the picker on that tab.
    fireEvent.click(within(sheet).getByTestId("chat-add-from-immich"));
    expect(screen.queryByTestId("chat-add-sheet")).toBeNull();
    expect(await within(await screen.findByTestId("attach-from-files")).findByTestId("immich-picker")).toBeTruthy();
  });

  it("sends a file from Files the way a file from the computer goes, any type, several at once", async () => {
    const { sent, fetchMock } = setup();
    await screen.findByText("message 1");
    fireEvent.click(screen.getByTestId("chat-add"));
    fireEvent.click(screen.getByTestId("chat-add-from-files"));
    expect(screen.queryByTestId("chat-add-sheet")).toBeNull();
    const dialog = await screen.findByTestId("attach-from-files");
    // Over the chat limit: shown, not pickable.
    const big = (await within(dialog).findByText("movie.mkv")).closest("label") as HTMLElement;
    expect((within(big).getByRole("checkbox") as HTMLInputElement).disabled).toBe(true);
    expect(big.textContent).toContain("too large");
    fireEvent.click(within((within(dialog).getByText("report.pdf").closest("label") as HTMLElement)).getByRole("checkbox"));
    fireEvent.click(within((within(dialog).getByText("notes.txt").closest("label") as HTMLElement)).getByRole("checkbox"));
    fireEvent.click(within(dialog).getByTestId("attach-from-files-confirm"));
    // Fetched, then staged in the composer like picked files: nothing sent yet.
    await waitFor(() => expect(screen.getByTestId("chat-staged").textContent).toContain("notes.txt"));
    expect(screen.getByTestId("chat-staged").textContent).toContain("report.pdf");
    expect(fetched(fetchMock, /\/files\/[12]\/content$/)).toHaveLength(2);
    expect(sent).toHaveLength(0);
    fireEvent.click(screen.getByTestId("chat-send"));
    await waitFor(() => expect(sent).toHaveLength(2));
    const files = sent.map((f) => f.get("file") as File);
    expect(files.map((f) => f.name).sort()).toEqual(["notes.txt", "report.pdf"]);
    expect(files.find((f) => f.name === "report.pdf")?.type).toBe("application/pdf");
  });

  it("refuses a file from Files the room's network does not take, as for one from the computer", async () => {
    const { toast } = await import("sonner");
    const room: ChatRoom = { ...ROOM, features: { file: { "m.file": { mime_types: { "application/pdf": 2 } } } } };
    const { sent } = setup({ room });
    await screen.findByText("message 1");
    fireEvent.click(screen.getByTestId("chat-add"));
    fireEvent.click(screen.getByTestId("chat-add-from-files"));
    const dialog = await screen.findByTestId("attach-from-files");
    fireEvent.click(within((await within(dialog).findByText("notes.txt")).closest("label") as HTMLElement).getByRole("checkbox"));
    fireEvent.click(within(dialog).getByTestId("attach-from-files-confirm"));
    await waitFor(() => expect(toast.error).toHaveBeenCalledWith("This chat does not take files like notes.txt"));
    expect(screen.queryByTestId("chat-staged")).toBeNull();
    expect(sent).toHaveLength(0);
  });

  it("sends an Immich photo as its preview, never the original, and offers no videos", async () => {
    const { sent, fetchMock } = setup({ immich: { assets: [BEACH, CLIP] } });
    await screen.findByText("message 1");
    fireEvent.click(screen.getByTestId("chat-add"));
    fireEvent.click(await screen.findByTestId("chat-add-from-immich"));
    const dialog = await screen.findByTestId("attach-from-files");
    expect(within(dialog).getByTestId("immich-chat-hint").textContent).toContain("Videos can't be sent from here");
    expect(((await within(dialog).findByRole("button", { name: "clip.mp4" })) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(within(dialog).getByRole("button", { name: "IMG_2001.HEIC" }));
    fireEvent.click(within(dialog).getByTestId("attach-from-files-confirm"));
    await waitFor(() => expect(screen.getByTestId("chat-staged").textContent).toContain("IMG_2001.jpg"));
    fireEvent.click(screen.getByTestId("chat-send"));
    await waitFor(() => expect(sent).toHaveLength(1));
    const file = sent[0].get("file") as File;
    expect(file.name).toBe("IMG_2001.jpg");
    expect(file.type).toBe("image/jpeg");
    expect(fetched(fetchMock, new RegExp(`/assets/${BEACH.id}/thumb\\?size=preview`)).length).toBeGreaterThan(0);
    expect(fetched(fetchMock, /\/original/)).toHaveLength(0);
  });

  it("sends into the open thread from the thread's composer", async () => {
    const { sent } = setup({ messages: [msg(1), msg(2, { body: "in the thread", thread_root: "$e1" })] });
    await screen.findByText("message 1");
    fireEvent.click(screen.getByTestId("chat-thread-summary"));
    const panel = screen.getByTestId("chat-thread");
    fireEvent.click(within(panel).getByTestId("chat-add"));
    fireEvent.click(within(panel).getByTestId("chat-add-from-files"));
    const dialog = await screen.findByTestId("attach-from-files");
    fireEvent.click(within((await within(dialog).findByText("report.pdf")).closest("label") as HTMLElement).getByRole("checkbox"));
    fireEvent.click(within(dialog).getByTestId("attach-from-files-confirm"));
    await waitFor(() => expect(within(panel).getByTestId("chat-staged").textContent).toContain("report.pdf"));
    // Not staged in the room's composer.
    expect(within(screen.getByTestId("chat-composer")).queryByTestId("chat-staged")).toBeNull();
    fireEvent.click(within(panel).getByTestId("chat-send"));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect((sent[0].get("file") as File).name).toBe("report.pdf");
    expect(sent[0].get("thread")).toBe("$e1");
  });
});

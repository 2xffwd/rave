
import { expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { RoomView } from "../RoomView";
import { applyChatEvent } from "@/hooks/useChat";
import { callsTo, json, stubChatServer } from "@/test/chatServer";
import type { ChatMessage, ChatRoom } from "@/types/chat";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

const T0 = new Date(2026, 5, 1, 12, 0).getTime();
const ROOM: ChatRoom = {
  id: "!family:chat.example.com",
  name: "Family",
  network: "whatsapp",
  is_group: true,
  direct: false,
  unread: 1,
  notifications: 1,
  ts: T0,
  last: null,
  avatar: null,
};
const msg = (n: number, over: Partial<ChatMessage>): ChatMessage => ({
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

const enc = encodeURIComponent(ROOM.id);

function setup(messages: ChatMessage[], older: ChatMessage[] = [], room: ChatRoom = ROOM, chatLayout?: string) {
  const timeline = [...messages];
  const fetchMock = stubChatServer({
    ...(chatLayout ? { "GET /settings/display": () => json(200, { chat_layout: chatLayout }) } : {}),
    [`GET /chat/rooms/${enc}/timeline?back=50`]: () => json(200, { messages: timeline, utd: 0, prev_available: older.length > 0 }),
    [`GET /chat/rooms/${enc}/timeline?back=100`]: () => json(200, { messages: [...older, ...timeline], utd: 0, prev_available: false }),
    [`POST /chat/rooms/${enc}/messages`]: (body) => {
      timeline.push(msg(99, { own: true, sender: "@alice:chat.example.com", sender_name: "Alice", body: (body as { body: string }).body }));
      return json(200, { status: "queued" });
    },
    [`POST /chat/rooms/${enc}/read`]: () => json(200, { status: "ok" }),
    "POST /chat/viewing": () => json(200, { status: "ok" }),
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <RoomView room={room} />
    </QueryClientProvider>,
  );
  return { fetchMock, client, timeline };
}

afterEach(() => vi.unstubAllGlobals());

describe("RoomView", () => {
  it("a sender's menu (right-click on their name) offers Link to contact…", async () => {
    const { fetchMock } = setup([msg(1, {})]);
    await screen.findByText("message 1");
    const sender = screen.getAllByTestId("chat-sender").find((b) => b.textContent === "Bob") as HTMLElement;
    fireEvent.contextMenu(sender, { clientX: 10, clientY: 10 });
    const menu = await screen.findByRole("menu");
    await within(menu).findByRole("menuitem", { name: "Link to contact…" });
    expect(callsTo(fetchMock, "GET", "/chat/links")).toHaveLength(1);
  });

  it("shows a message someone else deleted that the user keeps, greyed and marked, without actions", async () => {
    setup([
      msg(1, { body: "see you at eight", deleted: { kind: "deleted", at: T0 + 120_000 }, redactable: false }),
      msg(2, { body: "gone soon", deleted: { kind: "disappeared", at: T0 + 180_000 } }),
      msg(3, {}),
    ]);
    await screen.findByText("see you at eight");
    const kept = screen.getAllByTestId("chat-kept");
    expect(kept).toHaveLength(2);
    expect(kept[0].className).toContain("opacity-60");
    const labels = screen.getAllByTestId("chat-kept-deleted");
    expect(labels.map((l) => l.dataset.kind)).toEqual(["deleted", "disappeared"]);
    expect(labels[0].textContent).toMatch(/Deleted by the sender/);
    expect(labels[1].textContent).toMatch(/Disappeared/);
    // No actions on a kept message (nothing to answer or react to any more).
    const row = screen.getByText("see you at eight").closest("[data-event-id]") as HTMLElement;
    expect(within(row).queryByRole("toolbar")).toBeNull();
    const live = screen.getByText("message 3").closest("[data-event-id]") as HTMLElement;
    expect(live.dataset.eventId).toBe("$e3");
  });

  it("shows own messages right, others left with the sender's name, and marks read", async () => {
    const { fetchMock } = setup([
      msg(1, { sender_avatar: "/chat/avatar?account=main&mxc=mxc%3A%2F%2Fexample.com%2Fbob" }),
      msg(2, { sender_avatar: "/chat/avatar?account=main&mxc=mxc%3A%2F%2Fexample.com%2Fbob" }),
      msg(3, { own: true, sender: "@alice:chat.example.com", sender_name: "Alice", body: "on my way" }),
      msg(4, { body: null, kind: "utd:unknown" }),
    ]);
    await screen.findByText("message 1");
    const rows = screen.getAllByTestId("chat-message");
    expect(rows.map((r) => r.dataset.own)).toEqual(["false", "false", "true", "false"]);
    expect(rows[2].className).toContain("items-end");
    expect(rows[0].className).toContain("items-start");
    // The sender's name once per run of messages from them.
    expect(screen.getAllByText("Bob")).toHaveLength(2);
    expect(screen.queryByText("Alice")).toBeNull();
    // And their picture once per run (the letter where it has none).
    const avatars = screen.getAllByTestId("chat-sender-avatar");
    expect(avatars).toHaveLength(2);
    expect((avatars[0].querySelector("img") as HTMLImageElement).src).toContain("mxc%3A%2F%2Fexample.com%2Fbob&size=96");
    expect(avatars[1].querySelector("img")).toBeNull();
    expect(screen.getByText("This message could not be decrypted")).toBeTruthy();
    await waitFor(() => expect(callsTo(fetchMock, "POST", `/chat/rooms/${enc}/read`)).toHaveLength(1));
    expect(JSON.parse(String(callsTo(fetchMock, "POST", `/chat/rooms/${enc}/read`)[0][1]?.body))).toEqual({ event_id: "$e4" });
  });

  it("shows the bridge's link previews as cards and leaves out the text of a picture-only unfurl", async () => {
    setup([
      msg(1, {
        body: "https://example.com/a\n\n> 400x216px image",
        formatted: '<a href="https://example.com/a">https://example.com/a</a><br><blockquote>400x216px image<br></blockquote>',
      }),
      msg(2, {
        body: "look https://example.com/b",
        link_previews: [
          { index: 0, url: "https://example.com/b", title: "A page", description: "About it", site: "Example", image: { width: 400, height: 200, mimetype: "image/gif" } },
          { index: 1, url: "javascript:alert(1)", title: "x", description: null, site: null, image: null },
        ],
        previews_event: "$edit2",
      }),
      msg(3, {
        body: "https://evil.example/login",
        link_previews: [{ index: 0, url: "https://evil.example/login", title: "Confirm your account", description: null, site: "bank.example", image: null }],
      }),
    ]);
    await screen.findByText("A page");
    expect(screen.queryByText(/400x216px image/)).toBeNull();
    expect(screen.getAllByText("https://example.com/a").length).toBeGreaterThan(0);
    // Only http(s) links get a card (the server drops others too).
    const cards = screen.getAllByTestId("chat-link-preview");
    expect(cards).toHaveLength(2);
    const card = cards[0] as HTMLAnchorElement;
    expect(card.href).toBe("https://example.com/b");
    expect(card.rel).toBe("noopener noreferrer");
    expect(card.target).toBe("_blank");
    const img = within(card).getByTestId("chat-link-preview-image") as HTMLImageElement;
    expect(img.src).toContain(`/chat/rooms/${enc}/media/${encodeURIComponent("$edit2")}?preview=0`);
    expect(img.getAttribute("loading")).toBe("lazy");
    expect(within(card).getByTestId("chat-link-preview-host").textContent).toBe("example.com");
    expect(within(card).getByText("· Example")).toBeTruthy();
    // The site name is the sender's word: the address the card opens is always shown.
    expect(within(cards[1]).getByTestId("chat-link-preview-host").textContent).toBe("evil.example");
    // A site name that reads as another address is left out.
    expect(within(cards[1]).queryByText(/bank\.example/)).toBeNull();
  });

  it("shows a message still being sent (no event id yet) as a message, not in the editor", async () => {
    setup([msg(1, {}), msg(2, { event_id: null as unknown as string, own: true, sender: "@alice:chat.example.com", body: "on its way" })]);
    expect(await screen.findByText("on its way")).toBeTruthy();
    expect(screen.queryByTestId("chat-inline-editor")).toBeNull();
  });

  it("renders formatted messages sanitized, plain ones with their line breaks", async () => {
    setup([
      msg(1, { body: "x", formatted: '<pre><code>let a = 1;</code></pre><img src=x onerror="alert(1)"><script>alert(2)</script>' }),
      msg(2, { body: "line one\nline two" }),
    ]);
    const html = await screen.findByTestId("chat-html");
    expect(html.querySelector("pre code")?.textContent).toBe("let a = 1;");
    expect(html.querySelector("img, script")).toBeNull();
    expect(screen.getByText(/line one/).textContent).toBe("line one\nline two");
  });

  it("sends with Enter, not with Shift+Enter, and shows the message", async () => {
    const { fetchMock } = setup([msg(1, {})]);
    await screen.findByText("message 1");
    const box = screen.getByLabelText("Write a message");
    fireEvent.change(box, { target: { value: "hello\nthere" } });
    fireEvent.keyDown(box, { key: "Enter", shiftKey: true });
    expect(callsTo(fetchMock, "POST", `/chat/rooms/${enc}/messages`)).toHaveLength(0);

    fireEvent.keyDown(box, { key: "Enter" });
    await waitFor(() => expect(callsTo(fetchMock, "POST", `/chat/rooms/${enc}/messages`)).toHaveLength(1));
    expect(JSON.parse(String(callsTo(fetchMock, "POST", `/chat/rooms/${enc}/messages`)[0][1]?.body))).toEqual({
      body: "hello\nthere",
      formatted: null,
      plain: true,
      mentions: [],
      reply_to: null,
      thread: null,
    });
    expect((box as HTMLTextAreaElement).value).toBe("");
    // Pending until the timeline has it, then the real message (refetched after sending).
    await waitFor(() => expect(screen.queryByTestId("chat-pending")).toBeNull());
    const own = screen.getAllByTestId("chat-message").filter((r) => r.dataset.own === "true");
    expect(own).toHaveLength(1);
    expect(own[0].textContent).toContain("hello");
  });

  it("does not bring a sent message back as pending after it is edited", async () => {
    const { client, timeline } = setup([msg(1, {})]);
    await screen.findByText("message 1");
    const box = screen.getByLabelText("Write a message");
    fireEvent.change(box, { target: { value: "first draft" } });
    fireEvent.keyDown(box, { key: "Enter" });
    await waitFor(() => expect(screen.queryByTestId("chat-pending")).toBeNull());
    // The edit replaces the body in the timeline.
    timeline[timeline.length - 1] = { ...timeline[timeline.length - 1], body: "second draft" };
    await act(() => client.invalidateQueries());
    await screen.findByText("second draft");
    expect(screen.queryByTestId("chat-pending")).toBeNull();
    expect(screen.queryByText("first draft")).toBeNull();
  });

  it("loads older messages and follows live messages from the WebSocket", async () => {
    const { client, timeline } = setup([msg(5, {})], [msg(1, { body: "the very first" })]);
    await screen.findByText("message 5");
    fireEvent.click(screen.getByRole("button", { name: "Load older messages" }));
    await screen.findByText("the very first");
    expect(screen.getByText("Start of the conversation")).toBeTruthy();

    timeline.push(msg(6, { body: "live one" }));
    act(() =>
      applyChatEvent(client, {
        type: "ChatMessage",
        data: { room: ROOM.id, room_name: "Family", sender: "@bob:chat.example.com", body: "live one", event_id: "$e6", ts: T0 + 360_000 },
      }),
    );
    // back=100 is now the query shown: the event refetches it.
    await screen.findByText("live one");
  });

  it("shows a slow room's cached page at once, marked updating, and merges the fresh page in without moving it", async () => {
    const fetchMock = stubChatServer({
      [`GET /chat/rooms/${enc}/timeline?back=50`]: () =>
        json(200, { messages: [msg(1, {}), msg(2, {}), msg(3, {})], utd: 0, prev_available: true, stale: true, as_of: T0 }),
      [`POST /chat/rooms/${enc}/read`]: () => json(200, { status: "ok" }),
      "POST /chat/viewing": () => json(200, { status: "ok" }),
    });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <RoomView room={ROOM} />
      </QueryClientProvider>,
    );
    await screen.findByText("message 1");
    expect(screen.getByTestId("chat-updating").textContent).toBe("Updating…");
    const first = screen.getByText("message 1").closest("[data-event-id]");
    const scroller = screen.getByTestId("chat-timeline");
    // The reader is up in the room, not at the newest message.
    Object.defineProperty(scroller, "scrollHeight", { configurable: true, value: 2000 });
    Object.defineProperty(scroller, "clientHeight", { configurable: true, value: 500 });
    scroller.scrollTop = 300;
    fireEvent.scroll(scroller);

    act(() =>
      applyChatEvent(client, {
        type: "ChatTimelineFresh",
        data: { room: ROOM.id, back: 50, base: T0, messages: ["$e2", msg(3, { body: "message 3 (edited)" }), msg(4, {})], utd: 0, prev_available: true },
      }),
    );
    await screen.findByText("message 4");
    expect(screen.queryByTestId("chat-updating")).toBeNull();
    expect(screen.getAllByTestId("chat-message").map((r) => r.textContent?.match(/message \d( \(edited\))?/)?.[0])).toEqual([
      "message 1",
      "message 2",
      "message 3 (edited)",
      "message 4",
    ]);
    // Kept in place: the same row above, the same scroll position, no reload.
    expect(screen.getByText("message 1").closest("[data-event-id]")).toBe(first);
    expect(scroller.scrollTop).toBe(300);
    expect(callsTo(fetchMock, "GET", `/chat/rooms/${enc}/timeline?back=50`)).toHaveLength(1);
  });

  it("shows media as a placeholder with its file name and caption, and other kinds by name", async () => {
    setup([
      msg(1, { kind: "media", msgtype: "m.image", filename: "IMG_1.jpg", body: null }),
      msg(2, { kind: "media", msgtype: "m.file", filename: "report.pdf", body: "the numbers" }),
      msg(3, { kind: "redacted", body: null, msgtype: null }),
      msg(4, { kind: "other", body: null, msgtype: null }),
    ]);
    const media = await screen.findAllByTestId("chat-media");
    expect(media.map((m) => m.dataset.msgtype)).toEqual(["m.image", "m.file"]);
    expect(media[0].textContent).toBe("Photo · IMG_1.jpg");
    expect(media[1].textContent).toBe("File: report.pdfthe numbers");
    expect(screen.getByText("Message deleted")).toBeTruthy();
    expect(screen.getByText("This kind of message is not shown in Rave yet")).toBeTruthy();
    expect(screen.queryByText("This message could not be decrypted")).toBeNull();
  });

  it.each(["bubbles", "compact"])("shows receipts only on outgoing messages in %s", async (layout) => {
    const delivery_status = { state: "read" as const, read: 1, delivered: 2, total: 2 };
    const own = { sender: "@alice:chat.example.com", own: true, delivery_status };
    setup([msg(1, { delivery_status }), msg(2, own), msg(3, own)], [], ROOM, layout);
    await waitFor(() => expect(screen.getByTestId("chat-timeline").dataset.layout).toBe(layout));
    await waitFor(() => expect(screen.getAllByTitle("Read by 1 of 2")).toHaveLength(2));
  });

  it("lays a Matrix room out compactly: all on the left, a header per run of one sender", async () => {
    setup(
      [
        msg(1, {}),
        msg(2, {}),
        msg(3, { own: true, sender: "@alice:chat.example.com", sender_name: "Alice", body: "on my way" }),
        msg(30, {}),
      ],
      [],
      { ...ROOM, network: null },
    );
    await screen.findByText("message 1");
    expect(screen.getByTestId("chat-timeline").dataset.layout).toBe("compact");
    const rows = screen.getAllByTestId("chat-message");
    expect(rows.every((r) => !r.className.includes("items-end"))).toBe(true);
    // Bob, Alice (own messages stay on the left with her name), then Bob after a pause.
    expect(screen.getAllByTestId("chat-run-header").map((h) => h.querySelector("span")?.textContent)).toEqual(["Bob", "Alice", "Bob"]);
  });

  it("shows pictures, players and file cards for media, lazily, through this server", async () => {
    const media = (msgtype: string, over: Partial<NonNullable<ChatMessage["media"]>> = {}) => ({
      msgtype,
      mimetype: null,
      size: null,
      width: null,
      height: null,
      duration: null,
      mxc: "mxc://chat.example.com/x",
      encrypted: true,
      thumbnail: null,
      ...over,
    });
    setup([
      msg(1, { kind: "media", msgtype: "m.image", filename: "IMG_1.jpg", body: "look", media: media("m.image", { mimetype: "image/jpeg", width: 1600, height: 1200, thumbnail: { mimetype: "image/jpeg", width: 800, height: 600 } }) }),
      msg(2, { kind: "media", msgtype: "m.video", filename: "clip.mp4", body: null, media: media("m.video", { mimetype: "video/mp4" }) }),
      msg(3, { kind: "media", msgtype: "m.audio", filename: "voice.ogg", body: null, media: media("m.audio", { mimetype: "audio/ogg" }) }),
      msg(4, { kind: "media", msgtype: "m.file", filename: "report.pdf", body: null, media: media("m.file", { mimetype: "application/pdf", size: 2048 }) }),
      msg(5, { kind: "media", msgtype: "m.image", filename: "logo.svg", body: null, media: media("m.image", { mimetype: "image/svg+xml" }) }),
    ]);
    const base = `/api/chat/rooms/${enc}/media/`;
    const img = (await screen.findByAltText("IMG_1.jpg")) as HTMLImageElement;
    expect(img.getAttribute("src")).toBe(`${base}%24e1?thumbnail=1`);
    expect(img.getAttribute("loading")).toBe("lazy");
    expect(screen.getByText("look")).toBeTruthy();
    const video = screen.getByTestId("chat-video") as HTMLVideoElement;
    expect(video.getAttribute("src")).toBe(`${base}%24e2`);
    expect(video.getAttribute("preload")).toBe("none");
    expect(screen.getByTestId("chat-audio").querySelector("audio")?.getAttribute("preload")).toBe("none");
    // Files and SVG pictures are downloads, never shown in the page.
    const cards = screen.getAllByTestId("chat-file");
    expect(cards.map((c) => c.getAttribute("href"))).toEqual([`${base}%24e4?download=1&name=report.pdf`, `${base}%24e5?download=1&name=logo.svg`]);
    expect(cards[0].textContent).toContain("report.pdf");
    expect(cards[0].textContent).toContain("2.0 kB");
    // A file card dragged out of the browser is saved there (#123).
    const data = new Map<string, string>();
    fireEvent.dragStart(cards[0], { dataTransfer: { effectAllowed: "uninitialized", setData: (k: string, v: string) => void data.set(k, v), getData: () => "" } });
    expect(data.get("DownloadURL")).toBe(`application/pdf:report.pdf:${window.location.origin}${base}%24e4?download=1&name=report.pdf`);

    // A click opens the picture itself, large.
    fireEvent.click(screen.getByRole("button", { name: "Open IMG_1.jpg" }));
    const box = await screen.findByTestId("chat-lightbox");
    expect(box.querySelector("img")?.getAttribute("src")).toBe(`${base}%24e1`);
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(screen.queryByTestId("chat-lightbox")).toBeNull());
  });

  it("sends picked and pasted files, one request each, and refuses what the network does not take", async () => {
    const { toast } = await import("sonner");
    const room: ChatRoom = { ...ROOM, features: { file: { "m.image": { mime_types: { "image/jpeg": 2 }, max_size: 1000 }, "m.file": { mime_types: { "*/*": 2 } } } } };
    const sent: FormData[] = [];
    const fetchMock = stubChatServer({
      [`GET /chat/rooms/${enc}/timeline?back=50`]: () => json(200, { messages: [msg(1, {})], utd: 0, prev_available: false }),
      [`POST /chat/rooms/${enc}/read`]: () => json(200, { status: "ok" }),
      [`POST /chat/rooms/${enc}/attachments`]: (body) => {
        sent.push(body as FormData);
        const f = (body as FormData).get("file") as File;
        return f.name === "big.txt"
          ? json(413, { error: { code: "CHAT_FILE_TOO_LARGE", message: "too large", status: 413 } })
          : json(200, { status: "sent" });
      },
    });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <RoomView room={room} />
      </QueryClientProvider>,
    );
    await screen.findByText("message 1");
    // "+" → Upload a file.
    fireEvent.click(screen.getByTestId("chat-add"));
    expect(screen.getByTestId("chat-add-sheet").textContent).toContain("Photos & videos");
    expect(screen.getByTestId("chat-camera-input").getAttribute("capture")).toBe("environment");
    expect(screen.getByTestId("chat-camera-input").getAttribute("accept")).toBe("image/*");
    const input = screen.getByTestId("chat-file-input");
    const ok = new File(["hello"], "notes.txt", { type: "text/plain" });
    const webp = new File(["x"], "pic.webp", { type: "image/webp" });
    const huge = new File([new Uint8Array(2000)], "big.jpg", { type: "image/jpeg" });
    fireEvent.change(input, { target: { files: [ok, webp, huge] } });
    // Refused before anything goes up; the rest waits in the composer until sent.
    expect(toast.error).toHaveBeenCalledWith("This chat does not take files like pic.webp");
    expect(toast.error).toHaveBeenCalledWith(expect.stringContaining("big.jpg is too large for this chat"));
    expect(screen.queryByTestId("chat-add-sheet")).toBeNull();
    expect(screen.getByTestId("chat-staged").textContent).toContain("notes.txt");
    expect(sent).toHaveLength(0);
    fireEvent.click(screen.getByTestId("chat-send"));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect((sent[0].get("file") as File).name).toBe("notes.txt");
    expect(screen.queryByTestId("chat-staged")).toBeNull();
    await waitFor(() => expect(screen.queryByTestId("chat-pending-file")).toBeNull());

    // Pasted into the composer; the server's refusal is named too.
    fireEvent.paste(screen.getByLabelText("Write a message"), { clipboardData: { files: [new File(["x"], "big.txt", { type: "text/plain" })] } });
    fireEvent.keyDown(screen.getByLabelText("Write a message"), { key: "Enter" });
    await waitFor(() => expect(sent).toHaveLength(2));
    await waitFor(() => expect(toast.error).toHaveBeenCalledWith("big.txt is too large for this chat"));
    expect(screen.getByTestId("chat-pending-file").textContent).toContain("Not sent");
    expect(callsTo(fetchMock, "POST", `/chat/rooms/${enc}/attachments`)).toHaveLength(2);
  });

  it("follows the layout chosen in Settings over the network's default", async () => {
    setup([msg(1, {})], [], ROOM, "compact");
    await screen.findByText("message 1");
    await waitFor(() => expect(screen.getByTestId("chat-timeline").dataset.layout).toBe("compact"));
  });

  it("tells the server the room is open in front while it is, and when it no longer is", async () => {
    const focus = vi.spyOn(document, "hasFocus").mockReturnValue(true);
    const { fetchMock } = setup([msg(1, {})]);
    const viewing = () => callsTo(fetchMock, "POST", "/chat/viewing").map(([, init]) => JSON.parse(String(init?.body)));
    await waitFor(() => expect(viewing()).toEqual([{ room: ROOM.id, open: true }]));
    focus.mockReturnValue(false);
    act(() => {
      window.dispatchEvent(new Event("blur"));
    });
    await waitFor(() => expect(viewing()).toEqual([{ room: ROOM.id, open: true }, { room: ROOM.id, open: false }]));
    // Still blurred: nothing more.
    act(() => {
      window.dispatchEvent(new Event("blur"));
    });
    expect(viewing()).toHaveLength(2);
    focus.mockRestore();
  });

  it("opens the chat with a mentioned person, and says when it cannot", async () => {
    const { toast } = await import("sonner");
    const { useUiStore } = await import("@/stores/useUiStore");
    const dmRoom = "!bo:chat.example.com";
    const mention = (who: string) => `Ask <a href="https://matrix.to/#/${who}">${who}</a>`;
    const fetchMock = stubChatServer({
      [`GET /chat/rooms/${enc}/timeline?back=50`]: () =>
        json(200, {
          messages: [msg(1, { body: "Ask Bo", formatted: mention("@whatsapp_bo:chat.example.com") }), msg(2, { body: "Ask Cy", formatted: mention("@cy:example.com") })],
          utd: 0,
          prev_available: false,
        }),
      [`POST /chat/rooms/${enc}/read`]: () => json(200, { status: "ok" }),
      "POST /chat/viewing": () => json(200, { status: "ok" }),
      "GET /chat/rooms": () => json(200, { rooms: [ROOM, { ...ROOM, id: dmRoom, name: "Bo", is_group: false }], invite_list: [] }),
      "POST /chat/direct": (body) => {
        const b = body as { user_id: string; create: boolean };
        if (b.user_id === "@cy:example.com") return json(422, { error: { code: "CHAT_DIRECT_UNSUPPORTED", message: "no", status: 422 } });
        // No chat yet: found only when asked to start one.
        return b.create ? json(200, { room: dmRoom, created: true, joined: true }) : json(200, { room: null, created: false, joined: false });
      },
    });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <RoomView room={ROOM} />
      </QueryClientProvider>,
    );
    const directCalls = () => callsTo(fetchMock, "POST", "/chat/direct");
    await screen.findByRole("link", { name: "@whatsapp_bo:chat.example.com" });
    // The rows settle once the layout setting loaded: click the link as it is then.
    await waitFor(() => {
      if (directCalls().length === 0) fireEvent.click(screen.getByRole("link", { name: "@whatsapp_bo:chat.example.com" }));
      expect(directCalls()).toHaveLength(1);
    });
    expect(JSON.parse(String((directCalls()[0][1] as RequestInit).body))).toEqual({ user_id: "@whatsapp_bo:chat.example.com", room: ROOM.id, create: false });
    // A new chat is started only after the user says so.
    const ask = await screen.findByRole("alertdialog", { name: "Start a chat with whatsapp_bo:chat.example.com?" });
    expectModalDialog(ask, { name: "Start a chat with whatsapp_bo:chat.example.com?", role: "alertdialog" });
    expectFocusTrapped(ask);
    await expectNoAxeViolations(ask);
    fireEvent.click(await screen.findByTestId("chat-direct-start"));
    await waitFor(() => expect(useUiStore.getState().chatRoomId).toBe(dmRoom));
    expect(JSON.parse(String((directCalls()[1][1] as RequestInit).body))).toEqual({ user_id: "@whatsapp_bo:chat.example.com", room: ROOM.id, create: true });

    fireEvent.click(screen.getByRole("link", { name: "@cy:example.com" }));
    await waitFor(() => expect(toast.error).toHaveBeenCalledWith("Rave cannot start a chat with this person"));
    expect(useUiStore.getState().chatRoomId).toBe(dmRoom);
  });

  it("opens the sender's profile from their picture: the Matrix ID to copy, the network, Send message", async () => {
    const { useUiStore } = await import("@/stores/useUiStore");
    const writeText = vi.fn(async () => {});
    Object.assign(navigator, { clipboard: { writeText } });
    const dmRoom = "!bo:chat.example.com";
    const bo = "@whatsapp_bo:chat.example.com";
    const fetchMock = stubChatServer({
      [`GET /chat/rooms/${enc}/timeline?back=50`]: () =>
        json(200, {
          messages: [msg(1, { sender: bo, sender_name: "Bo", own: false, body: "Hi" })],
          utd: 0,
          prev_available: false,
        }),
      [`GET /chat/rooms/${enc}/members/${encodeURIComponent(bo)}`]: () =>
        json(200, {
          user_id: bo,
          name: "Bo Example",
          avatar: null,
          own: false,
          bot: false,
          membership: "join",
          network: "whatsapp",
          bridge: { id: "whatsapp", name: "WhatsApp" },
          identifiers: ["tel:+46700000002"],
          server: "chat.example.com",
        }),
      "GET /chat/links": () => json(200, { links: [] }),
      [`POST /chat/rooms/${enc}/read`]: () => json(200, { status: "ok" }),
      "POST /chat/viewing": () => json(200, { status: "ok" }),
      "GET /chat/rooms": () => json(200, { rooms: [ROOM, { ...ROOM, id: dmRoom, name: "Bo", is_group: false }], invite_list: [] }),
      "POST /chat/direct": () => json(200, { room: dmRoom, created: false, joined: true }),
    });
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <RoomView room={ROOM} />
      </QueryClientProvider>,
    );
    fireEvent.click(await screen.findByRole("button", { name: "View profile of Bo" }));
    const panel = await screen.findByTestId("chat-profile");
    expect(within(panel).getByTestId("chat-profile-id").textContent).toBe(bo);
    await within(panel).findByText("Bo Example");
    expect(within(panel).getByText("+46700000002")).toBeTruthy();
    expect(within(panel).getByTestId("chat-profile-network").textContent).toContain("WhatsApp");
    // No chat opened just by looking.
    expect(callsTo(fetchMock, "POST", "/chat/direct")).toHaveLength(0);

    fireEvent.click(within(panel).getByRole("button", { name: "Copy Matrix ID" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(bo));

    fireEvent.click(within(panel).getByTestId("chat-profile-message"));
    await waitFor(() => expect(useUiStore.getState().chatRoomId).toBe(dmRoom));
    expect(JSON.parse(String((callsTo(fetchMock, "POST", "/chat/direct")[0][1] as RequestInit).body))).toEqual({ user_id: bo, room: ROOM.id, create: false });

    fireEvent.click(within(panel).getByRole("button", { name: "Close profile" }));
    expect(screen.queryByTestId("chat-profile")).toBeNull();
  });

  it("a click on the sender's name mentions them in the composer, at the cursor", async () => {
    const { fetchMock } = setup([msg(1, {})], [], ROOM, "compact");
    const field = (await screen.findByLabelText("Write a message")) as HTMLTextAreaElement;
    fireEvent.change(field, { target: { value: "Hi there" } });
    field.setSelectionRange(2, 2);
    await waitFor(() => expect(screen.getAllByRole("button", { name: "Mention Bob" }).length).toBeGreaterThan(0));
    fireEvent.click(screen.getAllByRole("button", { name: "Mention Bob" })[0]);
    await waitFor(() => expect(field.value).toBe("Hi @Bob there"));
    fireEvent.click(screen.getByTestId("chat-send"));
    await waitFor(() => expect(callsTo(fetchMock, "POST", `/chat/rooms/${enc}/messages`)).toHaveLength(1));
    const sent = JSON.parse(String((callsTo(fetchMock, "POST", `/chat/rooms/${enc}/messages`)[0][1] as RequestInit).body));
    expect(sent.mentions).toEqual(["@bob:chat.example.com"]);
    expect(sent.formatted).toContain('href="https://matrix.to/#/@bob:chat.example.com"');
  });

  it("a sender's menu copies their Matrix ID", async () => {
    const writeText = vi.fn(async () => {});
    Object.assign(navigator, { clipboard: { writeText } });
    setup([msg(1, {})]);
    await screen.findByText("message 1");
    const avatar = await screen.findByRole("button", { name: "View profile of Bob" });
    fireEvent.contextMenu(avatar, { clientX: 10, clientY: 10 });
    const menu = await screen.findByRole("menu");
    fireEvent.click(within(menu).getByRole("menuitem", { name: "Copy Matrix ID" }));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith("@bob:chat.example.com"));
  });
});


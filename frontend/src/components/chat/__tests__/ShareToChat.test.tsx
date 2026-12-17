
import { expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ShareToChat } from "../ShareToChat";
import { RoomView } from "../RoomView";
import { chatShareText, offerShare } from "@/lib/chatShare";
import { parseAppMessage } from "@/lib/nativeBridge";
import { CHAT_ON, callsTo, json, stubChatServer } from "@/test/chatServer";
import { useChatShareStore } from "@/stores/useChatShareStore";
import { useUiStore } from "@/stores/useUiStore";
import type { ChatRoom } from "@/types/chat";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn(), warning: vi.fn() } }));

const room = (id: string, name: string, ts: number, over: Partial<ChatRoom> = {}): ChatRoom => ({
  id,
  name,
  network: "whatsapp",
  is_group: false,
  direct: true,
  unread: 0,
  notifications: 0,
  ts,
  last: null,
  avatar: null,
  ...over,
});
const BOB = room("!bob:chat.example.com", "Bob", 2, { features: { file: { "m.image": { mime_types: { "image/jpeg": 2 } } } } });
const TEAM = room("!team:chat.example.com", "Team", 1, { network: null });

const wrap = (ui: React.ReactNode) => (
  <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>{ui}</QueryClientProvider>
);

afterEach(() => {
  vi.unstubAllGlobals();
  act(() => useChatShareStore.setState({ choice: null, pending: null }));
});

describe("sharing to a chat", () => {
  it("makes one text of a share's title, text and link", () => {
    expect(chatShareText("Article", "Read this", "https://example.com/a")).toBe("Article\nRead this\nhttps://example.com/a");
    expect(chatShareText("", "see https://example.com/a", "https://example.com/a")).toBe("see https://example.com/a");
    expect(chatShareText("Same", "Same thing", "")).toBe("Same thing");
  });

  it("reads the app's share flag", () => {
    const m = parseAppMessage(JSON.stringify({ type: "compose", to: "", subject: "s", body: "b", attachments: [], share: true }));
    expect(m).toMatchObject({ type: "compose", share: true });
    expect(parseAppMessage(JSON.stringify({ type: "compose", to: "a@example.com" }))).not.toHaveProperty("share");
  });

  it("opens the mail at once when chat is off", async () => {
    stubChatServer({ "GET /chat/state": () => json(200, { ...CHAT_ON, connected: false, mode: null }) });
    const toMail = vi.fn();
    await offerShare({ text: "hi", files: [] }, toMail);
    expect(toMail).toHaveBeenCalled();
    expect(useChatShareStore.getState().choice).toBeNull();
  });

  it("asks mail or chat when chat is on; New mail goes to the mail", async () => {
    stubChatServer({ "GET /chat/state": () => json(200, CHAT_ON) });
    const toMail = vi.fn();
    await offerShare({ text: "hi", files: [] }, toMail);
    expect(toMail).not.toHaveBeenCalled();
    render(wrap(<ShareToChat />));
    const dialog = await screen.findByRole("dialog", { name: "Share" });
    expectModalDialog(dialog, { name: "Share" });
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    fireEvent.click(screen.getByTestId("share-new-mail"));
    expect(toMail).toHaveBeenCalled();
    expect(useChatShareStore.getState().choice).toBeNull();
  });

  it("offers Notes beside the mail when Notes are on, and keeps the share in the Inbox", async () => {
    const { toast } = await import("sonner");
    const fetchMock = stubChatServer({
      "GET /chat/state": () => json(200, { ...CHAT_ON, connected: false, mode: null }),
      "GET /health": () => json(200, { status: "ok", capabilities: ["notebook"] }),
      "POST /notebook/inbox?name=Inbox": () => json(200, { id: "inbox0000001", title: "Inbox", body: "", etag: "e0" }),
      "POST /notebook/notes": (b) => json(201, { id: "note00000001", ...(b as object), etag: "e1" }),
    });
    const toMail = vi.fn();
    await offerShare({ text: "Article\nRead this", files: [] }, toMail, { title: "Article", text: "Read this", url: "https://example.com/a" });
    expect(toMail).not.toHaveBeenCalled();
    render(wrap(<ShareToChat />));
    const dialog = await screen.findByRole("dialog", { name: "Share" });
    expect(dialog.textContent).toContain("Send it in a new mail, or keep it in Notes.");
    expect(screen.queryByTestId("share-in-chat")).toBeNull();
    fireEvent.click(screen.getByTestId("share-to-notes"));
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith("Saved in Notes", expect.anything()));
    const [create] = callsTo(fetchMock, "POST", "/notebook/notes");
    expect(JSON.parse(String((create[1] as RequestInit).body))).toEqual({ parent_id: "inbox0000001", title: "Article", body: "Read this\n\nhttps://example.com/a" });
    expect(useChatShareStore.getState().choice).toBeNull();
  });

  it("puts the share in the chosen chat's composer, without files its network does not take", async () => {
    const { toast } = await import("sonner");
    stubChatServer({
      "GET /chat/state": () => json(200, CHAT_ON),
      "GET /chat/rooms": () => json(200, { rooms: [TEAM, BOB], invites: 0 }),
    });
    const jpg = new File(["x"], "photo.jpg", { type: "image/jpeg" });
    const pdf = new File(["x"], "doc.pdf", { type: "application/pdf" });
    await offerShare({ text: "look at this", files: [jpg, pdf] }, vi.fn());
    render(wrap(<ShareToChat />));
    fireEvent.click(screen.getByTestId("share-in-chat"));
    // Most recent first; a search narrows it.
    await screen.findByText("Bob");
    const options = screen.getAllByRole("option").map((o) => o.textContent);
    expect(options[0]).toContain("Bob");
    fireEvent.change(screen.getByLabelText("Search chats"), { target: { value: "tea" } });
    expect(screen.queryByText("Bob")).toBeNull();
    fireEvent.change(screen.getByLabelText("Search chats"), { target: { value: "" } });
    fireEvent.click(screen.getByText("Bob"));

    expect(toast.error).toHaveBeenCalledWith("This chat does not take files like doc.pdf");
    expect(useChatShareStore.getState().pending).toEqual({ roomId: BOB.id, text: "look at this", files: [jpg] });
    expect(useUiStore.getState().viewMode).toBe("chat");
    expect(useUiStore.getState().chatRoomId).toBe(BOB.id);
  });

  it("the chat opens with the shared text and files waiting to be sent", async () => {
    const enc = encodeURIComponent(BOB.id);
    stubChatServer({
      [`GET /chat/rooms/${enc}/timeline?back=50`]: () => json(200, { messages: [], utd: 0, prev_available: false }),
      "POST /chat/viewing": () => json(200, { status: "ok" }),
    });
    const jpg = new File(["x"], "photo.jpg", { type: "image/jpeg" });
    act(() => useChatShareStore.setState({ pending: { roomId: BOB.id, text: "look at this", files: [jpg] } }));
    render(wrap(<RoomView room={BOB} />));
    await waitFor(() => expect((screen.getByLabelText("Write a message") as HTMLTextAreaElement).value).toBe("look at this"));
    expect(screen.getByTestId("chat-staged").textContent).toContain("photo.jpg");
    expect(useChatShareStore.getState().pending).toBeNull();
  });
});

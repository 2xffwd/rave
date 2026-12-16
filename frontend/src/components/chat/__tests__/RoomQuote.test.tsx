import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { RoomView } from "../RoomView";
import { json, stubChatServer } from "@/test/chatServer";
import { resetViewport } from "@/test/viewport";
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

function setup(messages: ChatMessage[], room: ChatRoom = ROOM, extra: Parameters<typeof stubChatServer>[0] = {}) {
  const sent: Record<string, unknown>[] = [];
  const fetchMock = stubChatServer({
    [`GET /chat/rooms/${enc}/timeline?back=50`]: () => json(200, { messages, utd: 0, prev_available: false }),
    [`POST /chat/rooms/${enc}/messages`]: (body) => {
      sent.push(body as Record<string, unknown>);
      return json(200, { status: "queued" });
    },
    [`GET /chat/rooms/${enc}/members`]: () =>
      json(200, {
        members: [
          { user_id: "@bob:chat.example.com", name: "Bob Smith" },
          { user_id: "@carol:chat.example.com", name: "Carol" },
        ],
      }),
    [`POST /chat/rooms/${enc}/read`]: () => json(200, { status: "ok" }),
    "POST /chat/viewing": () => json(200, { status: "ok" }),
    ...extra,
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const { unmount } = render(
    <QueryClientProvider client={client}>
      <RoomView room={room} />
    </QueryClientProvider>,
  );
  return { fetchMock, sent, client, unmount };
}

const box = () => screen.getByLabelText("Write a message") as HTMLTextAreaElement;

afterEach(() => {
  clearChatDrafts();
  localStorage.removeItem("rave.chat.formatBar");
  // The open thread per chat (RoomView) would open in the next test.
  localStorage.removeItem("rave.chat.openThreads");
  vi.unstubAllGlobals();
  resetViewport();
  refreshLayout();
});

/** Selects `from`–`to` of the text in `el` (or across to `end`), as a drag would, and tells the page. */
function select(el: HTMLElement, from: number, to: number, end: HTMLElement = el) {
  const text = (n: HTMLElement) => {
    const walker = document.createTreeWalker(n, NodeFilter.SHOW_TEXT);
    return walker.nextNode() as Text;
  };
  const range = document.createRange();
  range.setStart(text(el), from);
  range.setEnd(text(end), to);
  const sel = window.getSelection()!;
  sel.removeAllRanges();
  sel.addRange(range);
  act(() => {
    document.dispatchEvent(new Event("selectionchange"));
  });
}

const bodyOf = (text: string, scope: HTMLElement = document.body) =>
  within(scope).getByText(text).closest("[data-chat-quotable]")!.firstElementChild as HTMLElement;

afterEach(() => {
  window.getSelection()?.removeAllRanges();
});

describe("quoting selected text", () => {
  it("shows a Quote button over text selected in one message; a click answers it with the text quoted", async () => {
    const { sent } = setup([msg(1, { body: "lunch at noon tomorrow?" }), msg(2, { body: "sure" })]);
    await screen.findByText("sure");
    expect(screen.queryByTestId("chat-quote-selection")).toBeNull();
    select(bodyOf("lunch at noon tomorrow?"), 9, 13);
    const button = screen.getByRole("button", { name: "Quote selected text" });
    fireEvent.click(button);
    expect(screen.queryByTestId("chat-quote-selection")).toBeNull();
    expect(screen.getByTestId("chat-reply-preview").textContent).toContain("Replying to Bob");
    expect(box().value).toBe("> noon\n\n");
    expect([box().selectionStart, box().selectionEnd]).toEqual([8, 8]);
    fireEvent.change(box(), { target: { value: `${box().value}works for me` } });
    fireEvent.keyDown(box(), { key: "Enter" });
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({
      body: "> noon\n\nworks for me",
      formatted: "<blockquote>noon</blockquote>works for me",
      reply_to: "$e1",
      thread: null,
    });
  });

  it("shows no button for a selection across messages, and hides it with Esc and on scroll", async () => {
    setup([msg(1, { body: "first one" }), msg(2, { body: "second one" })]);
    await screen.findByText("second one");
    select(bodyOf("first one"), 6, 3, bodyOf("second one"));
    expect(screen.queryByTestId("chat-quote-selection")).toBeNull();
    select(bodyOf("first one"), 0, 5);
    expect(screen.getByTestId("chat-quote-selection")).toBeTruthy();
    fireEvent.keyDown(document.body, { key: "Escape" });
    expect(screen.queryByTestId("chat-quote-selection")).toBeNull();
    select(bodyOf("second one"), 0, 6);
    expect(screen.getByTestId("chat-quote-selection")).toBeTruthy();
    fireEvent.scroll(screen.getByTestId("chat-timeline"));
    expect(screen.queryByTestId("chat-quote-selection")).toBeNull();
  });

  it("quotes the selection with q, below what is already typed", async () => {
    setup([msg(1, { body: "line one\nline two" })]);
    const text = await screen.findByText(/line one/);
    fireEvent.change(box(), { target: { value: "hi" } });
    box().setSelectionRange(2, 2);
    box().blur();
    select(text, 0, 17);
    fireEvent.keyDown(document.body, { key: "q" });
    expect(box().value).toBe("hi\n> line one\n> line two\n\n");
    expect(screen.getByTestId("chat-reply-preview")).toBeTruthy();
  });

  it("quotes text selected in the thread panel into the thread's composer", async () => {
    const { sent } = setup([msg(1, { body: "plan for friday" }), msg(2, { body: "bring snacks", thread_root: "$e1" })]);
    await screen.findByText("plan for friday");
    fireEvent.click(screen.getByTestId("chat-thread-summary"));
    const panel = screen.getByTestId("chat-thread");
    select(bodyOf("bring snacks", panel), 6, 12);
    fireEvent.click(screen.getByTestId("chat-quote-selection"));
    const tbox = within(panel).getByLabelText("Reply in thread") as HTMLTextAreaElement;
    expect(tbox.value).toBe("> snacks\n\n");
    expect(box().value).toBe("");
    expect(screen.queryByTestId("chat-reply-preview")).toBeNull();
    fireEvent.change(tbox, { target: { value: `${tbox.value}crisps` } });
    fireEvent.keyDown(tbox, { key: "Enter" });
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ body: "> snacks\n\ncrisps", thread: "$e1", reply_to: "$e2" });
  });

  it("only quotes in a chat without answers", async () => {
    setup([msg(1, { body: "no replies here" })], { ...ROOM, network: "example", features: { formatting: { blockquote: 2 } } });
    await screen.findByText("no replies here");
    select(bodyOf("no replies here"), 3, 10);
    fireEvent.click(screen.getByTestId("chat-quote-selection"));
    expect(box().value).toBe("> replies\n\n");
    expect(screen.queryByTestId("chat-reply-preview")).toBeNull();
  });

  it("shows no button for text selected in the composer", async () => {
    setup([msg(1)]);
    await screen.findByText("message 1");
    fireEvent.change(box(), { target: { value: "draft text" } });
    box().setSelectionRange(0, 5);
    act(() => {
      document.dispatchEvent(new Event("selectionchange"));
    });
    expect(screen.queryByTestId("chat-quote-selection")).toBeNull();
  });
});

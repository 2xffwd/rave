import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { RoomView } from "../RoomView";
import { json, stubChatServer } from "@/test/chatServer";
import { fakeViewport, resetViewport } from "@/test/viewport";
import { refreshLayout } from "@/lib/layout";
import { clearChatDrafts } from "@/lib/chatDrafts";
import type { ChatMessage, ChatRoom } from "@/types/chat";
import { closesOnEscape, expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";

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

describe("chat composer", () => {
  it("keeps what was being written when the room is left and opened again, until it is sent", async () => {
    const first = setup([msg(1)]);
    await screen.findByText("message 1");
    fireEvent.change(box(), { target: { value: "half a thought" } });
    first.unmount();
    const second = setup([msg(1)]);
    await screen.findByText("message 1");
    expect(box().value).toBe("half a thought");
    fireEvent.click(screen.getByTestId("chat-send"));
    await waitFor(() => expect(second.sent).toHaveLength(1));
    expect(box().value).toBe("");
    second.unmount();
    setup([msg(1)]);
    await screen.findByText("message 1");
    expect(box().value).toBe("");
  });

  it("shows the add and voice buttons locked in the public demo, which refuses uploads", async () => {
    const { fetchMock } = setup([msg(1)], ROOM, { "GET /health": () => json(200, { status: "ok", capabilities: ["demo"] }) });
    await screen.findByText("message 1");
    await waitFor(() => expect(screen.getByTestId("chat-add").hasAttribute("data-demo-locked")).toBe(true));
    fireEvent.click(screen.getByTestId("chat-add"));
    expect(screen.queryByTestId("chat-add-sheet")).toBeNull();
    expect(screen.getByRole("tooltip", { hidden: true }).textContent).toBe("Not available in the demo: uploads are turned off");
    expect(fetchMock.mock.calls.some(([input]) => String(input).includes("/attachments"))).toBe(false);
  });

  it("formats the selection from the Aa bar and sends HTML with the text as typed", async () => {
    const { sent } = setup([msg(1)]);
    await screen.findByText("message 1");
    fireEvent.change(box(), { target: { value: "hello world" } });
    box().setSelectionRange(6, 11);
    // Closed until Aa opens it, on a computer too (as in Slack).
    expect(screen.queryByTestId("chat-format-bar")).toBeNull();
    fireEvent.click(screen.getByTestId("chat-format-toggle"));
    fireEvent.click(within(screen.getByTestId("chat-format-bar")).getByLabelText("Bold"));
    expect(box().value).toBe("hello *world*");
    fireEvent.click(screen.getByTestId("chat-send"));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ body: "hello *world*", formatted: "hello <strong>world</strong>", plain: false, mentions: [] });
  });

  it("shows a floating formatting bar over selected text that formats it, and Esc or a collapsed selection hides it", async () => {
    const { sent } = setup([msg(1)], { ...ROOM, network: "whatsapp", features: { formatting: { bold: 2, italic: 2 }, reply: 2 } });
    await screen.findByText("message 1");
    const el = box();
    el.focus();
    fireEvent.change(el, { target: { value: "hello world" } });
    expect(screen.queryByTestId("chat-selection-format-bar")).toBeNull();
    el.setSelectionRange(6, 11);
    fireEvent.select(el);
    const bar = screen.getByTestId("chat-selection-format-bar");
    // Only what the room takes.
    expect(within(bar).getAllByRole("button").map((b) => b.getAttribute("aria-label"))).toEqual(["Bold", "Italic"]);
    // Escape hides it and keeps the selection.
    fireEvent.keyDown(el, { key: "Escape" });
    expect(screen.queryByTestId("chat-selection-format-bar")).toBeNull();
    expect([el.selectionStart, el.selectionEnd]).toEqual([6, 11]);
    // Selecting again brings it back; the button formats the selection.
    el.setSelectionRange(0, 5);
    fireEvent.select(el);
    fireEvent.click(within(screen.getByTestId("chat-selection-format-bar")).getByLabelText("Bold"));
    expect(box().value).toBe("*hello* world");
    // A collapsed selection: no bar.
    el.setSelectionRange(3, 3);
    fireEvent.select(el);
    expect(screen.queryByTestId("chat-selection-format-bar")).toBeNull();
    fireEvent.click(screen.getByTestId("chat-send"));
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ body: "*hello* world" });
  });

  it("remembers the open Aa bar, and with it open selected text gets no floating bar", async () => {
    setup([msg(1)]);
    await screen.findByText("message 1");
    fireEvent.click(screen.getByTestId("chat-format-toggle"));
    expect(localStorage.getItem("rave.chat.formatBar")).toBe("1");
    const el = box();
    el.focus();
    fireEvent.change(el, { target: { value: "hello world" } });
    el.setSelectionRange(6, 11);
    fireEvent.select(el);
    expect(screen.getByTestId("chat-format-bar")).toBeTruthy();
    expect(screen.queryByTestId("chat-selection-format-bar")).toBeNull();
    // Closed again: remembered too, and the floating bar is back.
    fireEvent.click(screen.getByTestId("chat-format-toggle"));
    expect(localStorage.getItem("rave.chat.formatBar")).toBe("0");
    expect(screen.queryByTestId("chat-format-bar")).toBeNull();
    el.focus();
    el.setSelectionRange(6, 11);
    fireEvent.select(el);
    expect(screen.getByTestId("chat-selection-format-bar")).toBeTruthy();
  });

  it("opens the bar at once when it was left open", async () => {
    localStorage.setItem("rave.chat.formatBar", "1");
    setup([msg(1)]);
    await screen.findByText("message 1");
    expect(screen.getByTestId("chat-format-bar")).toBeTruthy();
  });

  it("opens + as a modal sheet on a phone (focus kept in it, Escape gives it back) and as a popover on the desktop", async () => {
    fakeViewport(390, 800);
    const first = setup([msg(1)]);
    await screen.findByText("message 1");
    const add = screen.getByTestId("chat-add");
    add.focus();
    fireEvent.click(add);
    const sheet = await screen.findByRole("dialog", { name: "Add" });
    expect(sheet).toBe(screen.getByTestId("chat-add-sheet"));
    await waitFor(() => expect(sheet.contains(document.activeElement)).toBe(true));
    expectModalDialog(sheet, { name: "Add" });
    expectFocusTrapped(sheet);
    await expectNoAxeViolations(sheet);
    await closesOnEscape(sheet, add);
    first.unmount();

    resetViewport();
    refreshLayout();
    setup([msg(1)]);
    await screen.findByText("message 1");
    fireEvent.click(screen.getByTestId("chat-add"));
    const popover = screen.getByTestId("chat-add-sheet");
    expect(popover.getAttribute("aria-modal")).toBeNull();
    fireEvent.keyDown(document, { key: "Escape" });
    expect(screen.queryByTestId("chat-add-sheet")).toBeNull();
  });

  it("keeps the Aa toggle for the formatting bar on a phone", async () => {
    fakeViewport(390, 800);
    setup([msg(1)]);
    await screen.findByText("message 1");
    fireEvent.focus(box());
    expect(screen.queryByTestId("chat-format-bar")).toBeNull();
    fireEvent.click(screen.getByTestId("chat-format-toggle"));
    expect(screen.getByTestId("chat-format-bar")).toBeTruthy();
  });

  it("finds members by name or Matrix ID part however typed, with their pictures, and asks the server in big rooms", async () => {
    setup([msg(1)], ROOM, {
      [`GET /chat/rooms/${enc}/members`]: () =>
        json(200, {
          members: [
            { user_id: "@slack_u1:chat.example.com", name: "Ålbin", avatar: "/chat/avatar?account=main&mxc=mxc%3A%2F%2Fexample.com%2Fa" },
            { user_id: "@carol:chat.example.com", name: "Carol", avatar: null },
          ],
          truncated: true,
        }),
      [`GET /chat/rooms/${enc}/members?q=dave`]: () =>
        json(200, { members: [{ user_id: "@dave:chat.example.com", name: "Dave", avatar: null }] }),
    });
    await screen.findByText("message 1");
    fireEvent.focus(box());
    fireEvent.change(box(), { target: { value: "@albi", selectionStart: 5 } });
    let list = await screen.findByTestId("chat-mention-list");
    await within(list).findByText("Ålbin");
    expect((list.querySelector("img") as HTMLImageElement).src).toContain("/api/chat/avatar?account=main&mxc=mxc%3A%2F%2Fexample.com%2Fa&size=48");
    fireEvent.change(box(), { target: { value: "@slack_u", selectionStart: 8 } });
    list = await screen.findByTestId("chat-mention-list");
    await within(list).findByText("Ålbin");
    fireEvent.change(box(), { target: { value: "@dave", selectionStart: 5 } });
    list = await screen.findByTestId("chat-mention-list");
    await within(list).findByText("Dave");
  });

  it("greys out what the network does not take", async () => {
    setup([msg(1)], { ...ROOM, network: "whatsapp", features: { formatting: { bold: 2, italic: 2, strikethrough: 2, inline_code: 2, code_block: 2 }, reply: 2 } });
    await screen.findByText("message 1");
    fireEvent.click(screen.getByTestId("chat-format-toggle"));
    const bar = screen.getByTestId("chat-format-bar");
    expect((within(bar).getByTestId("chat-format-bold") as HTMLButtonElement).disabled).toBe(false);
    expect((within(bar).getByTestId("chat-format-link") as HTMLButtonElement).disabled).toBe(true);
    expect((within(bar).getByTestId("chat-format-quote") as HTMLButtonElement).disabled).toBe(true);
    expect(within(bar).getByTestId("chat-format-link").getAttribute("aria-label")).toBe("Link: not supported in this chat");
    // Replies yes, threads no.
    expect(screen.getByTestId("chat-action-reply")).toBeTruthy();
    expect(screen.queryByTestId("chat-action-thread")).toBeNull();
  });

  it("mentions a member picked after @ (a link and m.mentions)", async () => {
    const { sent } = setup([msg(1)]);
    await screen.findByText("message 1");
    fireEvent.focus(box());
    fireEvent.change(box(), { target: { value: "hi @ca", selectionStart: 6 } });
    const list = await screen.findByTestId("chat-mention-list");
    await within(list).findByText("Carol");
    expect(within(list).queryByText("Bob Smith")).toBeNull();
    fireEvent.keyDown(box(), { key: "Enter" });
    expect(box().value).toBe("hi @Carol ");
    expect(screen.queryByTestId("chat-mention-list")).toBeNull();
    fireEvent.keyDown(box(), { key: "Enter" });
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({
      body: "hi @Carol",
      formatted: 'hi <a href="https://matrix.to/#/@carol:chat.example.com">Carol</a>',
      mentions: ["@carol:chat.example.com"],
    });
  });

  it("makes a typed or pasted @name a mention when it names one member, and the sent message shows the pill", async () => {
    const messages = [msg(1), msg(2, { own: true, sender: "@alice:chat.example.com", sender_name: "Alice" })];
    const out: Record<string, unknown>[] = [];
    const { sent, client } = setup(messages, ROOM, {
      // The server has the message once it is sent.
      [`GET /chat/rooms/${enc}/timeline?back=50`]: () => {
        const echo = out.map((b, i) => msg(10 + i, { own: true, sender: "@alice:chat.example.com", body: b.body as string, formatted: b.formatted as string }));
        return json(200, { messages: [...messages, ...echo], utd: 0, prev_available: false });
      },
    });
    await screen.findByText("message 1");
    // Pasted text, never picked from the list: a whole name, a first word, a Matrix ID, code and an address.
    fireEvent.change(box(), { target: { value: "@bob smith and @carol: `@Carol` mail carol@example.com, not @Alice or @Nobody" } });
    fireEvent.keyDown(box(), { key: "Enter" });
    await waitFor(() => expect(sent).toHaveLength(1));
    out.push(sent[0]);
    expect(sent[0]).toMatchObject({
      body: "@Bob Smith and @Carol: `@Carol` mail carol@example.com, not @Alice or @Nobody",
      formatted:
        '<a href="https://matrix.to/#/@bob:chat.example.com">Bob Smith</a> and <a href="https://matrix.to/#/@carol:chat.example.com">Carol</a>: <code>@Carol</code> mail carol@example.com, not @Alice or @Nobody',
      plain: false,
      mentions: ["@bob:chat.example.com", "@carol:chat.example.com"],
    });
    expect(box().value).toBe("");
    // The sent message shows the pills.
    void client.invalidateQueries({ queryKey: ["chat", "timeline"] });
    await waitFor(() => expect(screen.getByRole("link", { name: "Bob Smith" }).getAttribute("href")).toBe("https://matrix.to/#/@bob:chat.example.com"));
    expect(screen.getByRole("link", { name: "Carol" }).getAttribute("href")).toBe("https://matrix.to/#/@carol:chat.example.com");
  });

  it("makes typed @names mentions in a thread and in an edit too", async () => {
    const { sent } = setup(
      [
        msg(1, { body: "plan for friday" }),
        msg(2, { body: "my answer", own: true, sender: "@alice:chat.example.com", editable: true }),
      ],
      ROOM,
      {
        [`PUT /chat/rooms/${enc}/events/${encodeURIComponent("$e2")}`]: (body) => {
          sent.push({ edit: true, ...(body as Record<string, unknown>) });
          return json(200, { status: "ok" });
        },
      },
    );
    await screen.findByText("plan for friday");
    fireEvent.click(within(screen.getAllByTestId("chat-message")[0].closest("[data-event-id]") as HTMLElement).getByTestId("chat-action-thread"));
    const tbox = within(screen.getByTestId("chat-thread")).getByLabelText("Reply in thread");
    fireEvent.change(tbox, { target: { value: "ask @carol" } });
    fireEvent.keyDown(tbox, { key: "Enter" });
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ body: "ask @Carol", thread: "$e1", mentions: ["@carol:chat.example.com"] });

    fireEvent.keyDown(box(), { key: "ArrowUp" });
    const field = within(await screen.findByTestId("chat-inline-editor")).getByRole("textbox") as HTMLTextAreaElement;
    fireEvent.change(field, { target: { value: "my answer, @Bob Smith" } });
    fireEvent.keyDown(field, { key: "Enter" });
    await waitFor(() => expect(sent).toHaveLength(2));
    expect(sent[1]).toMatchObject({
      edit: true,
      body: "my answer, @Bob Smith",
      formatted: 'my answer, <a href="https://matrix.to/#/@bob:chat.example.com">Bob Smith</a>',
      mentions: ["@bob:chat.example.com"],
    });
  });

  it("answers a message: a quote above the composer, reply_to on the message, the quote in the timeline", async () => {
    const { sent } = setup([
      msg(1, { body: "lunch?" }),
      msg(2, {
        own: true,
        sender: "@alice:chat.example.com",
        body: "yes",
        in_reply_to: { event_id: "$e1", sender: "@bob:chat.example.com", sender_name: "Bob", kind: "message", body: "lunch?" },
      }),
    ]);
    await screen.findByText("yes");
    const quote = screen.getByTestId("chat-reply-quote");
    expect(quote.textContent).toBe("Boblunch?");

    const row = screen.getAllByTestId("chat-message")[0].closest("[data-event-id]") as HTMLElement;
    // With threads the toolbar answers in a thread; the plain answer is in the ⋮ menu.
    fireEvent.click(within(row).getByTestId("chat-action-more"));
    fireEvent.click(screen.getByTestId("chat-menu-reply"));
    expect(screen.getByTestId("chat-reply-preview").textContent).toContain("Replying to Bob");
    fireEvent.change(box(), { target: { value: "at noon" } });
    fireEvent.keyDown(box(), { key: "Enter" });
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ body: "at noon", reply_to: "$e1", thread: null });
    expect(screen.queryByTestId("chat-reply-preview")).toBeNull();
  });

  it("offers the message actions (edit an own answer) in the thread panel too", async () => {
    setup([
      msg(1, { body: "plan for friday" }),
      msg(2, { body: "my answer", thread_root: "$e1", own: true, sender: "@alice:chat.example.com", editable: true }),
    ]);
    await screen.findByText("plan for friday");
    fireEvent.click(screen.getByTestId("chat-thread-summary"));
    const panel = screen.getByTestId("chat-thread");
    const edit = within(panel).getByTestId("chat-action-edit");
    fireEvent.click(edit);
    expect(within(panel).getByTestId("chat-inline-editor")).toBeTruthy();
  });

  it("keeps thread answers in the thread panel and answers there, also to the room when asked", async () => {
    const { sent } = setup([
      msg(1, { body: "plan for friday" }),
      msg(2, { body: "in thread one", thread_root: "$e1" }),
      msg(3, { body: "in thread two", thread_root: "$e1" }),
      msg(4, { body: "something else" }),
    ]);
    await screen.findByText("plan for friday");
    // The room shows the first message with a count, not the answers.
    expect(screen.queryByText("in thread one")).toBeNull();
    fireEvent.click(screen.getByTestId("chat-thread-summary"));
    const panel = screen.getByTestId("chat-thread");
    expect(within(panel).getByText("in thread one")).toBeTruthy();
    expect(within(panel).getByText("in thread two")).toBeTruthy();
    expect(screen.getByTestId("chat-thread-summary").textContent).toBe("2 replies");

    const tbox = within(panel).getByLabelText("Reply in thread");
    fireEvent.click(within(panel).getByRole("checkbox"));
    fireEvent.change(tbox, { target: { value: "count me in" } });
    fireEvent.keyDown(tbox, { key: "Enter" });
    await waitFor(() => expect(sent).toHaveLength(1));
    expect(sent[0]).toMatchObject({ body: "count me in", thread: "$e1", reply_to: "$e3", also_in_room: true });
    // Pending in the thread, not in the room.
    expect(within(panel).getByTestId("chat-pending")).toBeTruthy();
    fireEvent.click(within(panel).getByLabelText("Close thread"));
    expect(screen.queryByTestId("chat-thread")).toBeNull();
  });

  it("starts a mention at the cursor from the @ button", async () => {
    setup([msg(1)]);
    await screen.findByText("message 1");
    fireEvent.change(box(), { target: { value: "ab" } });
    box().setSelectionRange(1, 1);
    fireEvent.click(screen.getByTestId("chat-mention"));
    expect(box().value).toBe("a @b");
  });
});

import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { RoomView } from "../RoomView";
import { CHAT_ON, callsTo, json, stubChatServer } from "@/test/chatServer";
import type { ChatMessage, ChatRoom } from "@/types/chat";

vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn() }) }));

// Noon yesterday: an hour before "now" could straddle midnight, and the date
// divider would split the runs the tests count.
const T0 = (() => {
  const d = new Date();
  d.setDate(d.getDate() - 1);
  d.setHours(12, 0, 0, 0);
  return d.getTime();
})();
const ROOM: ChatRoom = {
  id: "!wa:chat.example.com",
  name: "Family",
  network: "whatsapp",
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
  sender: "@whatsapp_1:chat.example.com",
  sender_name: "Bob",
  own: false,
  ts: T0 + n * 60_000,
  body: `message ${n}`,
  formatted: null,
  kind: "message",
  msgtype: "m.text",
  reactions: [],
  ...over,
});

function setup(messages: ChatMessage[], room: ChatRoom = ROOM, extra: Parameters<typeof stubChatServer>[0] = {}) {
  const fetchMock = stubChatServer({
    [`GET /chat/rooms/${encodeURIComponent(room.id)}/timeline?back=50`]: () => json(200, { messages, utd: 0, prev_available: false }),
    [`POST /chat/rooms/${encodeURIComponent(room.id)}/read`]: () => json(200, { status: "ok" }),
    "POST /chat/viewing": () => json(200, { status: "ok" }),
    "GET /chat/state": () => json(200, CHAT_ON),
    "GET /chat/saved?ids_only=true": () => json(200, { saved: [] }),
    ...extra,
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <RoomView room={room} />
    </QueryClientProvider>,
  );
  return { fetchMock };
}

const rowOf = (id: string) => document.querySelector(`[data-event-id="${id}"]`) as HTMLElement;

afterEach(() => vi.unstubAllGlobals());

describe("bridge special messages", () => {
  it("shows system lines, waiting, unsupported and view-once messages, missed calls, forwarded and disappearing marks", async () => {
    setup([
      msg(1, { kind: "system", system: "timer", body: "Set the disappearing message timer to 1 week", msgtype: "m.notice" }),
      msg(2, { kind: "waiting", body: "Decrypting message from WhatsApp failed, waiting for sender to re-send...", msgtype: "m.notice" }),
      msg(3, { kind: "unsupported", body: "Unknown message type, please view it on the WhatsApp app", msgtype: "m.notice" }),
      msg(4, { kind: "view_once", body: "You received a view once message.", msgtype: "m.notice" }),
      msg(5, { kind: "call", call_missed: true, call_type: "video", body: "Video call missed", msgtype: "m.notice" }),
      msg(6, { kind: "call", call_type: "voice", body: "Incoming voice call. Use the WhatsApp app to answer." }),
      msg(7, { forwarded: true, disappearing: true, body: "look at this" }),
      msg(8, { kind: "system", system: "security", body: "Your security code with Bob changed.", msgtype: "m.notice" }),
    ]);
    await screen.findByText("look at this");
    const system = screen.getAllByTestId("chat-system");
    expect(system.map((s) => [s.dataset.system, s.textContent])).toEqual([
      ["timer", "Set the disappearing message timer to 1 week"],
      ["security", "Your security code with Bob changed."],
    ]);
    // A system line is not a message bubble with a sender.
    expect(within(rowOf("$e1")).queryByTestId("chat-message")).toBeNull();
    expect(within(rowOf("$e2")).getByTestId("chat-waiting").textContent).toBe("Waiting for this message…");
    expect(within(rowOf("$e3")).getByTestId("chat-unsupported").textContent).toBe("Unsupported message – open it in the app");
    expect(within(rowOf("$e4")).getByTestId("chat-view-once").textContent).toBe("View-once message – open it in the app");
    const missed = within(rowOf("$e5")).getByTestId("chat-call");
    expect(missed.dataset.missed).toBe("true");
    expect(missed.textContent).toBe("Missed video call");
    const ringing = within(rowOf("$e6")).getByTestId("chat-call");
    expect(ringing.dataset.missed).toBeUndefined();
    expect(ringing.textContent).toBe("Voice callAnswer in the app on your phone");
    expect(within(rowOf("$e7")).getByTestId("chat-forwarded").textContent).toBe("Forwarded");
    expect(within(rowOf("$e7")).getByTestId("chat-disappearing")).toBeTruthy();
    // The bridge's English text stays out of sight (it is still the body, for copy and search).
    expect(screen.queryByText(/Decrypting message/)).toBeNull();
  });

  it("shows a bot's own profile as the sender, a new run for each bot, and hides nothing else", async () => {
    const room: ChatRoom = { ...ROOM, id: "!slack:chat.example.com", network: "slack" };
    setup(
      [
        msg(1, { sender: "@slack_bot:chat.example.com", sender_name: "Deploy bot", profile_id: "B1", body: "build passed" }),
        msg(2, { sender: "@slack_bot:chat.example.com", sender_name: "Deploy bot", profile_id: "B1", body: "deployed" }),
        msg(3, { sender: "@slack_bot:chat.example.com", sender_name: "Alerts", profile_id: "B2", body: "disk full" }),
      ],
      room,
    );
    await screen.findByText("disk full");
    expect(screen.getAllByTestId("chat-run-header").map((h) => h.textContent?.replace(/\d.*$/, ""))).toEqual(["Deploy bot", "Alerts"]);
  });

  it("shows a poll card with its options and where to vote", async () => {
    setup([
      msg(1, {
        kind: "poll",
        body: "Lunch?",
        poll: { question: "Lunch?", options: [{ id: "a", text: "Pizza" }, { id: "b", text: "Soup" }], max_selections: 2, disclosed: true },
      }),
    ]);
    const card = await screen.findByTestId("chat-poll");
    expect(within(card).getAllByRole("listitem").map((li) => li.textContent)).toEqual(["Pizza", "Soup"]);
    expect(card.textContent).toContain("Lunch?");
    expect(card.textContent).toContain("Choose up to 2 · Vote in the app");
  });

  it("reads a contact card's vCard and adds it to the contacts", async () => {
    const vcf = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Anna Svensson\r\nitem1.TEL;waid=46700000000:+46 70 000 00 00\r\nEMAIL:anna@example.com\r\nEND:VCARD\r\n";
    const media = { msgtype: "m.file", mimetype: "text/vcard", size: vcf.length, width: null, height: null, duration: null, mxc: "mxc://example.com/v", encrypted: false, thumbnail: null };
    const { fetchMock } = setup([msg(1, { kind: "media", msgtype: "m.file", filename: "Anna Svensson.vcf", body: null, contact: true, media })], ROOM, {
      [`GET /chat/rooms/${enc}/media/${encodeURIComponent("$e1")}`]: () => new Response(vcf, { status: 200, headers: { "content-type": "text/vcard" } }),
      "POST /contacts": (body) => json(200, { id: "c1", ...(body as object) }),
    });
    const entry = await screen.findByTestId("chat-contact-entry");
    expect(entry.textContent).toContain("Anna Svensson");
    expect(entry.textContent).toContain("+46 70 000 00 00");
    expect(entry.textContent).toContain("anna@example.com");
    fireEvent.click(within(entry).getByTestId("chat-contact-add"));
    await waitFor(() => expect(callsTo(fetchMock, "POST", "/contacts")).toHaveLength(1));
    const sent = JSON.parse(String((callsTo(fetchMock, "POST", "/contacts")[0][1] as RequestInit).body));
    expect(sent).toMatchObject({ name: "Anna Svensson", email: "anna@example.com", phones: [{ types: [], value: "+46 70 000 00 00" }] });
    await waitFor(() => expect(within(entry).getByTestId("chat-contact-add").textContent).toBe("Added"));
  });

  it("shows a message's source from the ⋮ menu, with a copy button", async () => {
    const source = { event: { type: "m.room.message", content: { msgtype: "m.notice", body: "Call ended" } }, edit: null, encrypted: true };
    setup([msg(1, { body: "Call ended", kind: "call", msgtype: "m.notice" })], ROOM, {
      [`GET /chat/rooms/${enc}/events/${encodeURIComponent("$e1")}/source`]: () => json(200, source),
    });
    await screen.findByTestId("chat-call");
    fireEvent.click(within(rowOf("$e1")).getByTestId("chat-action-more"));
    fireEvent.click(screen.getByTestId("chat-menu-view-source"));
    const pre = await screen.findByTestId("chat-source-json");
    expect(JSON.parse(pre.textContent ?? "")).toEqual(source.event);
    const writeText = vi.fn(() => Promise.resolve());
    Object.assign(navigator, { clipboard: { writeText } });
    fireEvent.click(screen.getByTestId("chat-source-copy"));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(JSON.stringify(source.event, null, 2)));
  });
});

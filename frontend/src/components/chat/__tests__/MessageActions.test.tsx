import { createEvent, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { RoomView } from "../RoomView";
import { RoomList } from "../RoomList";
import { CHAT_ON, callsTo, json, stubChatServer } from "@/test/chatServer";
import { fakeViewport, resetViewport } from "@/test/viewport";
import { refreshLayout } from "@/lib/layout";
import type { ChatMessage, ChatRoom } from "@/types/chat";
import { confirmDialog } from "@/components/shared/ConfirmDialog";
import { toast } from "sonner";
import { closesOnEscape, expectFocusTrapped, expectNoAxeViolations, openDialog } from "@/test/dialog";

vi.mock("@/components/shared/ConfirmDialog", () => ({ confirmDialog: vi.fn(async () => true) }));

vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn() }) }));

const T0 = Date.now() - 60 * 60_000;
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
const ev = (id: string) => `/chat/rooms/${enc}/events/${encodeURIComponent(id)}`;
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
  reactions: [],
  ...over,
});
const own = (n: number, over: Partial<ChatMessage> = {}) =>
  msg(n, { sender: "@alice:chat.example.com", sender_name: "Alice", own: true, editable: true, redactable: true, ...over });

function setup(initial: ChatMessage[], room: ChatRoom = ROOM, extra: Parameters<typeof stubChatServer>[0] = {}) {
  // The server's timeline: edits and deletions change it, as the SDK's does.
  let messages = initial;
  const change = (id: string, f: (m: ChatMessage) => ChatMessage) => {
    messages = messages.map((m) => (m.event_id === id ? f(m) : m));
  };
  const bodies: Record<string, unknown[]> = {};
  const record = (key: string) => (body: unknown) => {
    (bodies[key] ??= []).push(body);
    return json(200, { status: "ok" });
  };
  const fetchMock = stubChatServer({
    [`GET /chat/rooms/${enc}/timeline?back=50`]: () => json(200, { messages, utd: 0, prev_available: false }),
    [`POST /chat/rooms/${enc}/read`]: () => json(200, { status: "ok" }),
    "POST /chat/viewing": () => json(200, { status: "ok" }),
    "GET /chat/state": () => json(200, CHAT_ON),
    "GET /chat/saved?ids_only=true": () => json(200, { saved: [] }),
    "PUT /chat/saved": record("save"),
    [`POST /chat/rooms/${enc}/unread`]: record("unread"),
    ...Object.fromEntries(
      initial.flatMap((m) => [
        [
          `POST ${ev(m.event_id)}/reactions`,
          (body: unknown) => {
            // One per person (the WhatsApp room below): the user's earlier one goes.
            const key = (body as { key: string }).key;
            const me = { user_id: "@alice:chat.example.com", name: "Alice", own: true };
            const one = room.features?.reaction_count === 1;
            change(m.event_id, (x) => ({
              ...x,
              reactions: [...(x.reactions ?? []).filter((r) => !one || !r.own), { key, count: 1, own: true, senders: [me] }],
            }));
            return record(`react ${m.event_id}`)(body);
          },
        ],
        [
          `PUT ${ev(m.event_id)}`,
          (body: unknown) => {
            const b = body as { body: string; formatted: string | null };
            change(m.event_id, (x) => ({ ...x, body: b.body, formatted: b.formatted, edited: true }));
            return record(`edit ${m.event_id}`)(body);
          },
        ],
        [
          `DELETE ${ev(m.event_id)}`,
          (body: unknown) => {
            change(m.event_id, (x) => ({ ...x, kind: "redacted", body: null, redactable: false, editable: false }));
            return record(`delete ${m.event_id}`)(body);
          },
        ],
      ]),
    ),
    ...extra,
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <RoomView room={room} />
    </QueryClientProvider>,
  );
  return { fetchMock, bodies };
}

const rowOf = (text: string) => screen.getByText(text).closest("[data-event-id]") as HTMLElement;
const box = () => screen.getByLabelText("Write a message") as HTMLTextAreaElement;

afterEach(() => {
  vi.unstubAllGlobals();
  resetViewport();
  refreshLayout();
});

describe("message actions", () => {
  it("shows reactions as chips with counts, the user's own marked, and toggles them", async () => {
    const reactions = [
      { key: "🤣", count: 2, own: true, senders: [{ user_id: "@bob:chat.example.com", name: "Bob" }, { user_id: "@alice:chat.example.com", name: "Alice", own: true }] },
      { key: "👍", count: 1, own: false, senders: [{ user_id: "@bob:chat.example.com", name: "Bob" }] },
    ];
    const { fetchMock, bodies } = setup([msg(1, { reactions })], ROOM, {
      [`DELETE ${ev("$e1")}/reactions?key=${encodeURIComponent("🤣")}`]: () => json(200, { status: "ok" }),
    });
    await screen.findByText("message 1");
    const chips = within(rowOf("message 1")).getAllByTestId("chat-reaction");
    expect(chips.map((c) => [c.textContent, c.dataset.own])).toEqual([
      ["🤣2", "true"],
      ["👍1", "false"],
    ]);
    expect(chips[0].getAttribute("aria-label")).toBe("You, Bob reacted with 🤣");
    // The add-reaction button right after the chips.
    expect(within(rowOf("message 1")).getByTestId("chat-reaction-add")).toBeTruthy();

    fireEvent.click(chips[1]);
    await waitFor(() => expect(bodies["react $e1"]).toEqual([{ key: "👍" }]));
    fireEvent.click(within(rowOf("message 1")).getAllByTestId("chat-reaction").find((c) => c.dataset.key === "🤣") as HTMLElement);
    await waitFor(() => expect(callsTo(fetchMock, "DELETE", `${ev("$e1")}/reactions?key=${encodeURIComponent("🤣")}`)).toHaveLength(1));
  });

  it("right-click shows the message's actions, but leaves selected text to the browser's menu", async () => {
    setup([own(1), msg(2)]);
    await screen.findByText("message 2");
    const shown = () => !within(rowOf("message 2")).getByTestId("chat-message-toolbar").className.includes("hidden");
    expect(shown()).toBe(false);

    const sel = vi.spyOn(window, "getSelection").mockReturnValue({ toString: () => "message 2" } as Selection);
    const withText = createEvent.contextMenu(rowOf("message 2"));
    fireEvent(rowOf("message 2"), withText);
    expect(withText.defaultPrevented).toBe(false);
    expect(shown()).toBe(false);
    sel.mockRestore();

    const plain = createEvent.contextMenu(rowOf("message 2"));
    fireEvent(rowOf("message 2"), plain);
    expect(plain.defaultPrevented).toBe(true);
    await waitFor(() => expect(shown()).toBe(true));
  });

  it("offers the toolbar in Slack's order and the ⋮ menu's entries", async () => {
    setup([own(1), msg(2)]);
    await screen.findByText("message 1");
    const bar = within(rowOf("message 1")).getByTestId("chat-message-toolbar");
    expect(within(bar).getAllByRole("button").map((b) => b.getAttribute("aria-label"))).toEqual([
      "Add reaction",
      "Reply in thread",
      "Forward",
      "Make a task",
      // Own text messages: the pencil too.
      "Edit message",
      "More actions",
    ]);
    fireEvent.click(within(bar).getByTestId("chat-action-more"));
    const menu = screen.getByTestId("chat-message-menu");
    expect(within(menu).getAllByRole("menuitem").map((b) => b.textContent)).toEqual([
      "Reply",
      "Edit messageE",
      "Mark unreadU",
      "Save messageCtrl+Shift+S",
      "Remind me about this",
      "Get notified about new replies",
      "Copy linkL",
      "Copy messageCtrl+C",
      "View source",
      "Select messages",
      "Delete message…Del",
    ]);
    fireEvent.click(within(menu).getByTestId("chat-menu-remind"));
    expect(screen.getByTestId("chat-reminder-choices").textContent).toContain("In 20 minutes");
    // Someone else's message: no edit or delete.
    fireEvent.keyDown(document, { key: "Escape" });
    fireEvent.click(within(rowOf("message 2")).getByTestId("chat-action-more"));
    const other = screen.getByTestId("chat-message-menu");
    expect(within(other).queryByTestId("chat-menu-edit")).toBeNull();
    expect(within(other).queryByTestId("chat-menu-delete")).toBeNull();
  });

  it("follows the network: no reactions, edits or deletions where it takes none, one reaction per person on WhatsApp", async () => {
    const wa: ChatRoom = { ...ROOM, network: "whatsapp", features: { reply: 2, reaction: 2, reaction_count: 1 } };
    const { bodies } = setup([own(1), msg(2, { reactions: [{ key: "😂", count: 1, own: true, senders: [{ user_id: "@alice:chat.example.com", name: "Alice", own: true }] }] })], wa);
    await screen.findByText("message 1");
    fireEvent.click(within(rowOf("message 1")).getByTestId("chat-action-more"));
    const menu = screen.getByTestId("chat-message-menu");
    expect(within(menu).queryByTestId("chat-menu-edit")).toBeNull();
    expect(within(menu).queryByTestId("chat-menu-delete")).toBeNull();
    fireEvent.keyDown(document, { key: "Escape" });
    // Toolbar without threads: a plain answer.
    expect(within(rowOf("message 1")).getByTestId("chat-action-reply")).toBeTruthy();
    // Another reaction replaces the user's one at once (the server does the same).
    fireEvent.click(within(rowOf("message 2")).getByTestId("chat-action-react"));
    fireEvent.mouseDown(await screen.findByRole("button", { name: "thumbs up" }, { timeout: 5000 }));
    await waitFor(() => expect(bodies["react $e2"]).toEqual([{ key: "👍" }]));
    expect(within(rowOf("message 2")).getAllByTestId("chat-reaction").map((c) => c.textContent)).toEqual(["👍1"]);
  });

  it("edits the last own message in its place with the Up arrow; Enter saves, Esc cancels", async () => {
    const { bodies } = setup([own(1, { body: "helo *world*", formatted: "helo <strong>world</strong>" }), msg(2)]);
    await screen.findByText("message 2");
    fireEvent.keyDown(box(), { key: "ArrowUp" });
    const editor = await screen.findByTestId("chat-inline-editor");
    const field = within(editor).getByRole("textbox") as HTMLTextAreaElement;
    expect(field.value).toBe("helo *world*");
    fireEvent.keyDown(field, { key: "Escape" });
    expect(screen.queryByTestId("chat-inline-editor")).toBeNull();

    fireEvent.keyDown(box(), { key: "ArrowUp" });
    const again = within(await screen.findByTestId("chat-inline-editor")).getByRole("textbox") as HTMLTextAreaElement;
    fireEvent.change(again, { target: { value: "hello *world*" } });
    fireEvent.keyDown(again, { key: "Enter" });
    await waitFor(() => expect(bodies["edit $e1"]).toHaveLength(1));
    expect(bodies["edit $e1"][0]).toMatchObject({ body: "hello *world*", formatted: "hello <strong>world</strong>" });
    expect(await screen.findByTestId("chat-edited")).toBeTruthy();
    // The bottom composer stayed as it was.
    expect(box().value).toBe("");
  });

  it("keeps only failed messages selected for retry on a phone", async () => {
    fakeViewport(390, 844);
    const remove = vi.fn((body: unknown) => (body as { preview?: boolean }).preview ? json(200, { tasks: [] }) : json(200, { failed: ["$e2"] }));
    setup([own(1), msg(2)], ROOM, { "POST /chat/messages/remove": remove });
    await screen.findByText("message 1");
    fireEvent.contextMenu(rowOf("message 1"));
    fireEvent.click(await screen.findByTestId("chat-menu-select"));
    fireEvent.click(screen.getAllByRole("checkbox", { name: "Select messages" })[1]);
    fireEvent.click(screen.getByText("Remove from Rave"));
    await waitFor(() => expect(remove).toHaveBeenCalledTimes(2));
    expect(await screen.findByText("Selected: 1")).toBeTruthy();
    expect((within(rowOf("message 2")).getByRole("checkbox") as HTMLInputElement).checked).toBe(true);
    expect(vi.mocked(confirmDialog)).toHaveBeenLastCalledWith(expect.objectContaining({
      message: expect.stringMatching(/^Remove 2 messages and their private reminders from Rave\? /),
    }));
    expect(vi.mocked(toast.error)).toHaveBeenLastCalledWith("Could not remove 1 message. Try again.");
  });

  it("selects incoming, outgoing and kept messages without deleting for everyone", async () => {
    const remove = vi.fn((body: unknown) => (body as { preview?: boolean }).preview ? json(200, { tasks: [] }) : json(200, { failed: [] }));
    const { bodies } = setup([own(1), msg(2), msg(3, { deleted: { kind: "deleted", at: T0 } })], ROOM, {
      "POST /chat/messages/remove": remove,
    });
    await screen.findByText("message 1");
    fireEvent.click(within(rowOf("message 1")).getByTestId("chat-action-more"));
    fireEvent.click(screen.getByTestId("chat-menu-select"));
    expect(screen.getByText("Selected: 1")).toBeTruthy();
    fireEvent.click(screen.getByText("Cancel"));
    expect(remove).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("Select messages"));
    const boxes = screen.getAllByRole("checkbox", { name: "Select messages" });
    fireEvent.click(boxes[0]);
    fireEvent.click(boxes[1]);
    expect(screen.getByText("Selected: 3")).toBeTruthy();
    fireEvent.click(screen.getByText("Remove from Rave"));
    await waitFor(() => expect(remove).toHaveBeenCalledTimes(2));
    expect(remove.mock.calls[1][0]).toEqual({ room: ROOM.id, event_ids: ["$e3", "$e1", "$e2"], tasks: [] });
    expect(bodies["delete $e1"]).toBeUndefined();
  });

  it("deletes an own message after asking", async () => {
    const { bodies } = setup([own(1)]);
    await screen.findByText("message 1");
    fireEvent.click(within(rowOf("message 1")).getByTestId("chat-action-more"));
    fireEvent.click(screen.getByTestId("chat-menu-delete"));
    expect(screen.getByTestId("chat-delete-dialog").textContent).toContain("deleted for everyone");
    fireEvent.click(screen.getByTestId("chat-delete-confirm"));
    await waitFor(() => expect(bodies["delete $e1"]).toHaveLength(1));
    expect(await screen.findByText("Message deleted")).toBeTruthy();
  });

  it("forward, make a task, delete and view source are modal dialogs: focus trapped, Escape closes and gives focus back", async () => {
    setup([own(1)], ROOM, { [`GET ${ev("$e1")}/source`]: () => json(200, { event: { type: "m.room.message" }, edit: null }) });
    await screen.findByText("message 1");
    const bar = () => within(rowOf("message 1")).getByTestId("chat-message-toolbar");
    for (const [button, name] of [
      ["Forward", "Forward message"],
      ["Make a task", "Make a task"],
    ] as const) {
      const opener = within(bar()).getByRole("button", { name: button });
      const dialog = await openDialog(opener, name);
      expectFocusTrapped(dialog);
      await expectNoAxeViolations(dialog);
      await closesOnEscape(dialog, opener);
    }
    const more = within(bar()).getByTestId("chat-action-more");
    fireEvent.click(more);
    const del = await openDialog(screen.getByTestId("chat-menu-delete"), "Delete message?", "alertdialog");
    expectFocusTrapped(del);
    await expectNoAxeViolations(del);
    await closesOnEscape(del);
    fireEvent.click(within(bar()).getByTestId("chat-action-more"));
    const source = await openDialog(screen.getByTestId("chat-menu-view-source"), "Message source");
    await screen.findByTestId("chat-source-json");
    expectFocusTrapped(source);
    await expectNoAxeViolations(source);
    await closesOnEscape(source);
  });

  it("acts on the hovered message with the shortcuts: save, mark unread", async () => {
    const { bodies } = setup([msg(1)]);
    await screen.findByText("message 1");
    fireEvent.mouseEnter(rowOf("message 1"));
    fireEvent.keyDown(document.body, { key: "S", ctrlKey: true, shiftKey: true });
    await waitFor(() => expect(bodies.save).toEqual([{ room: ROOM.id, event_id: "$e1" }]));
    fireEvent.keyDown(document.body, { key: "u" });
    await waitFor(() => expect(bodies.unread).toEqual([{ unread: true }]));
  });
});

describe("chat list", () => {
  it("marks a chat marked unread with a dot", () => {
    render(
      <QueryClientProvider client={new QueryClient()}>
        <RoomList rooms={[{ ...ROOM, marked_unread: true }]} loading={false} error={false} activeId={null} onOpen={vi.fn()} />
      </QueryClientProvider>,
    );
    expect(screen.getByTestId("chat-marked-unread")).toBeTruthy();
  });
});

import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ChatSettings } from "../ChatSettings";
import { applyChatEvent } from "@/hooks/useChat";
import { CHAT_ON, callsTo, json, stubChatServer } from "@/test/chatServer";
import type { BridgeLoginStatus, BridgeStep, ChatBridge, ChatRoom } from "@/types/chat";
import { answerConfirm } from "@/test/confirm";
import { closesOnEscape, expectFocusTrapped, expectNoAxeViolations, openDialog as openModal } from "@/test/dialog";
import { useUiStore } from "@/stores/useUiStore";
import { toast } from "sonner";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

const WHATSAPP: ChatBridge = {
  id: "whatsapp",
  name: "WhatsApp bridge",
  network: "whatsapp",
  login_flows: [
    { id: "qr", name: "QR code", description: "Scan a QR code" },
    { id: "phone", name: "Pairing code", description: "Enter a code on your phone" },
  ],
  logins: [{ id: "4670000000", name: "+46 70 000 00 00", state: "CONNECTED", mute_key: "whatsapp:4670000000" }],
  active_login: null,
};
const SIGNAL: ChatBridge = { ...WHATSAPP, id: "signal", name: "Signal bridge", network: "signal", logins: [] };

const chatRoom = (over: Partial<ChatRoom>): ChatRoom => ({
  id: "!x:chat.example.com",
  name: "X",
  network: "whatsapp",
  is_group: true,
  direct: false,
  unread: 0,
  notifications: 0,
  ts: 1,
  last: null,
  avatar: null,
  notify: "all",
  notify_custom: false,
  snoozed_until: null,
  ...over,
});
const LATER = Date.now() + 3_600_000;
const ROOMS: ChatRoom[] = [
  chatRoom({ id: "!quiet", name: "Neighbours", notify: "off", notify_custom: true }),
  chatRoom({ id: "!busy", name: "Football club", notify: "mentions", notify_custom: true }),
  chatRoom({ id: "!nap", name: "Book club", notify: "off", notify_custom: true, snoozed_until: LATER }),
  chatRoom({ id: "!loud", name: "Bob", notify: "all", notify_custom: true }),
  chatRoom({ id: "!default", name: "Announcements", notify: "mentions", notify_custom: false }),
];

const qr = (data: string): BridgeStep => ({
  type: "display_and_wait",
  step_id: "fi.mau.whatsapp.qr",
  instructions: "Scan the QR code",
  display_and_wait: { type: "qr", data },
});

type Route = Parameters<typeof stubChatServer>[0][string];

function setup(bridges: ChatBridge[] = [WHATSAPP, SIGNAL], connected = true, logoutStatus = 200, routes: Record<string, Route> = {}) {
  let notify = {
    enabled: true,
    sound: true,
    folders: ["INBOX"],
    updated_at: "",
    chat_enabled: true,
    chat_muted_networks: [] as string[],
    chat_muted_logins: [] as string[],
  };
  // What GET …/login answers (the polling fallback).
  let current: BridgeLoginStatus | null = null;
  const fetchMock = stubChatServer({
    "GET /chat/state": () => json(200, { ...CHAT_ON, connected }),
    "GET /chat/history": () => json(200, { rooms: [
      { history_id: 1, name: "Book club", network: "signal", receiver: "", shared: true },
      { history_id: 2, name: "Alice", network: "whatsapp", receiver: "100", shared: false },
    ] }),
    "POST /chat/history": () => json(200, { failed: [1] }),
    "GET /chat/bridges": () => json(200, { user_id: CHAT_ON.user_id, bridges }),
    "POST /chat/bridges/whatsapp/login": (body) => {
      const flow = (body as { flow: string }).flow;
      const step: BridgeStep =
        flow === "qr"
          ? qr("2@first-code")
          : {
              type: "user_input",
              step_id: "fi.mau.whatsapp.phone",
              user_input: { fields: [{ type: "phone_number", id: "phone_number", name: "Phone number", pattern: "^\\+?\\d+$" }] },
            };
      current = { login_id: "login-1", step };
      return json(200, { ...step, login_id: "login-1" });
    },
    "GET /chat/bridges/whatsapp/login": () => json(200, current),
    "POST /chat/bridges/whatsapp/login/login-1/input": () => {
      const step: BridgeStep = {
        type: "display_and_wait",
        step_id: "fi.mau.whatsapp.code",
        display_and_wait: { type: "code", data: "ABCD-EFGH" },
      };
      current = { login_id: "login-1", step };
      return json(200, { ...step, login_id: "login-1" });
    },
    "DELETE /chat/bridges/whatsapp/login/login-1": () => json(200, { status: "ok" }),
    "GET /chat/bridges/whatsapp/logins/4670000000/history": () => json(200, { rooms: [
      { history_id: 1, name: "Book club", matched: true, shared: true },
      { history_id: 2, name: "Alice", matched: true, shared: false },
      { history_id: 3, name: "Bob", matched: false, shared: false },
    ] }),
    "DELETE /chat/bridges/whatsapp/logins/4670000000": () => json(logoutStatus, { status: "ok" }),
    "GET /settings/display": () => json(200, { chat_layout: "auto" }),
    "PUT /settings/display": (body) => json(200, { chat_layout: (body as { chat_layout: string }).chat_layout }),
    "GET /settings/notifications": () => json(200, notify),
    "GET /chat/rooms": () => json(200, { rooms: ROOMS, invites: 0, bridge_rooms: [chatRoom({ id: "!wabot:chat.example.com", bridge_room: "whatsapp" })] }),
    "PUT /chat/rooms/!quiet/notify": () => json(200, { room: { ...ROOMS[0], notify: "all" } }),
    "PUT /chat/rooms/!nap/notify": () => json(200, { room: { ...ROOMS[2], notify: "all", snoozed_until: null } }),
    "PUT /settings/notifications": (body) => {
      notify = { ...notify, ...(body as object) };
      return json(200, notify);
    },
    ...routes,
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <ChatSettings />
    </QueryClientProvider>,
  );
  const push = (step: BridgeStep) => {
    current = { login_id: "login-1", step };
    act(() => applyChatEvent(client, { type: "ChatBridgeLogin", data: { bridge: "whatsapp", login_id: "login-1", step } }));
  };
  return { fetchMock, push };
}

const openDialog = async () => {
  fireEvent.click(await screen.findByRole("button", { name: "Add WhatsApp account" }));
  return screen.findByTestId("bridge-login-dialog");
};

afterEach(() => vi.unstubAllGlobals());

it("reviews disconnected history and leaves failures selected for retry", async () => {
  const { fetchMock } = setup([], false);
  fireEvent.click(await screen.findByRole("button", { name: "Manage chat history" }));
  const book = await screen.findByRole("checkbox", { name: /Book club/ }) as HTMLInputElement;
  const alice = screen.getByRole("checkbox", { name: "Alice" }) as HTMLInputElement;
  expect(screen.getByRole("heading", { name: /Unknown account/ })).toBeTruthy();
  expect(book.checked).toBe(false);
  fireEvent.click(book);
  fireEvent.click(alice);
  fireEvent.click(screen.getByRole("button", { name: "Remove from Rave" }));
  expect(await answerConfirm("Remove from Rave")).toContain("Selected: 2");
  await waitFor(() => expect(alice.checked).toBe(false));
  expect(book.checked).toBe(true);
  const calls = callsTo(fetchMock, "POST", "/chat/history");
  expect(calls).toHaveLength(1);
  expect(JSON.parse(String(calls[0][1]?.body))).toEqual({ ids: [1, 2] });
});

describe("ChatSettings when the server's chat is off", () => {
  it("says so instead of offering chat, with no internal mode left", async () => {
    setup([], false, 200, {
      "GET /chat/state": () => json(200, { mode: null, connected: false, server_chat_off: true }),
    });
    expect(await screen.findByText("Chat is off on this server")).toBeTruthy();
    expect(screen.getByText(/turned chat off\. Your chats and the networks you connected are kept/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Turn on chat" })).toBeNull();
    expect(screen.queryByTestId("chat-supported-networks")).toBeNull();
  });

  it("keeps the user's own Matrix account on offer next to the notice", async () => {
    setup([], false, 200, {
      "GET /chat/state": () =>
        json(200, { mode: "external", server_name: null, connected: false, user_id: null, bridges_available: false, external_available: true, external: null, server_chat_off: true }),
    });
    expect(await screen.findByText("Chat is off on this server")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Turn on chat" })).toBeNull();
  });
});

describe("ChatSettings networks", () => {
  it("lists networks with their accounts and warns about WhatsApp", async () => {
    setup();
    const bridges = await screen.findAllByTestId("chat-bridge");
    expect(bridges).toHaveLength(2);
    expect(within(bridges[0]).getByText("+46 70 000 00 00")).toBeTruthy();
    expect(within(bridges[0]).getByText("Connected")).toBeTruthy();
    expect(within(bridges[0]).getByText(/does not officially allow third-party clients/)).toBeTruthy();
    expect(within(bridges[1]).queryByText(/third-party/)).toBeNull();
    expect(within(bridges[1]).getByText("No account connected")).toBeTruthy();
  });

  it("marks only networks with a known issue as beta, linking to the GitHub issue", async () => {
    const gmessages: ChatBridge = { ...SIGNAL, id: "gmessages", name: "Google Messages bridge", network: "gmessages" };
    const meta: ChatBridge = { ...SIGNAL, id: "meta", name: "Meta bridge", network: "facebook" };
    setup([WHATSAPP, gmessages, meta]);
    const bridges = await screen.findAllByTestId("chat-bridge");
    expect(within(bridges[0]).queryByTestId("network-beta-badge")).toBeNull();
    const gm = within(bridges[1]).getByRole("link", { name: "Beta. Known issue: see on GitHub" });
    expect(gm.getAttribute("href")).toBe("https://github.com/henrikekblad/rave/issues/103");
    expect(gm.getAttribute("target")).toBe("_blank");
    expect(gm.getAttribute("rel")).toContain("noopener");
    expect(gm.getAttribute("title")).toBe("Known issue: see on GitHub");
    expect(gm.textContent).toBe("Beta");
    expect(within(bridges[2]).getByTestId("network-beta-badge").getAttribute("href")).toBe("https://github.com/henrikekblad/rave/issues/43");
    // The networks not set up here: Instagram (mautrix-meta) has the badge, Telegram not.
    const more = within(screen.getByTestId("chat-more-networks")).getAllByTestId("chat-more-network");
    const of = (n: string) => more.find((li) => li.getAttribute("data-network") === n)!;
    expect(within(of("instagram")).getByTestId("network-beta-badge").getAttribute("href")).toBe("https://github.com/henrikekblad/rave/issues/43");
    expect(within(of("telegram")).queryByTestId("network-beta-badge")).toBeNull();
    // Chat as a whole is not beta any more.
    expect(screen.queryByTestId("chat-beta-notice")).toBeNull();
  });

  it("shows the beta badges in the list of supported networks when chat is off", async () => {
    setup([], false);
    const list = await screen.findByTestId("chat-supported-networks");
    const badged = within(list).getAllByTestId("network-beta-badge").map((a) => a.getAttribute("data-network"));
    expect(badged.sort()).toEqual(["facebook", "gmessages", "instagram"]);
  });

  it("lists the networks this server has not set up, with what the admin does (Telegram's app keys too)", async () => {
    setup();
    await screen.findAllByTestId("chat-bridge");
    const more = screen.getByTestId("chat-more-networks");
    const ids = within(more).getAllByTestId("chat-more-network").map((li) => li.getAttribute("data-network"));
    expect(ids).not.toContain("whatsapp");
    expect(ids).toContain("telegram");
    const telegram = within(more).getAllByTestId("chat-more-network").find((li) => li.getAttribute("data-network") === "telegram")!;
    expect(telegram.textContent).toContain("Add telegram to CHAT_BRIDGES");
    expect(telegram.textContent).toContain("my.telegram.org/apps");
  });

  it("shows each login's bridge state, asks to sign in again when signed out, and opens the bridge chat", async () => {
    const whatsapp: ChatBridge = {
      ...WHATSAPP,
      management_room: "!wabot:chat.example.com",
      logins: [
        { id: "4670000000", name: "+46 70 000 00 00", state: "BAD_CREDENTIALS", state_message: "You were logged out from another device" },
        { id: "4670000001", name: "+46 70 000 00 01", state: "TRANSIENT_DISCONNECT" },
      ],
    };
    const signal: ChatBridge = { ...SIGNAL, logins: [{ id: "u1", name: "Test user", state: "UNKNOWN_ERROR" }] };
    setup([whatsapp, signal]);
    const rows = await screen.findAllByTestId("chat-bridge-login");
    expect(within(rows[0]).getByText("Needs signing in again")).toBeTruthy();
    expect(within(rows[0]).getByText("You were logged out from another device")).toBeTruthy();
    expect(within(rows[1]).getByText("Connection lost, reconnecting…")).toBeTruthy();
    expect(within(rows[2]).getByText("Connection problem")).toBeTruthy();
    // The bridge chat: only where the bridge has one; it opens in Chat.
    expect(within(rows[2]).queryByTestId("chat-bridge-open-room")).toBeNull();
    fireEvent.click(within(rows[0]).getByRole("button", { name: "Open the WhatsApp bridge chat" }));
    await waitFor(() => expect(useUiStore.getState().chatRoomId).toBe("!wabot:chat.example.com"));
    expect(useUiStore.getState().viewMode).toBe("chat");
    // Only the signed-out login asks to sign in again, and that opens the sign-in.
    expect(screen.getAllByRole("button", { name: /^Sign in to .* again$/ })).toHaveLength(1);
    fireEvent.click(screen.getByRole("button", { name: "Sign in to +46 70 000 00 00 on WhatsApp again" }));
    expect(await screen.findByTestId("bridge-login-dialog")).toBeTruthy();
  });

  it("removes an account after confirming", async () => {
    const { fetchMock } = setup();
    fireEvent.click(await screen.findByRole("button", { name: "Remove +46 70 000 00 00" }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: /keep history/ }));
    await waitFor(() => expect(callsTo(fetchMock, "DELETE", "/chat/bridges/whatsapp/logins/4670000000")).toHaveLength(1));
    await waitFor(() => expect(screen.queryByTestId("disconnect-dialog")).toBeNull());
    expect(callsTo(fetchMock, "POST", "/chat/history")).toHaveLength(0);
  });

  it("disconnects in a modal dialog that gives focus back to Remove on Escape and when done", async () => {
    setup();
    const opener = await screen.findByRole("button", { name: "Remove +46 70 000 00 00" });
    const dialog = await openModal(opener, "WhatsApp · +46 70 000 00 00");
    await within(dialog).findByRole("checkbox", { name: "Alice" });
    expect(within(dialog).getByRole("group", { name: "Chat history" })).toBeTruthy();
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    await closesOnEscape(dialog, opener);
    const again = await openModal(opener, "WhatsApp · +46 70 000 00 00");
    fireEvent.click(within(again).getByRole("button", { name: /keep history/ }));
    await waitFor(() => expect(again.isConnected).toBe(false));
    await waitFor(() => expect(document.activeElement).toBe(opener));
  });

  it("removes history in small batches, counting, and says how many went", async () => {
    const rooms = Array.from({ length: 25 }, (_, i) => ({ history_id: i + 1, name: `Chat ${i + 1}`, matched: true, shared: false }));
    let release = () => {};
    const { fetchMock } = setup(undefined, true, 200, {
      "GET /chat/bridges/whatsapp/logins/4670000000/history": () => json(200, { rooms }),
      "POST /chat/history": (body) => (body as { ids: number[] }).ids.length === 5
        ? new Promise<Response>((resolve) => { release = () => resolve(json(200, { failed: [] })); })
        : json(200, { failed: [] }),
    });
    fireEvent.click(await screen.findByRole("button", { name: "Remove +46 70 000 00 00" }));
    const dialog = within(await screen.findByTestId("disconnect-dialog"));
    await dialog.findByRole("checkbox", { name: "Chat 25" });
    fireEvent.click(dialog.getByRole("radio", { name: /remove history/ }));
    fireEvent.click(dialog.getByRole("button", { name: /remove history/ }));
    expect(await dialog.findByText("Removing history: 20 of 25")).toBeTruthy();
    expect((dialog.getByRole("button", { name: /remove history/ }) as HTMLButtonElement).disabled).toBe(true);
    await act(async () => release());
    await waitFor(() => expect(screen.queryByTestId("disconnect-dialog")).toBeNull());
    expect(callsTo(fetchMock, "POST", "/chat/history").map((call) => JSON.parse(String(call[1]?.body)).ids.length)).toEqual([20, 5]);
    expect(toast.success).toHaveBeenCalledWith("Removed 25 conversations from Rave.");
  });

  it("still disconnects keeping history when the list cannot be loaded", async () => {
    const { fetchMock } = setup(undefined, true, 200, {
      "GET /chat/bridges/whatsapp/logins/4670000000/history": () => json(502, { error: { code: "CHAT_BRIDGE_FAILED", message: "down", status: 502 } }),
    });
    fireEvent.click(await screen.findByRole("button", { name: "Remove +46 70 000 00 00" }));
    const dialog = within(await screen.findByTestId("disconnect-dialog"));
    expect(await dialog.findByRole("button", { name: /Could not load the chat/ })).toBeTruthy();
    expect((dialog.getByRole("radio", { name: /remove history/ }) as HTMLInputElement).disabled).toBe(true);
    fireEvent.click(dialog.getByRole("button", { name: /keep history/ }));
    await waitFor(() => expect(screen.queryByTestId("disconnect-dialog")).toBeNull());
    expect(callsTo(fetchMock, "DELETE", "/chat/bridges/whatsapp/logins/4670000000")).toHaveLength(1);
    expect(callsTo(fetchMock, "POST", "/chat/history")).toHaveLength(0);
  });

  it("counts a lost answer by what is still listed, then finishes on retry", async () => {
    let lost = true;
    const { fetchMock } = setup(undefined, true, 200, {
      // The removal went through for Alice (2) but its answer never came.
      "POST /chat/history": () => (lost ? json(504, { error: { code: "GATEWAY_TIMEOUT", message: "timeout", status: 504 } }) : json(200, { failed: [] })),
      "GET /chat/history": () => json(200, { rooms: [{ history_id: 1, name: "Book club", network: "whatsapp", receiver: "", shared: true }] }),
    });
    fireEvent.click(await screen.findByRole("button", { name: "Remove +46 70 000 00 00" }));
    const dialog = within(await screen.findByTestId("disconnect-dialog"));
    const book = await dialog.findByRole("checkbox", { name: /Book club/ });
    fireEvent.click(dialog.getByRole("radio", { name: /remove history/ }));
    fireEvent.click(book);
    fireEvent.click(dialog.getByRole("button", { name: /remove history/ }));
    const retry = await dialog.findByRole("button", { name: "Try again" });
    expect(dialog.getByText(/Conversations removed: 1 · Could not remove 1 conversation/)).toBeTruthy();
    expect(dialog.getByRole("checkbox", { name: /Book club/ })).toBeTruthy();
    expect(dialog.queryByRole("checkbox", { name: "Alice" })).toBeNull();
    lost = false;
    fireEvent.click(retry);
    await waitFor(() => expect(screen.queryByTestId("disconnect-dialog")).toBeNull());
    expect(callsTo(fetchMock, "POST", "/chat/history").map((call) => JSON.parse(String(call[1]?.body)).ids)).toEqual([[1, 2], [1]]);
    expect(callsTo(fetchMock, "DELETE", "/chat/bridges/whatsapp/logins/4670000000")).toHaveLength(1);
    expect(toast.success).toHaveBeenCalledWith("Removed 2 conversations from Rave.");
  });

  it("keeps every room of a lost answer for retry when the list cannot be read either", async () => {
    const { fetchMock } = setup(undefined, true, 200, {
      "POST /chat/history": () => json(504, { error: { code: "GATEWAY_TIMEOUT", message: "timeout", status: 504 } }),
      "GET /chat/history": () => json(502, { error: { code: "BAD_GATEWAY", message: "down", status: 502 } }),
    });
    fireEvent.click(await screen.findByRole("button", { name: "Remove +46 70 000 00 00" }));
    const dialog = within(await screen.findByTestId("disconnect-dialog"));
    await dialog.findByRole("checkbox", { name: "Alice" });
    fireEvent.click(dialog.getByRole("radio", { name: /remove history/ }));
    fireEvent.click(dialog.getByRole("button", { name: /remove history/ }));
    await dialog.findByRole("button", { name: "Try again" });
    expect(dialog.getByText(/Conversations removed: 0 · Could not remove 1 conversation/)).toBeTruthy();
    expect(dialog.getByRole("checkbox", { name: "Alice" })).toBeTruthy();
    expect(callsTo(fetchMock, "POST", "/chat/history")).toHaveLength(1);
  });

  it("cancels cleanup without disconnecting or removing history", async () => {
    const { fetchMock } = setup();
    fireEvent.click(await screen.findByRole("button", { name: "Remove +46 70 000 00 00" }));
    const dialog = within(await screen.findByRole("dialog"));
    await dialog.findByRole("checkbox", { name: "Alice" });
    fireEvent.click(dialog.getByRole("radio", { name: /remove history/ }));
    fireEvent.click(dialog.getByRole("button", { name: "Cancel" }));
    expect(callsTo(fetchMock, "DELETE", "/chat/bridges/whatsapp/logins/4670000000")).toHaveLength(0);
    expect(callsTo(fetchMock, "POST", "/chat/history")).toHaveLength(0);
  });

  it("preserves the selection and history if logout fails", async () => {
    const { fetchMock } = setup(undefined, true, 400);
    fireEvent.click(await screen.findByRole("button", { name: "Remove +46 70 000 00 00" }));
    const dialog = within(await screen.findByRole("dialog"));
    const alice = await dialog.findByRole("checkbox", { name: "Alice" }) as HTMLInputElement;
    fireEvent.click(dialog.getByRole("radio", { name: /remove history/ }));
    fireEvent.click(dialog.getByRole("button", { name: /remove history/ }));
    await waitFor(() => expect(alice.disabled).toBe(false));
    expect(alice.checked).toBe(true);
    expect(callsTo(fetchMock, "DELETE", "/chat/bridges/whatsapp/logins/4670000000")).toHaveLength(1);
    expect(callsTo(fetchMock, "POST", "/chat/history")).toHaveLength(0);
  });

  it("goes on with the cleanup when the logout answer was lost but the login is gone, and focuses the network", async () => {
    vi.mocked(toast.error).mockClear();
    let gone = false;
    const { fetchMock } = setup(undefined, true, 200, {
      "GET /chat/bridges": () => json(200, { user_id: CHAT_ON.user_id, bridges: [gone ? { ...WHATSAPP, logins: [] } : WHATSAPP, SIGNAL] }),
      "DELETE /chat/bridges/whatsapp/logins/4670000000": () => {
        gone = true;
        return json(502, { error: { code: "CHAT_BRIDGE_FAILED", message: "timed out", status: 502 } });
      },
      "POST /chat/history": () => json(200, { failed: [] }),
    });
    const opener = await screen.findByRole("button", { name: "Remove +46 70 000 00 00" });
    opener.focus();
    fireEvent.click(opener);
    const dialog = within(await screen.findByTestId("disconnect-dialog"));
    await dialog.findByRole("checkbox", { name: "Alice" });
    fireEvent.click(dialog.getByRole("radio", { name: /remove history/ }));
    fireEvent.click(dialog.getByRole("button", { name: /remove history/ }));
    await waitFor(() => expect(screen.queryByTestId("disconnect-dialog")).toBeNull());
    expect(callsTo(fetchMock, "POST", "/chat/history").map((call) => JSON.parse(String(call[1]?.body)).ids)).toEqual([[2]]);
    expect(callsTo(fetchMock, "DELETE", "/chat/bridges/whatsapp/logins/4670000000")).toHaveLength(1);
    expect(toast.error).not.toHaveBeenCalledWith(expect.stringContaining("Could not remove the account"));
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Add WhatsApp account" })));
  });

  it("only preselects private matches and retries failed rooms without logging out twice", async () => {
    const { fetchMock } = setup();
    fireEvent.click(await screen.findByRole("button", { name: "Remove +46 70 000 00 00" }));
    const dialog = within(await screen.findByRole("dialog"));
    const book = await dialog.findByRole("checkbox", { name: /Book club/ }) as HTMLInputElement;
    expect((dialog.getByRole("radio", { name: /keep history/ }) as HTMLInputElement).checked).toBe(true);
    fireEvent.click(dialog.getByRole("radio", { name: /remove history/ }));
    expect(book.checked).toBe(false);
    expect((dialog.getByRole("checkbox", { name: /Bob/ }) as HTMLInputElement).checked).toBe(false);
    // The network's only login: a portal without a receiver is shown as its, not as an unknown account.
    expect(dialog.getByRole("checkbox", { name: /Bob/ }).closest("label")?.textContent).toBe("Bob+46 70 000 00 00");
    expect((dialog.getByRole("checkbox", { name: "Alice" }) as HTMLInputElement).checked).toBe(true);
    fireEvent.click(book);
    fireEvent.click(dialog.getByRole("button", { name: /remove history/ }));
    // The account is disconnected by now: the way out is Close, not Cancel.
    await waitFor(() => expect(dialog.getAllByRole("button", { name: "Close" }).some((b) => b.textContent === "Close")).toBe(true));
    expect(dialog.queryByRole("button", { name: "Cancel" })).toBeNull();
    fireEvent.click(await dialog.findByRole("button", { name: "Try again" }));
    await waitFor(() => expect(callsTo(fetchMock, "POST", "/chat/history")).toHaveLength(2));
    expect(callsTo(fetchMock, "POST", "/chat/history").map((call) => JSON.parse(String(call[1]?.body)).ids)).toEqual([[1, 2], [1]]);
    expect(callsTo(fetchMock, "DELETE", "/chat/bridges/whatsapp/logins/4670000000")).toHaveLength(1);
  });

  it("adds an account by QR code, following new codes live, to the end", async () => {
    const { fetchMock, push } = setup();
    const dialog = await openDialog();
    expect(within(dialog).getByText(/does not officially allow/)).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: /QR code/ }));

    const code = await screen.findByTestId("bridge-qr");
    expect(code.dataset.value).toBe("2@first-code");
    expect(code.querySelector("svg")).toBeTruthy();
    expect(JSON.parse(String(callsTo(fetchMock, "POST", "/chat/bridges/whatsapp/login")[0][1]?.body))).toEqual({ flow: "qr" });

    push(qr("2@second-code"));
    await waitFor(() => expect(screen.getByTestId("bridge-qr").dataset.value).toBe("2@second-code"));

    push({ type: "complete", step_id: "fi.mau.whatsapp.complete" });
    expect(await screen.findByText(/WhatsApp is connected/)).toBeTruthy();

    // Done after the end: nothing to cancel.
    fireEvent.click(screen.getByRole("button", { name: "Done" }));
    await waitFor(() => expect(screen.queryByTestId("bridge-login-dialog")).toBeNull());
    expect(callsTo(fetchMock, "DELETE", "/chat/bridges/whatsapp/login/login-1")).toHaveLength(0);
  });

  it("adds an account by pairing code, and shows a failure", async () => {
    const { fetchMock, push } = setup();
    const dialog = await openDialog();
    fireEvent.click(within(dialog).getByRole("button", { name: /Pairing code/ }));

    const phone = await screen.findByLabelText("Phone number");
    fireEvent.change(phone, { target: { value: "not a number" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect(screen.getByText("Check what you entered")).toBeTruthy();
    expect(callsTo(fetchMock, "POST", "/chat/bridges/whatsapp/login/login-1/input")).toHaveLength(0);

    fireEvent.change(phone, { target: { value: "+46700000001" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect((await screen.findByTestId("bridge-code")).textContent).toBe("ABCD-EFGH");
    expect(JSON.parse(String(callsTo(fetchMock, "POST", "/chat/bridges/whatsapp/login/login-1/input")[0][1]?.body))).toEqual({
      phone_number: "+46700000001",
    });

    push({ type: "error", errcode: "M_TIMEOUT", error: "Pairing timed out" });
    expect((await screen.findByRole("alert")).textContent).toBe("Sign-in failed: Pairing timed out");
    // Try again goes back to choosing a method.
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(await screen.findByText("How do you want to sign in?")).toBeTruthy();
  });

  it("says when a method is not supported and cancels the sign-in on close", async () => {
    const { fetchMock, push } = setup();
    const dialog = await openDialog();
    fireEvent.click(within(dialog).getByRole("button", { name: /QR code/ }));
    await screen.findByTestId("bridge-qr");
    push({ type: "cookies", step_id: "cookies" });
    expect(await screen.findByText(/not supported in Rave yet/)).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(callsTo(fetchMock, "DELETE", "/chat/bridges/whatsapp/login/login-1")).toHaveLength(1));
  });

  it("saves how long media are kept", async () => {
    const { fetchMock } = setup();
    const group = await screen.findByRole("group", { name: "Keep media" });
    expect(within(group).getByRole("button", { name: "90 days" }).getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(within(group).getByRole("button", { name: "Always" }));
    await waitFor(() => expect(callsTo(fetchMock, "PUT", "/settings/display")).toHaveLength(1));
    expect(JSON.parse(String(callsTo(fetchMock, "PUT", "/settings/display")[0][1]?.body))).toEqual({ chat_media_retention: "forever" });
  });

  it("saves the message layout", async () => {
    const { fetchMock } = setup();
    const group = await screen.findByRole("group", { name: "Message layout" });
    expect(within(group).getByRole("button", { name: "Automatic (per network)" }).getAttribute("aria-pressed")).toBe("true");
    fireEvent.click(within(group).getByRole("button", { name: "Compact" }));
    await waitFor(() => expect(callsTo(fetchMock, "PUT", "/settings/display")).toHaveLength(1));
    expect(JSON.parse(String(callsTo(fetchMock, "PUT", "/settings/display")[0][1]?.body))).toEqual({ chat_layout: "compact" });
  });

  it("turns chat notifications off per network and overall", async () => {
    const { fetchMock } = setup();
    const section = await screen.findByRole("switch", { name: "Notifications from Signal" });
    expect(screen.getByRole("switch", { name: "Notifications from WhatsApp" }).getAttribute("aria-checked")).toBe("true");
    expect(screen.getByRole("switch", { name: "Notifications from Other Matrix chats" })).toBeTruthy();
    fireEvent.click(section);
    await waitFor(() => expect(callsTo(fetchMock, "PUT", "/settings/notifications")).toHaveLength(1));
    expect(JSON.parse(String(callsTo(fetchMock, "PUT", "/settings/notifications")[0][1]?.body))).toEqual({ chat_muted_networks: ["signal"] });
    await waitFor(() => expect(screen.getByRole("switch", { name: "Notifications from Signal" }).getAttribute("aria-checked")).toBe("false"));

    fireEvent.click(screen.getByRole("switch", { name: "New chat message notifications" }));
    await waitFor(() => expect(callsTo(fetchMock, "PUT", "/settings/notifications")).toHaveLength(2));
    expect(JSON.parse(String(callsTo(fetchMock, "PUT", "/settings/notifications")[1][1]?.body))).toEqual({ chat_enabled: false });
    await waitFor(() => expect((screen.getByRole("switch", { name: "Notifications from WhatsApp" }) as HTMLButtonElement).disabled).toBe(true));
  });

  it("turns notifications off for one of a network's logins", async () => {
    const second = { id: "4670000001", name: "+46 70 000 00 01", state: "CONNECTED", mute_key: "whatsapp:4670000001" };
    const { fetchMock } = setup([{ ...WHATSAPP, logins: [...WHATSAPP.logins!, second] }, SIGNAL]);
    const toggle = await screen.findByRole("switch", { name: "Notifications from +46 70 000 00 01 (WhatsApp)" });
    expect(screen.getByRole("switch", { name: "Notifications from +46 70 000 00 00 (WhatsApp)" }).getAttribute("aria-checked")).toBe("true");
    fireEvent.click(toggle);
    await waitFor(() => expect(callsTo(fetchMock, "PUT", "/settings/notifications")).toHaveLength(1));
    expect(JSON.parse(String(callsTo(fetchMock, "PUT", "/settings/notifications")[0][1]?.body))).toEqual({ chat_muted_logins: ["whatsapp:4670000001"] });
    await waitFor(() => expect(screen.getByRole("switch", { name: "Notifications from +46 70 000 00 01 (WhatsApp)" }).getAttribute("aria-checked")).toBe("false"));
  });

  it("lists the muted chats, snoozed first, and unmutes them", async () => {
    const { fetchMock } = setup();
    const list = await screen.findByTestId("chat-muted-list");
    const rows = within(list).getAllByTestId("chat-muted-room");
    // Not the chat set to every message, nor one that is mentions only by default.
    expect(rows.map((r) => r.querySelector(".truncate")?.textContent)).toEqual(["Book club", "Neighbours", "Football club"]);
    expect(within(rows[0]).getByText(/^Muted until /)).toBeTruthy();
    expect(within(rows[1]).getByText("Off")).toBeTruthy();
    expect(within(rows[2]).getByText("Mentions and replies only")).toBeTruthy();

    fireEvent.click(within(rows[0]).getByRole("button", { name: "Unmute Book club" }));
    await waitFor(() => expect(callsTo(fetchMock, "PUT", "/chat/rooms/!nap/notify")).toHaveLength(1));
    expect(JSON.parse(String(callsTo(fetchMock, "PUT", "/chat/rooms/!nap/notify")[0][1]?.body))).toEqual({ unsnooze: true });
    fireEvent.click(within(rows[1]).getByRole("button", { name: "Unmute Neighbours" }));
    await waitFor(() => expect(callsTo(fetchMock, "PUT", "/chat/rooms/!quiet/notify")).toHaveLength(1));
    expect(JSON.parse(String(callsTo(fetchMock, "PUT", "/chat/rooms/!quiet/notify")[0][1]?.body))).toEqual({ level: "all" });
    await waitFor(() => expect(within(screen.getByTestId("chat-muted-list")).getAllByTestId("chat-muted-room")).toHaveLength(1));
  });
});

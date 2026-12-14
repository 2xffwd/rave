import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ChatPanel } from "../ChatPanel";
import { useChatNewStore } from "@/stores/useChatNewStore";
import { useUiStore } from "@/stores/useUiStore";
import { CHAT_ON, callsTo, json, stubChatServer } from "@/test/chatServer";
import { closesOnEscape, expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";

vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => true }));
const toast = vi.hoisted(() => Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn() }));
vi.mock("sonner", () => ({ toast }));

const ROOM = (id: string, name: string) => ({ id, name, network: null, ts: 1, unread: 0, notifications: 0, members: 2, account: "main", homeserver: "chat.example.com" });

const BRIDGES = {
  user_id: "@alice:chat.example.com",
  bridges: [
    {
      id: "whatsapp",
      name: "WhatsApp",
      network: "whatsapp",
      login_flows: [],
      logins: [{ id: "46700000000", name: "+46 70 000 00 00", state: "CONNECTED" }],
      active_login: null,
    },
  ],
};

function renderPanel(routes: Record<string, (body: unknown) => Response | undefined>, rooms: unknown[] = []) {
  let listed = rooms;
  const fetchMock = stubChatServer({
    "GET /chat/state": () => json(200, CHAT_ON),
    "GET /chat/rooms": () => json(200, { rooms: listed, invite_list: [] }),
    "GET /chat/bridges": () => json(200, BRIDGES),
    ...routes,
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <ChatPanel />
    </QueryClientProvider>,
  );
  return { fetchMock, list: (r: unknown[]) => (listed = r) };
}

beforeEach(() => {
  useUiStore.setState({ viewMode: "chat", chatRoomId: null, settingsTab: "" });
  useChatNewStore.setState({ dialog: null });
  toast.mockClear();
});
afterEach(() => vi.unstubAllGlobals());

describe("Chat ☰: new chat and join by address", () => {
  it("the drawer offers both and opens the dialogs", async () => {
    renderPanel({});
    fireEvent.click(await screen.findByRole("button", { name: "Open menu" }));
    fireEvent.click(within(screen.getByRole("dialog", { name: "Chat" })).getByRole("button", { name: "Join by address" }));
    expect(await screen.findByTestId("chat-join-dialog")).toBeTruthy();
    expect(useChatNewStore.getState().dialog).toBe("join");
  });

  it("both are modal dialogs: named, focus on the field and trapped, Escape closes", async () => {
    renderPanel({});
    for (const [kind, name] of [
      ["join", "Join by address"],
      ["new", "New chat"],
    ] as const) {
      useChatNewStore.setState({ dialog: kind });
      const dialog = await screen.findByRole("dialog", { name });
      await waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));
      expect(document.activeElement?.tagName).toBe("INPUT");
      expectModalDialog(dialog, { name });
      expectFocusTrapped(dialog);
      await expectNoAxeViolations(dialog);
      await closesOnEscape(dialog);
      expect(useChatNewStore.getState().dialog).toBeNull();
    }
  });
});

describe("Join by address", () => {
  it("looks the address up, shows the room and joins it, then opens it", async () => {
    const { fetchMock, list } = renderPanel({
      "POST /chat/address": () =>
        json(200, { room: "!dev:chat.example.com", alias: "#dev:chat.example.com", name: "Dev talk", topic: "All things dev", avatar: null, members: 12, join_rule: "public", state: null, is_space: false, is_board: false, action: "join", account: "main" }),
      "POST /chat/address/join": () => {
        list([ROOM("!dev:chat.example.com", "Dev talk")]);
        return json(200, { room: "!dev:chat.example.com", joined: true, account: "main" });
      },
    });
    useChatNewStore.setState({ dialog: "join" });
    const dialog = await screen.findByTestId("chat-join-dialog");
    fireEvent.change(within(dialog).getByTestId("chat-join-address"), { target: { value: "#dev:chat.example.com" } });
    fireEvent.click(within(dialog).getByTestId("chat-join-lookup"));
    const preview = await screen.findByTestId("chat-join-preview");
    expect(within(preview).getByText("Dev talk")).toBeTruthy();
    expect(within(preview).getByText(/12 members/)).toBeTruthy();
    expect(callsTo(fetchMock, "POST", "/chat/address")[0][1]?.body).toBe(JSON.stringify({ address: "#dev:chat.example.com" }));

    fireEvent.click(within(preview).getByTestId("chat-join-confirm"));
    await waitFor(() => expect(useUiStore.getState().chatRoomId).toBe("!dev:chat.example.com"));
    await waitFor(() => expect(screen.queryByTestId("chat-join-dialog")).toBeNull());
    expect(JSON.parse(String(callsTo(fetchMock, "POST", "/chat/address/join")[0][1]?.body))).toEqual({ address: "#dev:chat.example.com", account: "main" });
  });

  it("explains a remote address on the internal server and an invite-only room", async () => {
    let remote = true;
    renderPanel({
      "POST /chat/address": () =>
        remote
          ? json(422, { error: { code: "CHAT_ADDRESS_REMOTE", message: "no", status: 422 } })
          : json(200, { room: "!p:chat.example.com", alias: null, name: "Private", topic: null, avatar: null, members: 3, join_rule: "invite", state: null, is_space: false, is_board: false, action: "closed", account: "main" }),
    });
    useChatNewStore.setState({ dialog: "join" });
    const dialog = await screen.findByTestId("chat-join-dialog");
    fireEvent.change(within(dialog).getByTestId("chat-join-address"), { target: { value: "#matrix:example.org" } });
    fireEvent.click(within(dialog).getByTestId("chat-join-lookup"));
    expect((await screen.findByTestId("chat-join-error")).textContent).toMatch(/not connected to other Matrix servers/);

    remote = false;
    fireEvent.change(within(dialog).getByTestId("chat-join-address"), { target: { value: "!p:chat.example.com" } });
    fireEvent.click(within(dialog).getByTestId("chat-join-lookup"));
    const preview = await screen.findByTestId("chat-join-preview");
    expect(within(preview).getByText(/Only invited people/)).toBeTruthy();
    expect((within(preview).getByTestId("chat-join-confirm") as HTMLButtonElement).disabled).toBe(true);
  });
});

describe("Join by address: rooms the user is in, and task boards", () => {
  const PREVIEW = (over: Record<string, unknown>) => ({
    room: "!b:matrix.org",
    alias: null,
    name: "Sprint",
    topic: null,
    avatar: null,
    members: 2,
    join_rule: "invite",
    state: null,
    is_space: false,
    is_board: false,
    action: "join",
    account: "external",
    ...over,
  });
  const lookUp = async () => {
    const dialog = await screen.findByTestId("chat-join-dialog");
    fireEvent.change(within(dialog).getByTestId("chat-join-address"), { target: { value: "https://matrix.to/#/!b:matrix.org?via=matrix.org" } });
    fireEvent.click(within(dialog).getByTestId("chat-join-lookup"));
    return screen.findByTestId("chat-join-preview");
  };
  const confirm = (preview: HTMLElement) => within(preview).getByTestId("chat-join-confirm") as HTMLButtonElement;

  beforeEach(() => useUiStore.setState({ taskListId: null, taskId: null }));

  it("an invite-only chat the user is in opens, without the invite-only note", async () => {
    const { list } = renderPanel({
      "POST /chat/address": () => json(200, PREVIEW({ state: "joined", action: "open" })),
      "POST /chat/address/join": () => {
        list([ROOM("!b:matrix.org", "Sprint")]);
        return json(200, { room: "!b:matrix.org", joined: true, account: "external" });
      },
    });
    useChatNewStore.setState({ dialog: "join" });
    const preview = await lookUp();
    expect(within(preview).queryByText(/Only invited people/)).toBeNull();
    expect(confirm(preview).disabled).toBe(false);
    expect(confirm(preview).textContent).toBe("Open");
    fireEvent.click(confirm(preview));
    await waitFor(() => expect(useUiStore.getState().chatRoomId).toBe("!b:matrix.org"));
  });

  it("a board the user is on says so and opens its list under Tasks", async () => {
    const { fetchMock } = renderPanel({
      "POST /chat/address": () => json(200, PREVIEW({ state: "joined", is_board: true, action: "open_board" })),
      "POST /chat/address/join": () => json(200, { room: "!b:matrix.org", joined: true, account: "external", board: true, list: { id: 42, name: "Sprint" } }),
    });
    useChatNewStore.setState({ dialog: "join" });
    const preview = await lookUp();
    expect(within(preview).getByTestId("chat-join-note").textContent).toMatch(/shared task board you are on/);
    expect(within(preview).queryByText(/Only invited people/)).toBeNull();
    expect(confirm(preview).textContent).toBe("Open in Tasks");
    fireEvent.click(confirm(preview));
    await waitFor(() => expect(useUiStore.getState().viewMode).toBe("tasks"));
    expect(useUiStore.getState().taskListId).toBe(42);
    expect(useUiStore.getState().chatRoomId).toBeNull();
    // A board the user was on already: nothing new to tell.
    expect(toast).not.toHaveBeenCalled();
    expect(JSON.parse(String(callsTo(fetchMock, "POST", "/chat/address/join")[0][1]?.body))).toEqual({
      address: "https://matrix.to/#/!b:matrix.org?via=matrix.org",
      account: "external",
    });
  });

  it("a board invitation is accepted as a board", async () => {
    renderPanel({
      "POST /chat/address": () => json(200, PREVIEW({ state: "invited", is_board: true, action: "accept_board" })),
      "POST /chat/address/join": () => json(200, { room: "!b:matrix.org", joined: true, account: "external", board: true, list: { id: 7, name: "Sprint" }, board_joined: true }),
    });
    useChatNewStore.setState({ dialog: "join" });
    const preview = await lookUp();
    expect(within(preview).getByTestId("chat-join-note").textContent).toMatch(/invited to/);
    expect(confirm(preview).textContent).toBe("Join board");
    fireEvent.click(confirm(preview));
    await waitFor(() => expect(useUiStore.getState().taskListId).toBe(7));
    expect(useUiStore.getState().viewMode).toBe("tasks");
    expect(toast).toHaveBeenCalledWith("\u201cSprint\u201d is now under Tasks", expect.anything());
  });

  it("an invite-only board the user is not on asks for the owner's invitation", async () => {
    renderPanel({ "POST /chat/address": () => json(200, PREVIEW({ is_board: true, action: "closed_board" })) });
    useChatNewStore.setState({ dialog: "join" });
    const preview = await lookUp();
    expect(within(preview).getByTestId("chat-join-note").textContent).toMatch(/Ask the board's owner to invite you/);
    expect(within(preview).queryByText(/Only invited people can join this chat/)).toBeNull();
    expect(confirm(preview).disabled).toBe(true);
  });
});

describe("New chat", () => {
  it("finds a Matrix person and opens the one-to-one chat", async () => {
    const { fetchMock, list } = renderPanel({
      "POST /chat/people": () => json(200, { people: [{ id: "@bo:chat.example.com", mxid: "@bo:chat.example.com", name: "Bo", avatar: null }], account: "main" }),
      "POST /chat/new": () => {
        list([ROOM("!dm:chat.example.com", "Bo")]);
        return json(200, { room: "!dm:chat.example.com", created: true, joined: true, failed: 0 });
      },
    });
    useChatNewStore.setState({ dialog: "new" });
    const dialog = await screen.findByTestId("chat-new-dialog");
    // Matrix on this server first, the WhatsApp login after it.
    await waitFor(async () => expect((await within(dialog).findByTestId("chat-new-target")).querySelectorAll("option")).toHaveLength(2));
    fireEvent.change(within(dialog).getByTestId("chat-new-search"), { target: { value: "bo" } });
    fireEvent.click(await within(dialog).findByRole("option", { name: /Bo/ }));
    const start = within(dialog).getByTestId("chat-new-start");
    expect(start.textContent).toBe("Start chat");
    fireEvent.click(start);
    await waitFor(() => expect(useUiStore.getState().chatRoomId).toBe("!dm:chat.example.com"));
    expect(JSON.parse(String(callsTo(fetchMock, "POST", "/chat/new")[0][1]?.body))).toEqual({ account: "main", people: ["@bo:chat.example.com"] });
  });

  it("on a network, picks contacts into a named group through the login", async () => {
    const { fetchMock, list } = renderPanel({
      "GET /chat/bridges/whatsapp/capabilities": () =>
        json(200, { search: false, contacts: true, lookup: { phone: true, email: false, username: false }, dm: true, group: { type: "group", min: 1, max: 255, name: true, name_required: true } }),
      "POST /chat/bridges/whatsapp/people": () =>
        json(200, {
          source: "contacts",
          login_id: "46700000000",
          people: [
            { id: "46700000002", mxid: "@whatsapp_46700000002:chat.example.com", name: "Bo Example", avatar: null, identifiers: ["tel:+46700000002"] },
            { id: "46700000003", mxid: null, name: "Cy Example", avatar: null, identifiers: ["tel:+46700000003"] },
          ],
        }),
      "POST /chat/bridges/whatsapp/chats": () => {
        list([ROOM("!group:chat.example.com", "Trip")]);
        return json(200, { room: "!group:chat.example.com", created: true, joined: true, failed: 0 });
      },
    });
    useChatNewStore.setState({ dialog: "new" });
    const dialog = await screen.findByTestId("chat-new-dialog");
    const select = await within(dialog).findByTestId("chat-new-target");
    await waitFor(() => expect(select.querySelectorAll("option")).toHaveLength(2));
    fireEvent.change(select, { target: { value: "bridge:whatsapp:46700000000" } });
    fireEvent.click(await within(dialog).findByRole("option", { name: /Bo Example/ }));
    fireEvent.click(within(dialog).getByRole("option", { name: /Cy Example/ }));
    const start = within(dialog).getByTestId("chat-new-start") as HTMLButtonElement;
    expect(start.textContent).toBe("Start group with 2");
    // The network needs a name.
    expect(start.disabled).toBe(true);
    fireEvent.change(within(dialog).getByTestId("chat-new-name"), { target: { value: "Trip" } });
    fireEvent.click(start);
    await waitFor(() => expect(useUiStore.getState().chatRoomId).toBe("!group:chat.example.com"));
    expect(JSON.parse(String(callsTo(fetchMock, "POST", "/chat/bridges/whatsapp/chats")[0][1]?.body))).toEqual({
      login_id: "46700000000",
      people: [{ id: "46700000002", mxid: "@whatsapp_46700000002:chat.example.com" }, { id: "46700000003" }],
      name: "Trip",
    });
  });

  it("says when a network cannot start groups from here", async () => {
    renderPanel({
      "GET /chat/bridges/whatsapp/capabilities": () =>
        json(200, { search: true, contacts: false, lookup: { phone: false, email: false, username: false }, dm: true, group: null }),
      "POST /chat/bridges/whatsapp/people": () =>
        json(200, { source: "search", login_id: "46700000000", people: [{ id: "u1", mxid: null, name: "Bo", avatar: null }, { id: "u2", mxid: null, name: "Cy", avatar: null }] }),
    });
    useChatNewStore.setState({ dialog: "new" });
    const dialog = await screen.findByTestId("chat-new-dialog");
    const select = await within(dialog).findByTestId("chat-new-target");
    await waitFor(() => expect(select.querySelectorAll("option")).toHaveLength(2));
    fireEvent.change(select, { target: { value: "bridge:whatsapp:46700000000" } });
    fireEvent.change(within(dialog).getByTestId("chat-new-search"), { target: { value: "b" } });
    fireEvent.click(await within(dialog).findByRole("option", { name: /Bo/ }));
    expect(await within(dialog).findByText("This network cannot start groups from here.")).toBeTruthy();
    // A second person replaces the first.
    fireEvent.click(within(dialog).getByRole("option", { name: /Cy/ }));
    expect(within(dialog).getByRole("option", { name: /Cy/ }).getAttribute("aria-selected")).toBe("true");
    expect(within(dialog).getByRole("option", { name: /Bo/ }).getAttribute("aria-selected")).toBe("false");
  });
});

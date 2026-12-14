import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { toast } from "sonner";
import { ChatSettings } from "../ChatSettings";
import { Invites } from "@/components/chat/Invites";
import { CHAT_ON, callsTo, json, stubChatServer } from "@/test/chatServer";
import type { ChatCryptoState, ChatDiscovery, ChatState, ChatVerification } from "@/types/chat";
import { closesOnEscape, expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

const EXTERNAL_MODE: ChatState = {
  mode: "external",
  server_name: null,
  connected: false,
  user_id: null,
  bridges_available: false,
  external_available: true,
  external: null,
};

const DISCOVERY: ChatDiscovery = {
  homeserver: "https://matrix-client.example.org/",
  server_name: "example.org",
  oauth: { issuer: "https://account.example.org/", device_code: true, registration: true },
  password: true,
  sliding_sync: true,
  oauth_redirect: true,
};

const CONNECTED: ChatState = {
  ...CHAT_ON,
  external_available: true,
  external: {
    user_id: "@anna:example.org",
    device_id: "RAVEDEV",
    homeserver: "https://matrix-client.example.org/",
    server_name: "example.org",
    auth: "oauth",
    token_rejected: false,
  },
};

const UNVERIFIED: ChatCryptoState = {
  recovery: "Incomplete",
  cross_signing: { has_master: false, has_self_signing: false, has_user_signing: false },
  // As the server reports a new device: the SDK trusts its own device, but
  // it is not cross-signed, so other clients see it as unverified.
  device_verified: true,
  device_cross_signed_by_owner: false,
  backup_state: "Unknown",
  backup_on_server: true,
  identity: true,
  device_id: "RAVEDEV",
};

function renderSettings() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <ChatSettings />
    </QueryClientProvider>,
  );
  return client;
}

afterEach(() => {
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

describe("Settings → Chat → Your Matrix account", () => {
  it("shows the trust wording and connects with a password on a server without bridges", async () => {
    const fetchMock = stubChatServer({
      "GET /chat/state": () => json(200, EXTERNAL_MODE),
      "POST /chat/connect/discover": () => json(200, DISCOVERY),
      "POST /chat/connect/password": () => json(200, { user_id: "@anna:example.org" }),
    });
    renderSettings();
    // No internal "turn on chat" row on a server without its own chat server.
    expect((await screen.findByTestId("matrix-trust")).textContent).toContain("Rave will be one of your Matrix devices.");
    expect(screen.queryByRole("button", { name: "Turn on chat" })).toBeNull();

    fireEvent.click(screen.getByTestId("matrix-connect"));
    const dialog = await screen.findByTestId("matrix-connect-dialog");
    expect(within(dialog).getByTestId("matrix-trust").textContent).toContain("recovery key");
    fireEvent.change(within(dialog).getByLabelText("Matrix ID or server"), { target: { value: "@anna:example.org" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Continue" }));
    await within(dialog).findByTestId("matrix-methods");
    expect(callsTo(fetchMock, "POST", "/chat/connect/discover")[0][1]?.body).toBe(JSON.stringify({ server: "@anna:example.org" }));
    expect(within(dialog).getByRole("button", { name: "Sign in with example.org" })).toBeTruthy();
    expect(within(dialog).getByRole("button", { name: "Sign in with a code" })).toBeTruthy();

    // The Matrix ID is the user name to start with.
    expect((within(dialog).getByLabelText("User name or Matrix ID") as HTMLInputElement).value).toBe("@anna:example.org");
    fireEvent.change(within(dialog).getByLabelText("Password"), { target: { value: "secret" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Sign in" }));
    await waitFor(() => expect(callsTo(fetchMock, "POST", "/chat/connect/password")).toHaveLength(1));
    expect(JSON.parse(String(callsTo(fetchMock, "POST", "/chat/connect/password")[0][1]?.body))).toEqual({
      homeserver: DISCOVERY.homeserver,
      user: "@anna:example.org",
      password: "secret",
    });
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith("Matrix account connected"));
  });

  it("the connect dialog is a modal dialog: focus trapped, axe-clean, Escape gives focus back", async () => {
    stubChatServer({ "GET /chat/state": () => json(200, EXTERNAL_MODE) });
    renderSettings();
    const opener = await screen.findByTestId("matrix-connect");
    opener.focus();
    fireEvent.click(opener);
    const dialog = await screen.findByTestId("matrix-connect-dialog");
    await waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));
    expectModalDialog(dialog, { name: dialog.querySelector("h2")!.textContent! });
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    await closesOnEscape(dialog, opener);
  });

  it("does not send the browser to a sign-in address that is not http(s)", async () => {
    const assign = vi.fn();
    vi.stubGlobal("location", { ...window.location, assign });
    stubChatServer({
      "GET /chat/state": () => json(200, EXTERNAL_MODE),
      "POST /chat/connect/discover": () => json(200, DISCOVERY),
      "POST /chat/connect/oauth/start": () => json(200, { url: "javascript:alert(1)" }),
    });
    renderSettings();
    fireEvent.click(await screen.findByTestId("matrix-connect"));
    const dialog = await screen.findByTestId("matrix-connect-dialog");
    fireEvent.change(within(dialog).getByLabelText("Matrix ID or server"), { target: { value: "example.org" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Continue" }));
    await within(dialog).findByTestId("matrix-methods");
    fireEvent.click(within(dialog).getByRole("button", { name: "Sign in with example.org" }));
    await waitFor(() => expect(toast.error).toHaveBeenCalled());
    expect(assign).not.toHaveBeenCalled();
    vi.unstubAllGlobals();
  });

  it("says when the server lacks sliding sync, and hides browser sign-in without https", async () => {
    stubChatServer({
      "GET /chat/state": () => json(200, EXTERNAL_MODE),
      "POST /chat/connect/discover": (body) =>
        json(200, (body as { server: string }).server === "old.example.org" ? { ...DISCOVERY, sliding_sync: false } : { ...DISCOVERY, oauth_redirect: false }),
    });
    renderSettings();
    fireEvent.click(await screen.findByTestId("matrix-connect"));
    const dialog = await screen.findByTestId("matrix-connect-dialog");
    fireEvent.change(within(dialog).getByLabelText("Matrix ID or server"), { target: { value: "old.example.org" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Continue" }));
    expect(await within(dialog).findByText(/does not support the sync Rave needs/)).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: "Back" }));
    fireEvent.change(within(dialog).getByLabelText("Matrix ID or server"), { target: { value: "example.org" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Continue" }));
    await within(dialog).findByTestId("matrix-methods");
    expect(within(dialog).queryByRole("button", { name: "Sign in with example.org" })).toBeNull();
    expect(within(dialog).getByRole("button", { name: "Sign in with a code" })).toBeTruthy();
  });

  it("signs in with a code and waits for the approval", async () => {
    let polls = 0;
    const fetchMock = stubChatServer({
      "GET /chat/state": () => json(200, EXTERNAL_MODE),
      "POST /chat/connect/discover": () => json(200, DISCOVERY),
      "POST /chat/connect/device-code": () =>
        json(200, {
          status: "pending",
          user_code: "ABCD-1234",
          verification_uri: "https://account.example.org/link",
          verification_uri_complete: "https://account.example.org/link?code=ABCD-1234",
          expires_at: Date.now() + 600_000,
        }),
      "GET /chat/connect/device-code": () =>
        json(200, ++polls < 2 ? { status: "pending", user_code: "ABCD-1234", verification_uri: "https://account.example.org/link", verification_uri_complete: null, expires_at: 0 } : { status: "connected", user_id: "@anna:example.org" }),
    });
    renderSettings();
    fireEvent.click(await screen.findByTestId("matrix-connect"));
    const dialog = await screen.findByTestId("matrix-connect-dialog");
    fireEvent.change(within(dialog).getByLabelText("Matrix ID or server"), { target: { value: "example.org" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Continue" }));
    fireEvent.click(await within(dialog).findByRole("button", { name: "Sign in with a code" }));
    expect((await within(dialog).findByTestId("matrix-user-code")).textContent).toContain("ABCD-1234");
    expect(within(dialog).getByRole("link", { name: "Open the sign-in page" }).getAttribute("rel")).toBe("noopener noreferrer");
    await waitFor(() => expect(toast.success).toHaveBeenCalledWith("Matrix account connected"), { timeout: 6000 });
    expect(callsTo(fetchMock, "POST", "/chat/connect/device-code")[0][1]?.body).toBe(JSON.stringify({ server: DISCOVERY.homeserver }));
  }, 10_000);

  it("shows the connected account, unlocks with the recovery key and verifies with emoji", async () => {
    let verify: ChatVerification = { phase: "none" };
    const fetchMock = stubChatServer({
      "GET /chat/state": () => json(200, CONNECTED),
      "GET /chat/bridges": () => json(200, { user_id: CHAT_ON.user_id, bridges: [] }),
      "GET /settings/display": () => json(200, { chat_layout: "auto" }),
      "GET /chat/crypto/state?account=external": () => json(200, UNVERIFIED),
      "POST /chat/crypto/recover": () => json(200, { status: "ok" }),
      "GET /chat/crypto/verify?account=external": () => json(200, verify),
      "POST /chat/crypto/verify": (body) => {
        const action = (body as { action: string }).action;
        if (action === "start") verify = { phase: "waiting" };
        if (action === "confirm") verify = { phase: "done" };
        return json(200, verify);
      },
      "DELETE /chat/connect/external": () => json(200, { status: "ok" }),
    });
    renderSettings();
    expect(await screen.findByText("Connected as @anna:example.org")).toBeTruthy();
    expect(await screen.findByText("This device is not verified")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Enter recovery key" }));
    const rec = await screen.findByTestId("matrix-recovery-dialog");
    fireEvent.change(within(rec).getByLabelText("Recovery key or passphrase"), { target: { value: " EsTc aaaa bbbb " } });
    fireEvent.click(within(rec).getByRole("button", { name: "Unlock" }));
    await waitFor(() => expect(callsTo(fetchMock, "POST", "/chat/crypto/recover")).toHaveLength(1));
    expect(JSON.parse(String(callsTo(fetchMock, "POST", "/chat/crypto/recover")[0][1]?.body))).toEqual({
      recovery_key: "EsTc aaaa bbbb",
      account: "external",
    });
    await waitFor(() => expect(screen.queryByTestId("matrix-recovery-dialog")).toBeNull());

    fireEvent.click(screen.getByRole("button", { name: "Verify with another device" }));
    const dlg = await screen.findByTestId("matrix-verify-dialog");
    expect(await within(dlg).findByText(/accept the verification request/)).toBeTruthy();
    verify = {
      phase: "emoji",
      emoji: ["🐶", "🔑", "🎸", "🌵", "⚓", "🎅", "🚀"].map((symbol) => ({ symbol, description: "x" })),
      other_device: { device_id: "ELEMENT", name: "Element" },
    };
    expect((await within(dlg).findByTestId("matrix-emoji", undefined, { timeout: 3000 })).textContent).toContain("🐶");
    fireEvent.click(within(dlg).getByRole("button", { name: "They match" }));
    expect(await within(dlg).findByTestId("matrix-verify-done")).toBeTruthy();
    const actions = callsTo(fetchMock, "POST", "/chat/crypto/verify").map(([, init]) => JSON.parse(String(init?.body)));
    expect(actions).toEqual([
      { action: "start", account: "external" },
      { action: "confirm", account: "external" },
    ]);
  });

  it("offers to answer a request from another device", async () => {
    stubChatServer({
      "GET /chat/state": () => json(200, CONNECTED),
      "GET /chat/bridges": () => json(200, { user_id: CHAT_ON.user_id, bridges: [] }),
      "GET /settings/display": () => json(200, { chat_layout: "auto" }),
      "GET /chat/crypto/state?account=external": () => json(200, UNVERIFIED),
      "GET /chat/crypto/verify?account=external": () =>
        json(200, { phase: "incoming", other_device: { device_id: "ELEMENT", name: "Element on a phone" } }),
    });
    renderSettings();
    fireEvent.click(await within(await screen.findByTestId("matrix-incoming")).findByRole("button", { name: "Review" }));
    const dlg = await screen.findByTestId("matrix-verify-dialog");
    expect(await within(dlg).findByText("Element on a phone wants to verify Rave.")).toBeTruthy();
    expect(within(dlg).getByRole("button", { name: "Accept" })).toBeTruthy();
  });

  it("says how a browser sign-in ended", async () => {
    stubChatServer({ "GET /chat/state": () => json(200, EXTERNAL_MODE) });
    window.history.replaceState(null, "", "/mail?chat_connect=expired#/settings/chat");
    renderSettings();
    await waitFor(() => expect(toast.error).toHaveBeenCalledWith("The sign-in expired or was started in another browser. Try again."));
    expect(window.location.search).toBe("");
    expect(window.location.hash).toBe("#/settings/chat");
  });

  it("keeps an account connected before the server turned own accounts off, so it can be disconnected", async () => {
    stubChatServer({
      "GET /chat/state": () =>
        json(200, { ...CONNECTED, mode: "external", connected: false, user_id: null, external_available: false }),
      "GET /settings/display": () => json(200, { chat_layout: "auto" }),
      "GET /chat/crypto/state?account=external": () => json(200, UNVERIFIED),
      "GET /chat/crypto/verify?account=external": () => json(200, { phase: "none" }),
    });
    renderSettings();
    expect(await screen.findByRole("button", { name: "Disconnect" })).toBeTruthy();
    expect(screen.queryByTestId("matrix-connect")).toBeNull();
  });
});

describe("Invites", () => {
  it("accepts and declines", async () => {
    const fetchMock = stubChatServer({
      [`POST /chat/rooms/${encodeURIComponent("!r1:example.org")}/join`]: () => json(200, { status: "ok" }),
      [`POST /chat/rooms/${encodeURIComponent("!r2:example.org")}/leave`]: () => json(200, { status: "ok" }),
    });
    const client = new QueryClient();
    const inv = { name: null, inviter_name: "Bob", direct: false, account: "external" as const, homeserver: "example.org", network: "matrix" };
    render(
      <QueryClientProvider client={client}>
        <Invites
          invites={[
            { ...inv, id: "!r1:example.org", inviter: "@bob:example.org" },
            { ...inv, id: "!r2:example.org", inviter: "@carol:example.org", inviter_name: null },
          ]}
        />
      </QueryClientProvider>,
    );
    const rows = screen.getAllByTestId("chat-invite");
    expect(rows[0].textContent).toContain("From Bob");
    expect(within(rows[0]).getByTestId("network-badge").textContent).toContain("Matrix · example.org");
    fireEvent.click(within(rows[0]).getByRole("button", { name: "Join" }));
    fireEvent.click(within(rows[1]).getByRole("button", { name: "Decline" }));
    await waitFor(() => expect(callsTo(fetchMock, "POST", `/chat/rooms/${encodeURIComponent("!r2:example.org")}/leave`)).toHaveLength(1));
    expect(callsTo(fetchMock, "POST", `/chat/rooms/${encodeURIComponent("!r1:example.org")}/join`)).toHaveLength(1);
  });
});

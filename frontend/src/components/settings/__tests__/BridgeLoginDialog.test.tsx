import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BridgeLoginDialog } from "../BridgeLoginDialog";
import { callsTo, json, stubChatServer } from "@/test/chatServer";
import { installFakeBridge, type FakeBridge } from "@/test/fakeNativeBridge";
import { onAppMessage, resetAppCapabilities } from "@/lib/nativeBridge";
import type { BridgeLoginStatus, BridgeStep, ChatBridge } from "@/types/chat";
import { expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";

const bridge = (id: string, flows: { id: string; name: string }[]): ChatBridge => ({
  id,
  name: id,
  network: id,
  login_flows: flows.map((f) => ({ ...f, description: "" })),
  logins: [],
  active_login: null,
});

/** A bridge whose every flow starts with `first`; input answers with `next`. */
function setup(b: ChatBridge, first: BridgeStep, next: BridgeStep = { type: "complete", step_id: "done" }) {
  let current: BridgeLoginStatus | null = null;
  const base = `/chat/bridges/${b.id}/login`;
  const fetchMock = stubChatServer({
    [`POST ${base}`]: () => {
      current = { login_id: "login-1", step: first };
      return json(200, { ...first, login_id: "login-1" });
    },
    [`GET ${base}`]: () => json(200, current),
    [`POST ${base}/login-1/input`]: () => {
      current = { login_id: "login-1", step: next };
      return json(200, { ...next, login_id: "login-1" });
    },
    [`DELETE ${base}/login-1`]: () => json(200, { status: "ok" }),
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <BridgeLoginDialog bridge={b} onClose={() => {}} />
    </QueryClientProvider>,
  );
  return fetchMock;
}

const MESSENGER_COOKIES: BridgeStep = {
  type: "cookies",
  step_id: "fi.mau.meta.cookies",
  instructions: "Enter a JSON object with your cookies",
  cookies: {
    url: "https://www.messenger.example.com/?no_redirect=true",
    fields: ["xs", "c_user", "datr"].map((n) => ({
      id: n,
      required: true,
      sources: [{ type: "cookie", name: n, cookie_domain: "messenger.example.com" }],
    })),
  },
};

afterEach(() => vi.unstubAllGlobals());

/** Google Messages' cookie step (the test's own made-up host). */
const GMESSAGES_COOKIES: BridgeStep = {
  type: "cookies",
  step_id: "fi.mau.gmessages.cookies",
  cookies: {
    url: "https://accounts.example.com/AccountChooser",
    fields: ["SID", "HSID", "SSID", "OSID", "APISID", "SAPISID"].map((n) => ({
      id: n,
      required: true,
      sources: [{ type: "cookie", name: n, cookie_domain: "example.com" }],
    })),
  },
};

/** Slack's token step as mautrix-slack sends it (the test's own made-up host). */
const SLACK_TOKEN_STEP: BridgeStep = {
  type: "cookies",
  step_id: "fi.mau.slack.login.auth_token",
  cookies: {
    url: "https://app.slack.example.com/",
    extract_js: "new Promise((r) => r({}))",
    fields: [
      { id: "auth_token", required: true, pattern: "^xoxc-.+$", sources: [{ type: "special", name: "fi.mau.slack.auth_token" }, { type: "request_body", name: "token", request_url_regex: "^https://.+?\\.slack\\.com/api/.+$" }] },
      { id: "cookie_token", required: true, pattern: "^xoxd-[a-zA-Z0-9/+=]+$", sources: [{ type: "cookie", name: "d", cookie_domain: "slack.com" }] },
    ],
  },
};

/** The Android app around the page: says it can sign in, and is listened to. */
function inApp(bridgeLogin = true): { app: FakeBridge; off: () => void } {
  const app = installFakeBridge();
  const off = onAppMessage(() => {});
  app.send({ type: "capabilities", bridge_login: bridgeLogin });
  return { app, off };
}

describe("BridgeLoginDialog in the Android app", () => {
  let env: { app: FakeBridge; off: () => void } | null = null;
  afterEach(() => {
    env?.off();
    env?.app.remove();
    env = null;
    resetAppCapabilities();
  });

  it("signs in to Slack in the app and submits what the manual path would", async () => {
    env = inApp();
    const fetchMock = setup(bridge("slack", [{ id: "token", name: "Auth token & cookie" }]), SLACK_TOKEN_STEP);
    fireEvent.click(screen.getByRole("button", { name: /Auth token & cookie/ }));
    await screen.findByTestId("bridge-cookies-step");
    // The manual path stays below.
    expect(screen.getByTestId("bridge-slack-steps")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Sign in in the app" }));

    const sent = env.app.sent.find((m) => m.type === "bridge-login");
    expect(sent).toMatchObject({
      network: "slack",
      name: "Slack",
      url: "https://app.slack.example.com/",
      user_agent: null,
      extract_js: "new Promise((r) => r({}))",
      fields: SLACK_TOKEN_STEP.type === "cookies" ? SLACK_TOKEN_STEP.cookies?.fields : [],
    });
    expect(screen.getByTestId("bridge-app-status").textContent).toMatch(/Finish signing in/);
    // Another request's answer is not ours.
    env.app.send({ type: "bridge-login-result", id: "other", status: "ok", fields: { auth_token: "xoxc-0" } });
    // The app hands back the values as stored: the d cookie still URL-encoded.
    env.app.send({ type: "bridge-login-result", id: sent?.id, status: "ok", fields: { auth_token: "xoxc-123-456", cookie_token: "xoxd-AbC%2Bd%3D" } });

    await waitFor(() => expect(callsTo(fetchMock, "POST", "/chat/bridges/slack/login/login-1/input")).toHaveLength(1));
    // The same as the pasted cURL in the manual test above.
    expect(JSON.parse(String(callsTo(fetchMock, "POST", "/chat/bridges/slack/login/login-1/input")[0][1]?.body))).toEqual({
      auth_token: "xoxc-123-456",
      cookie_token: "xoxd-AbC+d=",
    });
  });

  it("fills in what the app found and asks for the rest", async () => {
    env = inApp();
    const fetchMock = setup(bridge("facebook", [{ id: "messenger", name: "messenger.com" }]), MESSENGER_COOKIES);
    fireEvent.click(screen.getByRole("button", { name: /messenger\.com/ }));
    await screen.findByTestId("bridge-cookies-step");
    fireEvent.click(screen.getByRole("button", { name: "Sign in in the app" }));
    const sent = env.app.sent.find((m) => m.type === "bridge-login");
    env.app.send({ type: "bridge-login-result", id: sent?.id, status: "ok", fields: { xs: "1%3Aab", c_user: "100" } });
    expect((await screen.findByTestId("bridge-app-status")).textContent).toMatch(/did not find everything/);
    expect(callsTo(fetchMock, "POST", "/chat/bridges/facebook/login/login-1/input")).toHaveLength(0);
    fireEvent.change(screen.getByLabelText("datr"), { target: { value: "d-1" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    await screen.findByTestId("bridge-login-complete");
    expect(JSON.parse(String(callsTo(fetchMock, "POST", "/chat/bridges/facebook/login/login-1/input")[0][1]?.body))).toEqual({
      xs: "1%3Aab",
      c_user: "100",
      datr: "d-1",
    });
  });

  it("says so when the sign-in in the app is cancelled", async () => {
    env = inApp();
    setup(bridge("slack", [{ id: "token", name: "Auth token & cookie" }]), SLACK_TOKEN_STEP);
    fireEvent.click(screen.getByRole("button", { name: /Auth token & cookie/ }));
    await screen.findByTestId("bridge-cookies-step");
    fireEvent.click(screen.getByRole("button", { name: "Sign in in the app" }));
    const sent = env.app.sent.find((m) => m.type === "bridge-login");
    env.app.send({ type: "bridge-login-result", id: sent?.id, status: "cancelled" });
    expect((await screen.findByTestId("bridge-app-status")).textContent).toMatch(/cancelled/);
  });

  it("solves Slack's captcha in the app", async () => {
    env = inApp();
    const fetchMock = setup(bridge("slack", [{ id: "email", name: "Email" }]), {
      type: "cookies",
      step_id: "fi.mau.slack.login.captcha",
      cookies: { url: "https://slack.example.com/", fields: [{ id: "captcha_token", required: true, sources: [] }] },
    });
    fireEvent.click(screen.getByRole("button", { name: /^Email/ }));
    fireEvent.click(await screen.findByRole("button", { name: "Sign in in the app" }));
    expect(screen.queryByTestId("bridge-captcha")).toBeNull();
    const sent = env.app.sent.find((m) => m.type === "bridge-login");
    env.app.send({ type: "bridge-login-result", id: sent?.id, status: "ok", fields: { captcha_token: "c-1" } });
    await waitFor(() => expect(callsTo(fetchMock, "POST", "/chat/bridges/slack/login/login-1/input")).toHaveLength(1));
    expect(JSON.parse(String(callsTo(fetchMock, "POST", "/chat/bridges/slack/login/login-1/input")[0][1]?.body))).toEqual({ captcha_token: "c-1" });
  });

  it("asks an older app to be updated, and outside the app only notes it", async () => {
    env = inApp(false);
    setup(bridge("slack", [{ id: "token", name: "Auth token & cookie" }]), SLACK_TOKEN_STEP);
    fireEvent.click(screen.getByRole("button", { name: /Auth token & cookie/ }));
    expect((await screen.findByTestId("bridge-app-note")).textContent).toMatch(/Update the Rave app/);
    expect(screen.queryByRole("button", { name: "Sign in in the app" })).toBeNull();
  });

  it("does not offer the app's sign-in for Google Messages (Google refuses WebViews)", async () => {
    env = inApp();
    setup(bridge("gmessages", [{ id: "google", name: "Google Account" }]), GMESSAGES_COOKIES);
    expect(screen.queryByTestId("bridge-app-tip")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /Google Account/ }));
    await screen.findByTestId("bridge-cookies-step");
    expect(screen.queryByRole("button", { name: "Sign in in the app" })).toBeNull();
    expect(screen.queryByTestId("bridge-app-note")).toBeNull();
  });
});

describe("BridgeLoginDialog outside the app", () => {
  it("has a small tip about the Android app on a desktop", async () => {
    setup(bridge("slack", [{ id: "token", name: "Auth token & cookie" }]), SLACK_TOKEN_STEP);
    fireEvent.click(screen.getByRole("button", { name: /Auth token & cookie/ }));
    expect((await screen.findByTestId("bridge-app-note")).textContent).toMatch(/Rave app for Android/);
    expect(screen.queryByRole("button", { name: "Sign in in the app" })).toBeNull();
  });
});

describe("BridgeLoginDialog", () => {
  it("marks a network with a known issue as beta in the title, and no other", () => {
    setup(bridge("gmessages", [{ id: "cookies", name: "Google account" }]), { type: "complete", step_id: "done" });
    const badge = within(screen.getByTestId("bridge-login-dialog")).getByTestId("network-beta-badge");
    expect(badge.getAttribute("href")).toBe("https://github.com/henrikekblad/rave/issues/103");
    expect(badge.getAttribute("rel")).toContain("noopener");
  });

  it("has no beta badge for a network without a known issue", () => {
    setup(bridge("signal", [{ id: "qr", name: "QR code" }]), { type: "complete", step_id: "done" });
    expect(screen.queryByTestId("network-beta-badge")).toBeNull();
  });

  it("signs in with cookies from a pasted cURL, typing what is missing", async () => {
    const fetchMock = setup(bridge("facebook", [{ id: "messenger", name: "messenger.com" }]), MESSENGER_COOKIES);
    const dialog = screen.getByTestId("bridge-login-dialog");
    expect(within(dialog).getByText(/does not allow third-party apps/)).toBeTruthy();
    expect(within(dialog).getByText(/Sign in to your Messenger account/)).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: /messenger\.com/ }));

    await screen.findByTestId("bridge-cookies-step");
    const link = screen.getByRole("link", { name: /www\.messenger\.example\.com/ });
    expect(link.getAttribute("href")).toBe("https://www.messenger.example.com/?no_redirect=true");
    expect(link.getAttribute("rel")).toContain("noopener");
    // Exactly what to type in the Network tab's filter, and which request to copy.
    const filter = screen.getByTestId("bridge-cookies-filter");
    expect(filter.textContent).toMatch(/Type messenger\.example\.com in the filter box/);
    expect(filter.querySelector("code")?.textContent).toBe("messenger.example.com");
    expect(filter.textContent).toMatch(/reload the page/);
    expect(screen.getByText(/Right-click the first request in the list.*Copy Value → Copy as cURL/)).toBeTruthy();
    expect(screen.getByText(/open your chats once/)).toBeTruthy();

    // Nothing pasted: not sent.
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect(screen.getByText("Some values are still missing")).toBeTruthy();
    expect(callsTo(fetchMock, "POST", "/chat/bridges/facebook/login/login-1/input")).toHaveLength(0);

    fireEvent.change(screen.getByLabelText(/Copied request/), {
      target: { value: "curl 'https://www.messenger.example.com/' -H 'Cookie: xs=1%3Aab; c_user=100; other=x'" },
    });
    const found = screen.getByTestId("bridge-cookie-fields").querySelectorAll("[data-found]");
    expect([...found].map((li) => li.textContent)).toEqual(["xs", "c_user"]);
    fireEvent.change(screen.getByLabelText("datr"), { target: { value: " d-1 " } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));

    await screen.findByTestId("bridge-login-complete");
    expect(JSON.parse(String(callsTo(fetchMock, "POST", "/chat/bridges/facebook/login/login-1/input")[0][1]?.body))).toEqual({
      xs: "1%3Aab",
      c_user: "100",
      datr: "d-1",
    });
  });

  it("hides Telegram's bot and session methods and asks for the phone number", async () => {
    const fetchMock = setup(
      bridge("telegram", [
        { id: "phone", name: "Phone Number" },
        { id: "qr", name: "QR Code" },
        { id: "bot", name: "Bot token" },
        { id: "manual", name: "Manual" },
      ]),
      {
        type: "user_input",
        step_id: "fi.mau.telegram.login.phone_number",
        user_input: { fields: [{ type: "phone_number", id: "fi.mau.telegram.login.phone_number", name: "Phone number" }] },
      },
      {
        type: "user_input",
        step_id: "fi.mau.telegram.login.code",
        user_input: {
          fields: [
            { type: "2fa_code", id: "code", name: "Code" },
            { type: "password", id: "password", name: "Password", optional: true },
          ],
        },
      },
    );
    const dialog = screen.getByTestId("bridge-login-dialog");
    const methods = within(dialog)
      .getAllByRole("button")
      .map((b) => b.textContent);
    expect(methods.some((m) => m?.includes("Bot token") || m?.includes("Manual"))).toBe(false);
    expect(within(dialog).queryByText(/third-party/)).toBeNull();
    fireEvent.click(within(dialog).getByRole("button", { name: /Phone Number/ }));
    fireEvent.change(await screen.findByLabelText("Phone number"), { target: { value: "+46700000001" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));

    // Next step: a code (required) and an optional password.
    const code = await screen.findByLabelText("Code");
    expect(code.getAttribute("autocomplete")).toBe("one-time-code");
    expect(screen.getByLabelText(/Password/).getAttribute("type")).toBe("password");
    fireEvent.change(code, { target: { value: "12345" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    await waitFor(() => expect(callsTo(fetchMock, "POST", "/chat/bridges/telegram/login/login-1/input")).toHaveLength(2));
    expect(JSON.parse(String(callsTo(fetchMock, "POST", "/chat/bridges/telegram/login/login-1/input")[1][1]?.body))).toEqual({
      code: "12345",
      password: "",
    });
  });

  it("Google Messages: the Google account first, the QR code under other ways", async () => {
    setup(bridge("gmessages", [{ id: "google", name: "Google Account" }]), GMESSAGES_COOKIES);
    const dialog = screen.getByTestId("bridge-login-dialog");
    const other = within(dialog).getByTestId("bridge-other-methods");
    expect(other.tagName).toBe("DETAILS");
    expect(other.hasAttribute("open")).toBe(false);
    expect(within(other).getByText("Other ways to sign in")).toBeTruthy();
    const qr = within(other).getByRole("button", { name: /QR code/ });
    expect(qr.textContent).toMatch(/Only older versions of Google Messages/);
    expect(within(other).queryByRole("button", { name: /Google Account/ })).toBeNull();

    fireEvent.click(within(dialog).getByRole("button", { name: /Google Account/ }));
    await screen.findByTestId("bridge-cookies-step");
    expect(screen.getByTestId("bridge-cookies-filter").querySelector("code")?.textContent).toBe("example.com");
    // Firefox stays the advice for Google.
    expect(screen.getByText(/Use Firefox/)).toBeTruthy();
  });

  it("shows no other ways when a network has only usual methods", () => {
    setup(bridge("facebook", [{ id: "messenger", name: "messenger.com" }]), MESSENGER_COOKIES);
    expect(screen.queryByTestId("bridge-other-methods")).toBeNull();
  });

  it("offers QR pairing for Google Messages besides the Google account", async () => {
    const fetchMock = setup(bridge("gmessages", [{ id: "google", name: "Google Account" }]), {
      type: "display_and_wait",
      step_id: "fi.mau.gmessages.qr",
      display_and_wait: { type: "qr", data: "https://support.example.com/messages/?p=web_computer#abc" },
    });
    const dialog = screen.getByTestId("bridge-login-dialog");
    expect(within(dialog).getByText(/Link Rave to Google Messages on your phone/)).toBeTruthy();
    fireEvent.click(within(dialog).getByText("Other ways to sign in"));
    fireEvent.click(within(dialog).getByRole("button", { name: /QR code/ }));
    expect((await screen.findByTestId("bridge-qr")).dataset.value).toContain("web_computer");
    expect(JSON.parse(String(callsTo(fetchMock, "POST", "/chat/bridges/gmessages/login")[0][1]?.body))).toEqual({ flow: "qr" });
  });

  it("notes Slack's captcha and bot methods, and stops at the captcha with another method offered", async () => {
    setup(
      bridge("slack", [
        { id: "email", name: "Email" },
        { id: "token", name: "Auth token & cookie" },
        { id: "app", name: "Slack app" },
      ]),
      {
        type: "cookies",
        step_id: "fi.mau.slack.login.captcha",
        cookies: { url: "https://slack.example.com/", fields: [{ id: "captcha_token", required: true, sources: [] }] },
      },
    );
    const dialog = screen.getByTestId("bridge-login-dialog");
    expect(within(dialog).getByText(/asks for a captcha at this point/)).toBeTruthy();
    expect(within(dialog).getByText(/Signs in as a bot/)).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: /^Email/ }));
    expect((await screen.findByTestId("bridge-captcha")).textContent).toMatch(/Slack asks for a captcha/);
    expect(screen.queryByTestId("bridge-cookies-step")).toBeNull();
    expect(screen.getByRole("button", { name: /another/i })).toBeTruthy();
  });

  it("Slack token & cookie: its own steps, the fields at once, both from a pasted cURL", async () => {
    const fetchMock = setup(bridge("slack", [{ id: "token", name: "Auth token & cookie" }]), {
      type: "cookies",
      step_id: "fi.mau.slack.login.auth_token",
      cookies: {
        url: "https://slack.example.com/signin",
        fields: [
          { id: "auth_token", required: true, pattern: "^xoxc-.+$", sources: [{ type: "special", name: "fi.mau.slack.auth_token" }, { type: "request_body", name: "token", request_url_regex: "^https://.+?\\.slack\\.com/api/.+$" }] },
          { id: "cookie_token", required: true, pattern: "^xoxd-[a-zA-Z0-9/+=]+$", sources: [{ type: "cookie", name: "d", cookie_domain: "slack.com" }] },
        ],
      },
    });
    fireEvent.click(screen.getByRole("button", { name: /Auth token & cookie/ }));
    const steps = await screen.findByTestId("bridge-slack-steps");
    expect(steps.textContent).toMatch(/Copy as cURL/);
    expect(screen.getByTestId("bridge-cookies-filter").querySelector("code")?.textContent).toBe("slack.com/api");
    expect(screen.getByTestId("bridge-slack-script").textContent).toContain("localConfig_v2");
    // The fields are there before anything is pasted.
    expect(screen.getByLabelText("token")).toBeTruthy();
    expect(screen.getByLabelText("d")).toBeTruthy();
    fireEvent.change(screen.getByLabelText(/Copied request/), {
      target: { value: "curl 'https://team.slack.com/api/client.counts' -H 'cookie: b=1; d=xoxd-AbC%2Bd%3D' --data-raw 'token=xoxc-123-456'" },
    });
    fireEvent.click(screen.getByRole("button", { name: /Continue/ }));
    await waitFor(() => expect(callsTo(fetchMock, "POST", "/chat/bridges/slack/login/login-1/input")).toHaveLength(1));
    expect(JSON.parse(String(callsTo(fetchMock, "POST", "/chat/bridges/slack/login/login-1/input")[0][1]?.body))).toEqual({
      auth_token: "xoxc-123-456",
      cookie_token: "xoxd-AbC+d=",
    });
  });

  it("prefills Bluesky's server", async () => {
    setup(bridge("bluesky", [{ id: "password", name: "Username & password" }]), {
      type: "user_input",
      step_id: "fi.mau.bluesky.password",
      user_input: {
        fields: [
          { type: "domain", id: "domain", name: "Server" },
          { type: "username", id: "username", name: "Username or email" },
        ],
      },
    });
    fireEvent.click(screen.getByRole("button", { name: /Username & password/ }));
    expect(((await screen.findByLabelText("Server")) as HTMLInputElement).value).toBe("bsky.social");
  });
});

describe("the bridge sign-in dialog", () => {
  it("is a modal dialog named after the network, with focus trapped and no axe findings", async () => {
    setup(bridge("signal", [{ id: "qr", name: "QR code" }]), MESSENGER_COOKIES);
    const dialog = await screen.findByTestId("bridge-login-dialog");
    await waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));
    expectModalDialog(dialog, { name: /Signal/ });
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
  });
});

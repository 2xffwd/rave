import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { OAuthConsentDialog, type ConsentInfo } from "../OAuthConsentDialog";
import { authorizeFromSearch, pendingAuthorize } from "@/lib/oauthAuthorize";

const h = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn() }));
vi.mock("@/lib/api", () => ({ apiGet: h.get, apiPost: h.post }));

const REQUEST = "response_type=code&client_id=rvc_x&redirect_uri=https%3A%2F%2Fclient.example.com%2Fcb&state=s";
const INFO: ConsentInfo = {
  client_name: "Example Assistant",
  client_id: "rvc_x",
  redirect_uri: "https://client.example.com/cb",
  redirect_host: "client.example.com",
  account: "alice@example.com",
  scopes: [
    { scope: "mail.read", checked: true },
    { scope: "mail.send", checked: false },
    { scope: "calendar.read", checked: true },
  ],
  reconnect: false,
};

const assign = vi.fn();

function openWith(search: string) {
  window.history.replaceState(null, "", `/mail${search}#/mail/INBOX`);
}

describe("OAuthConsentDialog", () => {
  beforeEach(() => {
    sessionStorage.clear();
    h.get.mockReset().mockResolvedValue(INFO);
    h.post.mockReset().mockResolvedValue({ redirect: "https://client.example.com/cb?code=c&state=s" });
    assign.mockReset();
    vi.stubGlobal("location", { ...window.location, assign, get search() { return window.document.location.search; }, get pathname() { return window.document.location.pathname; }, get hash() { return window.document.location.hash; } });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    window.history.replaceState(null, "", "/");
  });

  it("asks with the app, the account, where it goes back to, and sending unticked", async () => {
    openWith(`?${new URLSearchParams({ authorize: REQUEST })}`);
    render(<OAuthConsentDialog />);
    await screen.findByTestId("oauth-consent-title");
    const dialog = screen.getByTestId("oauth-consent");
    expect(h.get).toHaveBeenCalledWith(`/oauth/consent?${new URLSearchParams({ request: REQUEST })}`);
    expect(within(dialog).getByTestId("oauth-consent-title").textContent).toBe("Connect Example Assistant to Rave?");
    expect(dialog.textContent).toContain("alice@example.com");
    expect(within(dialog).getByTestId("oauth-consent-host").textContent).toContain("client.example.com");
    expect(within(dialog).getByRole("checkbox", { name: /Read mail/ }).getAttribute("aria-checked")).toBe("true");
    expect(within(dialog).getByRole("checkbox", { name: /Send drafts/ }).getAttribute("aria-checked")).toBe("false");
    // The request left the address (and the history) for session storage.
    expect(document.location.search).toBe("");
    expect(pendingAuthorize()).toBe(REQUEST);
  });

  it("sends the scopes the user left ticked, then goes back to the app", async () => {
    openWith(`?${new URLSearchParams({ authorize: REQUEST })}`);
    render(<OAuthConsentDialog />);
    await screen.findByTestId("oauth-consent-title");
    const dialog = screen.getByTestId("oauth-consent");
    fireEvent.click(within(dialog).getByRole("checkbox", { name: /Read calendar/ }));
    fireEvent.click(within(dialog).getByRole("checkbox", { name: /Send drafts/ }));
    expect(within(dialog).getByRole("alert").textContent).toMatch(/send mail in your name/);
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Allow" })));
    expect(h.post).toHaveBeenCalledWith("/oauth/consent", { request: REQUEST, approve: true, scopes: ["mail.read", "mail.send"] });
    expect(assign).toHaveBeenCalledWith("https://client.example.com/cb?code=c&state=s");
    expect(pendingAuthorize()).toBeNull();
  });

  it("denies, and cannot allow with nothing ticked", async () => {
    openWith(`?${new URLSearchParams({ authorize: REQUEST })}`);
    render(<OAuthConsentDialog />);
    await screen.findByTestId("oauth-consent-title");
    const dialog = screen.getByTestId("oauth-consent");
    fireEvent.click(within(dialog).getByRole("checkbox", { name: /Read mail/ }));
    fireEvent.click(within(dialog).getByRole("checkbox", { name: /Read calendar/ }));
    expect((within(dialog).getByRole("button", { name: "Allow" }) as HTMLButtonElement).disabled).toBe(true);
    await act(async () => fireEvent.click(within(dialog).getByRole("button", { name: "Deny" })));
    expect(h.post).toHaveBeenCalledWith("/oauth/consent", { request: REQUEST, approve: false, scopes: [] });
    expect(assign).toHaveBeenCalled();
  });

  it("shows why a request is refused, and never redirects", async () => {
    h.get.mockRejectedValue(new Error("The redirect_uri is not one the app registered"));
    openWith(`?${new URLSearchParams({ authorize: REQUEST })}`);
    render(<OAuthConsentDialog />);
    const dialog = await screen.findByTestId("oauth-consent");
    await waitFor(() => expect(dialog.textContent).toContain("not one the app registered"));
    expect(within(dialog).queryByRole("button", { name: "Allow" })).toBeNull();
    expect(assign).not.toHaveBeenCalled();
  });

  it("is never shown inside a frame", async () => {
    vi.spyOn(window, "top", "get").mockReturnValue({} as Window);
    openWith(`?${new URLSearchParams({ authorize: REQUEST })}`);
    render(<OAuthConsentDialog />);
    await Promise.resolve();
    expect(screen.queryByTestId("oauth-consent")).toBeNull();
    expect(h.get).not.toHaveBeenCalled();
    expect(pendingAuthorize()).toBeNull();
  });

  it("waits through a sign-in, and not for ever", () => {
    expect(authorizeFromSearch("?authorize=a%3D1&x=2")).toBe("a=1");
    expect(authorizeFromSearch("?x=2")).toBeNull();
    sessionStorage.setItem("rave-pending-authorize", JSON.stringify({ request: REQUEST, at: Date.now() - 11 * 60_000 }));
    expect(pendingAuthorize()).toBeNull();
  });
});

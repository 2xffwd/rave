import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import { ApiRequestError } from "@/lib/apiErrors";

const { apiGet, apiPost, apiDelete } = vi.hoisted(() => ({ apiGet: vi.fn(), apiPost: vi.fn(), apiDelete: vi.fn() }));

vi.mock("@/lib/api", () => ({ apiGet, apiPost, apiDelete, apiPut: vi.fn() }));
vi.mock("@/hooks/usePgp", () => ({ useServerCapability: () => false }));
vi.mock("../SessionsSettings", () => ({ SessionsSettings: () => null }));
vi.mock("../AppTokensSettings", () => ({ AppTokensSettings: () => null }));
vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));
// The real capability check; the ceremony's binary conversions are not under test.
vi.mock("@/lib/webauthn", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/webauthn")>()),
  prepareCreationOptions: (o: unknown) => o,
  serializeCreationCredential: () => ({ id: "cred" }),
}));

import { SecuritySettings } from "../SecuritySettings";
import { closesOnEscape, expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";

let keys = [
  { id: "k1", name: "Bitwarden", created_at: 1_765_000_000, last_used_at: 1_765_100_000 },
  { id: "k2", name: "YubiKey", created_at: 1_765_000_000, last_used_at: null },
];

/** A browser whose getClientCapabilities reports `prf` (no such method when undefined). */
function browser(prf?: boolean) {
  Object.defineProperty(window, "PublicKeyCredential", {
    configurable: true,
    value: prf === undefined ? {} : { getClientCapabilities: async () => ({ "extension:prf": prf }) },
  });
  Object.defineProperty(navigator, "credentials", {
    configurable: true,
    value: { create: vi.fn(async () => ({ id: "cred" })) },
  });
}

function wrapper({ children }: { children: ReactNode }) {
  return <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>{children}</QueryClientProvider>;
}

beforeEach(() => {
  apiGet.mockImplementation(async (path: string) => {
    if (path === "/mfa/status") return { totp_enabled: false, passkey_count: 0, passkey_only: false, second_factor_count: keys.length };
    if (path === "/mfa/passkeys") return { passkeys: [] };
    if (path === "/mfa/second-factor/keys") return { keys };
    throw new Error(`unexpected ${path}`);
  });
});

afterEach(() => {
  apiGet.mockReset();
  apiPost.mockReset();
  apiDelete.mockReset();
  delete (window as unknown as Record<string, unknown>).PublicKeyCredential;
});

describe("Settings → Security: passkeys for two-step verification", () => {
  it("lists them with their names and removes one", async () => {
    browser();
    render(<SecuritySettings />, { wrapper });
    expect(await screen.findByText("Bitwarden")).toBeTruthy();
    expect(screen.getByText("YubiKey")).toBeTruthy();
    expect(screen.getByText("Passkeys for two-step verification")).toBeTruthy();
    expect(screen.getByText(/last used/)).toBeTruthy();

    apiDelete.mockResolvedValueOnce({ deleted: true });
    const yubikey = screen.getByText("YubiKey").closest("li")!;
    fireEvent.click(yubikey.querySelector("button")!);
    expect(await screen.findByText('Remove "YubiKey"?')).toBeTruthy();
    fireEvent.click(screen.getAllByRole("button", { name: "Remove" }).at(-1)!);
    await waitFor(() => expect(apiDelete).toHaveBeenCalledWith("/mfa/second-factor/keys/k2"));
  });

  it("asks to confirm it is you before removing one, and removes it after", async () => {
    keys = [{ id: "k2", name: "YubiKey", created_at: 1_765_000_000, last_used_at: null }];
    browser();
    apiGet.mockImplementation(async (path: string) => {
      if (path === "/mfa/status") return { totp_enabled: true, passkey_count: 0, passkey_only: false, second_factor_count: 1 };
      if (path === "/mfa/passkeys") return { passkeys: [] };
      if (path === "/mfa/second-factor/keys") return { keys };
      throw new Error(`unexpected ${path}`);
    });
    render(<SecuritySettings />, { wrapper });
    expect(await screen.findByText("YubiKey")).toBeTruthy();
    apiDelete
      .mockRejectedValueOnce(new ApiRequestError({ code: "REAUTH_REQUIRED", message: "again", status: 401 }))
      .mockResolvedValueOnce({ deleted: true });
    apiPost.mockResolvedValueOnce({ status: "ok", validSeconds: 600 });
    fireEvent.click(screen.getByText("YubiKey").closest("li")!.querySelector("button")!);
    fireEvent.click(screen.getAllByRole("button", { name: "Remove" }).at(-1)!);

    expect(await screen.findByText("Confirm it is you")).toBeTruthy();
    expect(apiDelete).toHaveBeenCalledTimes(1);
    fireEvent.change(screen.getByLabelText("Your password"), { target: { value: "secret" } });
    fireEvent.change(screen.getByLabelText("Code from your authenticator app"), { target: { value: "123456" } });
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith("/mfa/reauth", { password: "secret", totp_code: "123456" }));
    await waitFor(() => expect(apiDelete).toHaveBeenCalledTimes(2));
    expect(apiDelete).toHaveBeenLastCalledWith("/mfa/second-factor/keys/k2");
  });

  it("adds one with a name", async () => {
    keys = [];
    browser(true);
    render(<SecuritySettings />, { wrapper });
    fireEvent.click(await screen.findByRole("button", { name: "Add passkey (Passkeys for two-step verification)" }));
    apiPost
      .mockResolvedValueOnce({ nonce: "n1", options: { publicKey: {} } })
      .mockResolvedValueOnce({ id: "cred", name: "Phone" });
    fireEvent.change(screen.getByLabelText("Passkey name"), { target: { value: "Phone" } });
    fireEvent.click(screen.getByRole("button", { name: "Enroll" }));
    await waitFor(() => expect(apiPost).toHaveBeenCalledTimes(2));
    expect(apiPost.mock.calls[0]).toEqual(["/mfa/second-factor/register/begin", { name: "Phone" }]);
    expect(apiPost.mock.calls[1][0]).toBe("/mfa/second-factor/register/complete");
    expect(apiPost.mock.calls[1][1]).toMatchObject({ nonce: "n1", credential: { id: "cred" } });
  });
});

describe("Settings → Security: passwordless passkeys and PRF", () => {
  it("says up front when the browser reports no PRF, and offers the two-step kind", async () => {
    keys = [];
    browser(false);
    render(<SecuritySettings />, { wrapper });
    fireEvent.click(await screen.findByRole("button", { name: "Add passkey" }));
    expect(await screen.findByText(/This browser says it cannot give Rave what a passwordless passkey needs/)).toBeTruthy();
    expect(screen.queryByLabelText("Passkey name")).toBeNull();
    expect(apiPost).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Add a passkey for two-step verification" }));
    expect(screen.queryByText(/This browser says it cannot/)).toBeNull();
    // The two-step card's name field.
    expect(screen.getByLabelText("Passkey name")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Enroll" })).toBeTruthy();
  });

  it("does not block when the capability is unknown, and explains a PRF failure", async () => {
    keys = [];
    browser(undefined);
    render(<SecuritySettings />, { wrapper });
    fireEvent.click(await screen.findByRole("button", { name: "Add passkey" }));
    expect(screen.queryByText(/This browser says it cannot/)).toBeNull();
    apiPost.mockResolvedValueOnce({ nonce: "n1", options: { publicKey: {} } }).mockImplementationOnce(async () => {
      throw new ApiRequestError({ code: "PRF_NOT_SUPPORTED", message: "no PRF", status: 422 });
    });
    fireEvent.click(screen.getByRole("button", { name: "Enroll" }));
    const alert = await screen.findByText(/may have saved the passkey anyway/);
    expect(alert.textContent).toContain("delete it there");
    expect(apiPost.mock.calls[0][0]).toBe("/mfa/passkey/register/begin");

    fireEvent.click(screen.getByRole("button", { name: "Add a passkey for two-step verification" }));
    expect(screen.queryByText(/may have saved the passkey anyway/)).toBeNull();
    expect(screen.getByLabelText("Passkey name")).toBeTruthy();
  });

  it("lets the person try anyway", async () => {
    keys = [];
    browser(false);
    render(<SecuritySettings />, { wrapper });
    fireEvent.click(await screen.findByRole("button", { name: "Add passkey" }));
    fireEvent.click(await screen.findByRole("button", { name: "Try anyway" }));
    expect(screen.getByLabelText("Passkey name")).toBeTruthy();
  });
});

describe("Settings → Security: turning the authenticator app off", () => {
  it("asks in an alert dialog that starts on Cancel and gives focus back on Escape", async () => {
    browser();
    apiGet.mockImplementation(async (path: string) => {
      if (path === "/mfa/status") return { totp_enabled: true, passkey_count: 0, passkey_only: false, second_factor_count: 0 };
      if (path === "/mfa/passkeys") return { passkeys: [] };
      if (path === "/mfa/second-factor/keys") return { keys: [] };
      throw new Error(`unexpected ${path}`);
    });
    render(<SecuritySettings />, { wrapper });
    const opener = await screen.findByRole("button", { name: "Disable" });
    opener.focus();
    fireEvent.click(opener);
    const dialog = await screen.findByRole("alertdialog", { name: "Disable authenticator app" });
    await waitFor(() => expect(document.activeElement?.textContent).toBe("Cancel"));
    expectModalDialog(dialog, { name: "Disable authenticator app", role: "alertdialog" });
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    await closesOnEscape(dialog, opener);
  });
});

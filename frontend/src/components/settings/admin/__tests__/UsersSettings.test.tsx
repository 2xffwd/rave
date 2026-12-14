import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useAuthStore } from "@/stores/useAuthStore";
import { useUiStore } from "@/stores/useUiStore";
import { UsersSettings } from "../UsersSettings";
import { answerConfirm } from "@/test/confirm";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

const ANNA = { id: "acc-1", email: "anna@example.com", imapHost: "imap", smtpHost: "smtp", isAdmin: true };
const OTP = "abcd-efgh-jkmn-pqrs-tuvw-xyz2";

const json = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
const reauthRequired = () =>
  json(401, { error: { code: "REAUTH_REQUIRED", message: "Enter your password again to continue", status: 401 } });

const USERS = [
  { login: "anna@example.com", isAdmin: true, disabled: false, disabledAt: null, createdAt: null, createdBy: null, lastLoginAt: 1700000000, mustChangePassword: false, dataBytes: 2048, twoStep: false },
  { login: "carol@example.com", isAdmin: false, disabled: false, disabledAt: null, createdAt: 1700000000, createdBy: "anna@example.com", lastLoginAt: null, mustChangePassword: true, dataBytes: null, twoStep: null },
];

/** A server whose admin routes want a re-authentication until /admin/reauth got the password. */
function stubServer({ reauthed, twoStepRequired = false, files = false }: { reauthed: boolean; twoStepRequired?: boolean; files?: boolean }) {
  const state = { reauthed };
  const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
    const path = String(input).replace(/^.*\/api/, "");
    const method = init?.method ?? "GET";
    if (path === "/auth/accounts") return json(200, { accounts: [ANNA] });
    if (path === "/mfa/status") return json(200, { totp_enabled: false, passkey_count: 0, passkey_only: false });
    if (twoStepRequired && path.startsWith("/admin/")) {
      return json(403, { error: { code: "ADMIN_2FA_REQUIRED", message: "Administrators must turn on two-step verification first", status: 403 } });
    }
    if (path === "/admin/reauth" && method === "POST") {
      if (JSON.parse(String(init?.body)).password !== "anna-secret") {
        return json(403, { error: { code: "INVALID_CURRENT_PASSWORD", message: "wrong", status: 403 } });
      }
      state.reauthed = true;
      return json(200, { status: "ok" });
    }
    if (!state.reauthed) return reauthRequired();
    if (path === "/admin/users" && method === "GET") {
      if (!files) return json(200, { users: USERS });
      return json(200, {
        users: [{ ...USERS[0], filesBytes: 3 * 1024 * 1024, filesQuotaMb: null }, { ...USERS[1], filesBytes: 0, filesQuotaMb: 100 }],
        filesEnabled: true,
        filesQuotaMb: 5120,
      });
    }
    if (path.endsWith("/files-quota") && method === "PUT") return json(200, { quotaMb: JSON.parse(String(init?.body)).quotaMb });
    if (path.startsWith("/admin/log")) return json(200, { entries: [{ id: 1, at: 1700000000, admin: "anna@example.com", action: "add_user", target: "carol@example.com", detail: null }] });
    if (path === "/admin/users" && method === "POST") return json(201, { login: JSON.parse(String(init?.body)).login, password: OTP });
    return json(404, { error: { code: "NOT_FOUND", message: path, status: 404 } });
  });
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

const calls = (fetchMock: ReturnType<typeof vi.fn>, path: string) =>
  fetchMock.mock.calls.filter(([input]) => String(input).endsWith(`/api${path}`)).length;

function renderUsers() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <UsersSettings />
    </QueryClientProvider>,
  );
}

describe("UsersSettings", () => {
  beforeEach(() => {
    useAuthStore.setState({ accounts: [ANNA], activeAccountId: ANNA.id });
  });
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("asks for the password again and retries the calls that needed it", async () => {
    const fetchMock = stubServer({ reauthed: false });
    renderUsers();

    // One dialog for the list and the log, which both failed.
    const dialog = await screen.findByRole("dialog", { name: "Confirm it is you" });
    expect(screen.getAllByRole("dialog")).toHaveLength(1);

    fireEvent.change(within(dialog).getByLabelText("Your password"), { target: { value: "wrong" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Continue" }));
    expect(await within(dialog).findByRole("alert")).toBeDefined();

    fireEvent.change(within(dialog).getByLabelText("Your password"), { target: { value: "anna-secret" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Continue" }));

    expect(await screen.findByText("carol@example.com", { selector: "div" })).toBeDefined();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(calls(fetchMock, "/admin/reauth")).toBe(2);
    expect(calls(fetchMock, "/admin/users")).toBe(2);
    // The log came back too.
    expect(await screen.findByText("User added")).toBeDefined();
  });

  it("shows each user's Files use and quota, and sets a quota of their own", async () => {
    const fetchMock = stubServer({ reauthed: true, files: true });
    renderUsers();
    const uses = await screen.findAllByTestId("user-files");
    expect(uses.map((u) => u.textContent)).toEqual(["Files: 3.0 MB of 5.00 GB", "Files: 0 B of 100.0 MB (own quota) *"]);
    fireEvent.click(screen.getAllByRole("button", { name: "Files quota" })[0]);
    const dialog = await screen.findByRole("dialog", { name: "Files quota of anna@example.com" });
    expect(within(dialog).getByRole("radio", { name: "The server's (5.00 GB)" })).toHaveProperty("checked", true);
    fireEvent.click(within(dialog).getByRole("radio", { name: "Their own" }));
    fireEvent.change(within(dialog).getByLabelText("Quota in MB"), { target: { value: "2048" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Save" }));
    await waitFor(() => {
      const put = fetchMock.mock.calls.find(([input, init]) => String(input).endsWith("/admin/users/anna%40example.com/files-quota") && init?.method === "PUT");
      expect(JSON.parse(String(put?.[1]?.body))).toEqual({ quotaMb: 2048 });
    });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: /Files quota/ })).toBeNull());
  });

  it("adds a user and shows the generated password only once", async () => {
    const fetchMock = stubServer({ reauthed: true });
    renderUsers();
    await screen.findByText("carol@example.com", { selector: "div" });

    // No actions on oneself (or another administrator), they are on carol's row.
    const rows = screen.getAllByRole("row");
    expect(within(rows[1]).queryByRole("button", { name: "Reset password" })).toBeNull();
    expect(within(rows[2]).getByRole("button", { name: "Reset password" })).toBeDefined();
    // Two-step verification is recommended to an administrator without it.
    expect(screen.getByText("Turn on two-step verification")).toBeDefined();

    fireEvent.click(screen.getByRole("button", { name: "Add user" }));
    const addDialog = screen.getByRole("dialog", { name: "Add user" });
    fireEvent.change(within(addDialog).getByLabelText("Login"), { target: { value: "Dave@Example.com" } });
    fireEvent.click(within(addDialog).getByRole("button", { name: "Add user" }));

    const shown = await screen.findByRole("dialog", { name: "One-time password" });
    expect(within(shown).getByTestId("one-time-password").textContent).toBe(OTP);
    expect(within(shown).getByText(/shown only once/)).toBeDefined();
    expect(JSON.parse(String(fetchMock.mock.calls.find(([i, init]) => String(i).endsWith("/api/admin/users") && init?.method === "POST")?.[1]?.body))).toEqual({ login: "dave@example.com" });

    fireEvent.click(within(shown).getByRole("button", { name: "Done" }));
    await waitFor(() => expect(screen.queryByText(OTP)).toBeNull());
  });

  it("shows that two-step verification is required, with the way to Security, instead of the users", async () => {
    const fetchMock = stubServer({ reauthed: true, twoStepRequired: true });
    const setSettingsTab = vi.fn();
    useUiStore.setState({ setSettingsTab });
    renderUsers();

    const alert = await screen.findByRole("alert");
    expect(within(alert).getByText("Two-step verification is required")).toBeDefined();
    expect(screen.queryByRole("table")).toBeNull();
    expect(screen.queryByRole("button", { name: "Add user" })).toBeNull();
    // Not the recommendation as well, and no password dialog.
    expect(screen.queryByText("Turn on two-step verification")).toBeNull();
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(calls(fetchMock, "/admin/reauth")).toBe(0);

    fireEvent.click(within(alert).getByRole("button", { name: "Open Security" }));
    expect(setSettingsTab).toHaveBeenCalledWith("security");
  });

  describe("export and deletion", () => {
    const PENDING = {
      ...USERS[1],
      login: "bob@example.com",
      disabled: true,
      deletionPendingAt: 1700000000,
      purgeAt: 1700000000 + 30 * 86400,
    };

    /** A server with the doveadm API; `reauthFirst` paths answer REAUTH_REQUIRED once. */
    function stubMailServer(reauthFirst: string[] = []) {
      const asked = new Set<string>();
      const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
        const path = String(input).replace(/^.*\/api/, "");
        const method = init?.method ?? "GET";
        if (path === "/auth/accounts") return json(200, { accounts: [ANNA] });
        if (path === "/mfa/status") return json(200, { totp_enabled: true, passkey_count: 0, passkey_only: false });
        if (path === "/admin/reauth" && method === "POST") return json(200, { status: "ok" });
        if (reauthFirst.includes(path) && !asked.has(path)) {
          asked.add(path);
          return reauthRequired();
        }
        if (path === "/admin/users" && method === "GET") {
          return json(200, { users: [...USERS, PENDING], mailAccess: true, deleteGraceDays: 30 });
        }
        if (path.startsWith("/admin/log")) return json(200, { entries: [] });
        if (path.endsWith("/export")) return json(200, { token: "t0ken", fileName: "rave-export-carol_at_example.com-20261205-120000.tar.gz" });
        if (path.endsWith("/delete")) return json(200, { status: "pending", deletionPendingAt: 1700000000, purgeAt: 1702592000 });
        if (path.endsWith("/restore")) return json(200, { status: "restored" });
        if (path.endsWith("/purge")) return json(200, { status: "purged" });
        return json(404, { error: { code: "NOT_FOUND", message: path, status: 404 } });
      });
      vi.stubGlobal("fetch", fetchMock);
      return fetchMock;
    }

    const posted = (fetchMock: ReturnType<typeof vi.fn>, path: string) =>
      fetchMock.mock.calls.filter(([i, init]) => String(i).endsWith(`/api${path}`) && init?.method === "POST");

    it("Export asks for the password when needed, then downloads through a one-time link", async () => {
      const fetchMock = stubMailServer(["/admin/users/carol%40example.com/export"]);
      const clicked: string[] = [];
      const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (this: HTMLAnchorElement) {
        clicked.push(`${this.getAttribute("href")} ${this.download}`);
      });
      renderUsers();
      await screen.findByText("carol@example.com", { selector: "div" });
      const carolRow = screen.getAllByRole("row").find((r) => within(r).queryByText("carol@example.com", { selector: "div" }))!;
      fireEvent.click(within(carolRow).getByRole("button", { name: "Export" }));

      const dialog = await screen.findByRole("dialog", { name: "Confirm it is you" });
      fireEvent.change(within(dialog).getByLabelText("Your password"), { target: { value: "anna-secret" } });
      fireEvent.change(within(dialog).getByLabelText("Code from your authenticator app"), { target: { value: "123456" } });
      fireEvent.click(within(dialog).getByRole("button", { name: "Continue" }));

      await waitFor(() => expect(clicked).toHaveLength(1));
      expect(clicked[0]).toBe("/api/admin/exports/t0ken?account_id=acc-1 rave-export-carol_at_example.com-20261205-120000.tar.gz");
      expect(posted(fetchMock, "/admin/users/carol%40example.com/export")).toHaveLength(2);
      click.mockRestore();
    });

    it("Delete needs the login typed before it goes ahead", async () => {
      const fetchMock = stubMailServer();
      renderUsers();
      await screen.findByText("carol@example.com", { selector: "div" });
      // Not on oneself.
      expect(within(screen.getAllByRole("row")[1]).queryByRole("button", { name: "Delete" })).toBeNull();
      const carolRow = screen.getAllByRole("row").find((r) => within(r).queryByText("carol@example.com", { selector: "div" }))!;
      fireEvent.click(within(carolRow).getByRole("button", { name: "Delete" }));

      const dialog = screen.getByRole("dialog", { name: "Delete carol@example.com" });
      expect(within(dialog).getByText(/kept for 30 days/)).toBeDefined();
      const go = within(dialog).getByRole("button", { name: "Delete" }) as HTMLButtonElement;
      expect(go.disabled).toBe(true);
      const input = within(dialog).getByLabelText("Type carol@example.com to confirm");
      fireEvent.change(input, { target: { value: "carol" } });
      expect(go.disabled).toBe(true);
      fireEvent.click(go);
      expect(posted(fetchMock, "/admin/users/carol%40example.com/delete")).toHaveLength(0);

      fireEvent.change(input, { target: { value: "Carol@example.com " } });
      expect(go.disabled).toBe(false);
      fireEvent.click(go);
      await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
      const calls = posted(fetchMock, "/admin/users/carol%40example.com/delete");
      expect(calls).toHaveLength(1);
      expect(JSON.parse(String(calls[0][1]?.body))).toEqual({ confirm: "carol@example.com" });
    });

    it("lists pending deletions with Restore and Delete now", async () => {
      const fetchMock = stubMailServer();
      renderUsers();
      const row = await screen.findByTestId("pending-user");
      expect(screen.getByText("Pending deletion")).toBeDefined();
      expect(within(row).getByText("bob@example.com")).toBeDefined();
      expect(within(row).getByText(/Mail kept until/)).toBeDefined();
      // Not among the active users.
      expect(screen.getAllByRole("row").some((r) => within(r).queryByText("bob@example.com"))).toBe(false);

      fireEvent.click(within(row).getByRole("button", { name: "Restore" }));
      expect(await answerConfirm("Restore")).toMatch(/^Restore bob@example.com\?/);
      await waitFor(() => expect(posted(fetchMock, "/admin/users/bob%40example.com/restore")).toHaveLength(1));

      fireEvent.click(within(row).getByRole("button", { name: "Delete now" }));
      const dialog = screen.getByRole("dialog", { name: "Delete bob@example.com now" });
      expect(within(dialog).getByText(/cannot be undone/)).toBeDefined();
      fireEvent.change(within(dialog).getByLabelText("Type bob@example.com to confirm"), { target: { value: "bob@example.com" } });
      fireEvent.click(within(dialog).getByRole("button", { name: "Delete" }));
      await waitFor(() => expect(posted(fetchMock, "/admin/users/bob%40example.com/purge")).toHaveLength(1));
      expect(JSON.parse(String(posted(fetchMock, "/admin/users/bob%40example.com/purge")[0][1]?.body))).toEqual({ confirm: "bob@example.com" });
    });

    it("offers no export or deletion when the server cannot reach the mailboxes", async () => {
      stubServer({ reauthed: true });
      renderUsers();
      await screen.findByText("carol@example.com", { selector: "div" });
      expect(screen.queryByRole("button", { name: "Export" })).toBeNull();
      expect(screen.queryByRole("button", { name: "Delete" })).toBeNull();
    });
  });
});

describe("UsersSettings: resetting two-step verification", () => {
  beforeEach(() => {
    useAuthStore.setState({ accounts: [ANNA], activeAccountId: ANNA.id });
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("offers it for a user with two-step verification and asks first", async () => {
    const users = [USERS[0], { ...USERS[1], twoStep: true }, { ...USERS[1], login: "dave@example.com", twoStep: false }];
    const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
      const path = String(input).replace(/^.*\/api/, "");
      if (path === "/mfa/status") return json(200, { totp_enabled: false, passkey_count: 0, passkey_only: false, second_factor_count: 1 });
      if (path === "/admin/users") return json(200, { users });
      if (path.startsWith("/admin/log")) return json(200, { entries: [{ id: 1, at: 1700000000, admin: "anna@example.com", action: "reset_two_step", target: "carol@example.com", detail: null }] });
      if (path === "/admin/users/carol%40example.com/reset-two-step" && init?.method === "POST") {
        return json(200, { status: "reset", totp: true, secondFactorPasskeys: 1, passkeys: 0 });
      }
      return json(404, { error: { code: "NOT_FOUND", message: path, status: 404 } });
    });
    vi.stubGlobal("fetch", fetchMock);
    renderUsers();

    // Logged with its own text; no banner: a second-factor passkey counts.
    expect(await screen.findByText("Two-step verification reset")).toBeTruthy();
    expect(screen.queryByText("Turn on two-step verification")).toBeNull();
    const buttons = await screen.findAllByRole("button", { name: "Reset two-step" });
    expect(buttons).toHaveLength(1);

    fireEvent.click(buttons[0]);
    expect(await answerConfirm("Cancel")).toContain("carol@example.com");
    expect(calls(fetchMock, "/admin/users/carol%40example.com/reset-two-step")).toBe(0);
    fireEvent.click(buttons[0]);
    await answerConfirm("Reset two-step");
    await waitFor(() => expect(calls(fetchMock, "/admin/users/carol%40example.com/reset-two-step")).toBe(1));
  });
});

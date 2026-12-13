import { fireEvent, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import type { FetchAccount } from "@/hooks/useFetchAccounts";
import { ApiRequestError } from "@/lib/apiErrors";
import { SignInForm } from "../SignInForm";
import { isGoogleHost, type AccountsContext } from "../model";

const api = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn(), put: vi.fn(), del: vi.fn() }));
vi.mock("@/lib/api", () => ({ apiGet: api.get, apiPost: api.post, apiPut: api.put, apiDelete: api.del }));
vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

const account: FetchAccount = {
  id: 1,
  name: "Mail",
  host: "imap.gmail.com",
  port: 993,
  security: "tls",
  username: "alice@example.com",
  auth: "password",
  fetch_spam: false,
  enabled: true,
  apply_filters: false,
  cleanup_days: null,
  backfill_pending: false,
  last_ok_at: null,
  last_error: null,
  last_error_code: null,
  last_error_at: null,
  last_cleanup_at: null,
  last_cleanup_moved: null,
  fetched_today: 0,
  not_delivered: 0,
  last_not_delivered: null,
  deliver_folder: null,
  import: null,
};

const ctx: AccountsContext = {
  fetchEnabled: true,
  identitySmtp: false,
  lmtp: false,
  allowPlain: false,
  oauth: [],
  googleConfigured: false,
  smtpDefault: false,
  identities: [],
};

function renderIt(a: FetchAccount) {
  return renderWithIntl(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <SignInForm account={a} ctx={ctx} onDone={() => undefined} />
    </QueryClientProvider>,
  );
}

describe("SignInForm", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    api.get.mockResolvedValue({ accounts: [], lmtp: false, allow_plain: false, oauth: [] });
    api.post.mockRejectedValue(new ApiRequestError({ code: "FETCH_AUTH_FAILED", message: "Login failed", status: 400 }));
  });

  it("adds the app-password hint when Gmail refuses the password on a test", async () => {
    renderIt(account);
    fireEvent.click(screen.getByRole("button", { name: "Test connection" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toMatch(/rejected the username or password/);
    expect(alert.nextElementSibling?.textContent).toMatch(/Turn on 2-Step Verification first, then create an app password/);
  });

  it("keeps the plain error for other servers", async () => {
    renderIt({ ...account, host: "imap.example.com" });
    fireEvent.click(screen.getByRole("button", { name: "Test connection" }));
    expect((await screen.findByRole("alert")).textContent).toMatch(/rejected the username or password/);
    expect(screen.queryByText(/2-Step Verification/)).toBeNull();
  });

  it("knows Google's IMAP hosts", () => {
    expect(isGoogleHost("imap.gmail.com")).toBe(true);
    expect(isGoogleHost(" IMAP.googlemail.com ")).toBe(true);
    expect(isGoogleHost("imap.example.com")).toBe(false);
    expect(isGoogleHost("notgmail.com")).toBe(false);
  });
});

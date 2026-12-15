import { fireEvent, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { useAuthStore } from "@/stores/useAuthStore";
import type { Identity } from "@/types/identity";
import { SendThroughForm } from "../SendThrough";

const api = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn(), put: vi.fn(), del: vi.fn() }));
// Paths without the browser's zone (hooks/__tests__/fetchedTodayTimeZone.test.tsx has it).
vi.mock("@/lib/timeZoneQuery", () => ({ timeZoneQuery: () => "" }));
vi.mock("@/lib/api", () => ({ apiGet: api.get, apiPost: api.post, apiPut: api.put, apiDelete: api.del }));
vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

const identity: Identity = {
  id: 4,
  display_name: "Anna",
  email: "anna@company.example",
  signature_html: "",
  is_default: false,
  created_at: "",
  updated_at: "",
  smtp: null,
};

function renderIt(locale: "en" | "sv" = "en", id: Identity = identity) {
  return renderWithIntl(
    <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
      <SendThroughForm identity={id} onDone={() => {}} />
    </QueryClientProvider>,
    { locale },
  );
}

describe("SendThroughForm", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    useAuthStore.setState({ activeAccountId: "acc-1" });
    api.get.mockImplementation(async (path: string) => {
      if (path === "/health") return { status: "ok", capabilities: ["fetch_accounts", "identity_smtp"] };
      if (path === "/fetch-accounts") {
        return { accounts: [{ id: 7, name: "Jobb", username: "anna@work.example", host: "imap.gmail.com" }], lmtp: true, allow_plain: false, oauth: [] };
      }
      if (path.startsWith("/fetch-accounts/autoconfig")) {
        return { server: null, smtp: { source: "provider", host: "smtp.gmail.com", port: 465, security: "tls", username: "anna@work.example" }, provider: "google", hint: null };
      }
      throw new Error(path);
    });
  });

  it("sets up a custom server, tests the login and sends a test message", async () => {
    api.post.mockResolvedValueOnce({ ok: true, sent_to: null }).mockResolvedValueOnce({ ok: true, sent_to: "hek@ekblad.example" });
    api.put.mockResolvedValue({ smtp: { mode: "custom" } });
    renderIt();
    fireEvent.change(screen.getByLabelText("Send through"), { target: { value: "custom" } });
    fireEvent.change(screen.getByLabelText("SMTP server"), { target: { value: "smtp.eu.mailgun.org" } });
    fireEvent.change(screen.getByLabelText("Username"), { target: { value: "postmaster@company.example" } });
    fireEvent.change(screen.getByLabelText("Password"), { target: { value: "mg" } });
    fireEvent.click(screen.getByRole("button", { name: "Test login" }));
    await screen.findByText("Logged in to the SMTP server.");
    expect(api.post).toHaveBeenCalledWith("/identities/smtp/test", {
      mode: "custom",
      account_id: null,
      host: "smtp.eu.mailgun.org",
      port: 587,
      security: "starttls",
      username: "postmaster@company.example",
      password: "mg",
      identity_id: 4,
      send: false,
    });
    fireEvent.click(screen.getByRole("button", { name: /Send test message/ }));
    await screen.findByText("Test message sent to hek@ekblad.example.");
    fireEvent.click(screen.getByRole("button", { name: /Save/ }));
    await waitFor(() => expect(api.put).toHaveBeenCalledWith("/identities/4/smtp", expect.objectContaining({ mode: "custom", port: 587 })));
  });

  it("fills in the account's outgoing server", async () => {
    renderIt();
    await waitFor(() => expect(screen.getByRole("option", { name: "A connected account" })).toBeDefined());
    fireEvent.change(screen.getByLabelText("Send through"), { target: { value: "account" } });
    fireEvent.change(screen.getByLabelText("Account"), { target: { value: "7" } });
    await waitFor(() => expect((screen.getByLabelText("SMTP server") as HTMLInputElement).value).toBe("smtp.gmail.com"));
    expect((screen.getByLabelText("Port") as HTMLInputElement).value).toBe("465");
    expect(screen.queryByLabelText("Password")).toBeNull();
  });

  it("shows a refused login in Swedish", async () => {
    const { ApiRequestError } = await import("@/lib/apiErrors");
    api.post.mockRejectedValue(new ApiRequestError({ code: "SMTP_AUTH_FAILED", message: "auth" }, 503));
    renderIt("sv", { ...identity, smtp: { mode: "custom", account_id: null, host: "smtp.eu.mailgun.org", port: 587, security: "starttls", username: "pm", has_password: true } });
    expect(screen.getByLabelText("Skicka via")).toBeDefined();
    expect((screen.getByLabelText("Lösenord") as HTMLInputElement).placeholder).toBe("Lämna tomt för att behålla det sparade");
    fireEvent.click(screen.getByRole("button", { name: "Testa inloggningen" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).not.toBe("auth");
    expect(screen.getByRole("button", { name: /Skicka testmeddelande/ })).toBeDefined();
  });
});

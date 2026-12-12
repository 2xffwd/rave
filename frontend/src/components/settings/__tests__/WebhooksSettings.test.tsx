import { fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { DEFAULT_OPTIONS, appUrl, verifySnippets, widensWebhook, type Webhook } from "@/hooks/useWebhooks";
import { ApiRequestError } from "@/lib/apiErrors";
import { WebhooksSettings } from "../WebhooksSettings";
import { answerConfirm } from "@/test/confirm";

const h = vi.hoisted(() => ({
  create: vi.fn(),
  update: vi.fn(),
  rotate: vi.fn(),
  remove: vi.fn(),
  test: vi.fn(),
  redeliver: vi.fn(),
  list: null as unknown,
  deliveries: { attempts: [] as unknown[], events: [] as unknown[] },
  toastError: vi.fn(),
  toastSuccess: vi.fn(),
}));

vi.mock("@/hooks/useWebhooks", async (importOriginal) => {
  const real = await importOriginal<typeof import("@/hooks/useWebhooks")>();
  return {
    ...real,
    useWebhooks: () => ({ data: h.list, isLoading: false, isError: false }),
    useCreateWebhook: () => ({ mutate: h.create, isPending: false }),
    useUpdateWebhook: () => ({ mutate: h.update, isPending: false }),
    useRotateWebhookSecret: () => ({ mutate: h.rotate, isPending: false }),
    useDeleteWebhook: () => ({ mutate: h.remove, isPending: false }),
    useTestWebhook: () => ({ mutate: h.test, isPending: false }),
    useWebhookDeliveries: () => ({ data: h.deliveries, isLoading: false, isError: false }),
    useRedeliverWebhook: () => ({ mutate: h.redeliver, isPending: false }),
  };
});
vi.mock("@/hooks/useMfa", () => ({ useMfaStatus: () => ({ data: { totp_enabled: false, passkey_count: 0, second_factor_count: 0 } }) }));
vi.mock("sonner", () => ({ toast: { success: h.toastSuccess, error: h.toastError } }));

const now = Math.floor(Date.now() / 1000);
const SECRET = "whsec_c2VjcmV0LXNlY3JldC1zZWNyZXQtc2VjcmV0";

function hook(over: Partial<Webhook> = {}): Webhook {
  return {
    id: "h1",
    name: "Home automation",
    target: "https://hooks.example.com",
    events: ["message.received"],
    scopes: ["mail"],
    options: DEFAULT_OPTIONS,
    token_id: null,
    enabled: true,
    disabled_reason: null,
    fail_streak: 0,
    last_success_at: now - 600,
    last_attempt_at: now - 600,
    last_error: null,
    previous_secret_until: null,
    queued: 0,
    created_at: now - 86400,
    updated_at: now - 86400,
    ...over,
  };
}

function list(hooks: Webhook[], over: Record<string, unknown> = {}) {
  return { webhooks: hooks, max: 5, private_hosts: false, chat_available: false, login_kept: true, replay_window_secs: 300, ...over };
}

describe("WebhooksSettings", () => {
  beforeEach(() => {
    for (const f of [h.create, h.update, h.rotate, h.remove, h.test, h.redeliver, h.toastError, h.toastSuccess]) f.mockReset();
    h.list = list([hook()]);
    h.deliveries = { attempts: [], events: [] };
  });

  it("lists hooks with their state and never a full URL", () => {
    h.list = list([
      hook(),
      hook({ id: "h2", name: "Gone hook", enabled: false, disabled_reason: "gone" }),
      hook({ id: "h3", name: "Flaky", fail_streak: 3, last_error: "timeout", queued: 2 }),
    ]);
    render(<WebhooksSettings />);
    const rows = screen.getAllByTestId("webhook-row");
    expect(rows).toHaveLength(3);
    expect(within(rows[0]).getByText("Active")).toBeDefined();
    expect(within(rows[0]).getByText("https://hooks.example.com")).toBeDefined();
    expect(within(rows[0]).getByText(/Last delivered: 10 min ago/)).toBeDefined();
    expect(within(rows[1]).getByText("Off")).toBeDefined();
    expect(within(rows[1]).getByTestId("webhook-disabled-reason").textContent).toMatch(/410 Gone/);
    expect(within(rows[2]).getByText("3 failures")).toBeDefined();
    expect(within(rows[2]).getByText(/last error: timeout · 2 waiting/)).toBeDefined();
  });

  it("creates a hook for mail by default and shows the secret once with verify snippets", () => {
    h.list = list([]);
    const { rerender } = render(<WebhooksSettings />);
    expect(screen.getByText("No webhooks yet.")).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: /New webhook/ }));
    const form = screen.getByTestId("webhook-form");
    expect(within(form).getByRole("checkbox", { name: /New mail in the inbox/ }).getAttribute("aria-checked")).toBe("true");
    // Chat is not offered without chat on the server.
    expect(within(form).queryByRole("checkbox", { name: /New chat message/ })).toBeNull();
    fireEvent.change(within(form).getByLabelText("Name"), { target: { value: " Automation " } });
    fireEvent.change(within(form).getByLabelText("Address (URL)"), { target: { value: "https://hooks.example.com/in" } });
    fireEvent.click(within(form).getByRole("button", { name: "Create" }));
    expect(h.create).toHaveBeenCalledTimes(1);
    const [input, cbs] = h.create.mock.calls[0];
    expect(input).toEqual({ name: "Automation", url: "https://hooks.example.com/in", events: ["message.received"], options: { ...DEFAULT_OPTIONS, app_url: appUrl() } });
    cbs.onSuccess({ webhook: hook({ name: "Automation" }), secret: SECRET });
    rerender(<WebhooksSettings />);
    const box = screen.getByTestId("webhook-secret");
    expect(within(box).getByText(SECRET)).toBeDefined();
    expect(within(box).getByText(/shown only this once/)).toBeDefined();
    expect(box.textContent).toContain("X-Rave-Timestamp");
    fireEvent.click(within(box).getByRole("button", { name: "Done" }));
    expect(screen.queryByTestId("webhook-secret")).toBeNull();
    expect(screen.queryByText(SECRET)).toBeNull();
  });

  it("offers chat with a filter and a warning when chat is on", () => {
    h.list = list([], { chat_available: true });
    render(<WebhooksSettings />);
    fireEvent.click(screen.getByRole("button", { name: /New webhook/ }));
    const form = screen.getByTestId("webhook-form");
    expect(screen.queryByTestId("webhook-chat-options")).toBeNull();
    fireEvent.click(within(form).getByRole("checkbox", { name: /New chat message/ }));
    const opts = screen.getByTestId("webhook-chat-options");
    expect(within(opts).getByRole("radio", { name: /Those that notify me/ })).toHaveProperty("checked", true);
    expect(within(opts).getByRole("note").textContent).toMatch(/who writes to you/);
    fireEvent.click(within(opts).getByRole("radio", { name: "All messages" }));
    fireEvent.change(within(form).getByLabelText("Name"), { target: { value: "Bot" } });
    fireEvent.change(within(form).getByLabelText("Address (URL)"), { target: { value: "https://hooks.example.com" } });
    fireEvent.click(within(form).getByRole("button", { name: "Create" }));
    expect(h.create.mock.calls[0][0].events).toEqual(["message.received", "chat.message.received"]);
    expect(h.create.mock.calls[0][0].options.chat_filter).toBe("all");
  });

  it("offers task events with notes off by default and links to this page", () => {
    h.list = list([]);
    render(<WebhooksSettings />);
    fireEvent.click(screen.getByRole("button", { name: /New webhook/ }));
    const form = screen.getByTestId("webhook-form");
    expect(screen.queryByTestId("webhook-task-options")).toBeNull();
    fireEvent.click(within(form).getByRole("checkbox", { name: /New mail in the inbox/ }));
    fireEvent.click(within(form).getByRole("checkbox", { name: /Task added/ }));
    fireEvent.click(within(form).getByRole("checkbox", { name: /Task done/ }));
    const opts = screen.getByTestId("webhook-task-options");
    const notes = within(opts).getByRole("checkbox", { name: /Include the task's notes/ });
    expect(notes.getAttribute("aria-checked")).toBe("false");
    expect(opts.textContent).toMatch(/one summary event/);
    fireEvent.click(notes);
    fireEvent.change(within(form).getByLabelText("Name"), { target: { value: "Home" } });
    fireEvent.change(within(form).getByLabelText("Address (URL)"), { target: { value: "https://hooks.example.com" } });
    fireEvent.click(within(form).getByRole("button", { name: "Create" }));
    const input = h.create.mock.calls[0][0];
    expect(input.events).toEqual(["task.created", "task.completed"]);
    expect(input.options.task_notes).toBe(true);
    expect(input.options.app_url).toBe(appUrl());
    expect(appUrl()).toMatch(/^https?:\/\/[^/]+\/$/);
  });

  it("explains a refused address", () => {
    h.list = list([]);
    render(<WebhooksSettings />);
    fireEvent.click(screen.getByRole("button", { name: /New webhook/ }));
    const form = screen.getByTestId("webhook-form");
    fireEvent.change(within(form).getByLabelText("Name"), { target: { value: "Local" } });
    fireEvent.change(within(form).getByLabelText("Address (URL)"), { target: { value: "https://10.0.0.5/hook" } });
    fireEvent.click(within(form).getByRole("button", { name: "Create" }));
    h.create.mock.calls[0][1].onError(new ApiRequestError({ code: "WEBHOOK_URL_REFUSED", detail: "refused", message: "x" }, 400));
    expect(h.toastError).toHaveBeenCalledWith(expect.stringMatching(/private or local network/));
  });

  it("keeps the URL when editing and notes when a change asks for the password", () => {
    h.list = list([hook()], { chat_available: true });
    render(<WebhooksSettings />);
    fireEvent.click(screen.getByRole("button", { name: "Edit Home automation" }));
    const form = screen.getByTestId("webhook-form");
    expect(within(form).getByLabelText("Address (URL)")).toHaveProperty("value", "");
    expect(within(form).queryByText(/asks for your password/)).toBeNull();
    fireEvent.click(within(form).getByRole("checkbox", { name: /New chat message/ }));
    expect(within(form).getByText(/asks for your password/)).toBeDefined();
    fireEvent.click(within(form).getByRole("button", { name: "Save" }));
    const change = h.update.mock.calls[0][0].change;
    expect(change).not.toHaveProperty("url");
    expect(change.events).toEqual(["message.received", "chat.message.received"]);
  });

  it("sends a test and reports the answer", () => {
    render(<WebhooksSettings />);
    fireEvent.click(screen.getByRole("button", { name: "Send a test to Home automation" }));
    expect(h.test.mock.calls[0][0]).toBe("h1");
    h.test.mock.calls[0][1].onSuccess({ ok: false, status: 500, error: null, duration_ms: 12 });
    expect(h.toastError).toHaveBeenCalledWith("Test failed: HTTP 500");
  });

  it("shows the delivery log with a burst row and redelivers a failed event", () => {
    h.deliveries = {
      attempts: [
        { event_id: "e1", event_type: "message.received", at: now - 60, attempt: 2, status: 503, error: null, duration_ms: 40 },
        { event_id: "", event_type: "message.received", at: now - 120, attempt: 0, status: null, error: "burst:250", duration_ms: 0 },
      ],
      events: [{ event_id: "e1", event_type: "message.received", state: "failed", attempts: 8, created_at: now - 3600, next_attempt_at: null }],
    };
    render(<WebhooksSettings />);
    fireEvent.click(screen.getByRole("button", { name: "Deliveries" }));
    const log = screen.getByTestId("webhook-log");
    expect(within(log).getByText("HTTP 503")).toBeDefined();
    expect(within(log).getByText(/250 new messages at once/)).toBeDefined();
    expect(within(log).getByText("Failed")).toBeDefined();
    fireEvent.click(within(log).getByRole("button", { name: "Send again" }));
    expect(h.redeliver.mock.calls[0][0]).toEqual({ id: "h1", eventId: "e1" });
  });

  it("confirms before deleting and rotating", async () => {
    render(<WebhooksSettings />);
    fireEvent.click(screen.getByRole("button", { name: "Delete Home automation" }));
    await answerConfirm("Cancel");
    fireEvent.click(screen.getByRole("button", { name: "New secret" }));
    await answerConfirm("Cancel");
    expect(h.remove).not.toHaveBeenCalled();
    expect(h.rotate).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "New secret" }));
    await answerConfirm("New secret");
    expect(h.rotate.mock.calls[0][0]).toEqual({ id: "h1", grace: true });
    fireEvent.click(screen.getByRole("button", { name: "Delete Home automation" }));
    await answerConfirm("Delete");
    expect(h.remove).toHaveBeenCalledWith("h1", expect.anything());
  });

  it("warns when mail is not watched in the background", () => {
    h.list = list([hook()], { login_kept: false });
    render(<WebhooksSettings />);
    expect(screen.getByTestId("webhook-login-note")).toBeDefined();
  });

  it("disables New webhook at the limit", () => {
    h.list = list([1, 2, 3, 4, 5].map((i) => hook({ id: `h${i}`, name: `Hook ${i}` })));
    render(<WebhooksSettings />);
    expect(screen.getByRole("button", { name: /New webhook/ })).toHaveProperty("disabled", true);
  });

  it("is translated", () => {
    renderWithIntl(<WebhooksSettings />, { locale: "sv" });
    expect(screen.getAllByTestId("webhook-row")).toHaveLength(1);
    expect(screen.queryByText("New webhook")).toBeNull();
  });
});

describe("widensWebhook", () => {
  const old = hook({ options: { chat_filter: "direct_or_mention", chat_accounts: ["main"] } });
  it("is free to narrow, rename or turn off", () => {
    expect(widensWebhook(old, { name: "x" })).toBe(false);
    expect(widensWebhook(old, { enabled: false })).toBe(false);
    expect(widensWebhook(old, { url: "" })).toBe(false);
    expect(widensWebhook(old, { events: [] })).toBe(false);
    expect(widensWebhook(old, { options: { chat_filter: "notify", chat_accounts: [] } })).toBe(false);
  });
  it("asks for a new URL, more events, a wider filter, another account or turning on", () => {
    expect(widensWebhook(old, { url: "https://other.example.com" })).toBe(true);
    expect(widensWebhook(old, { events: ["chat.message.received"] })).toBe(true);
    expect(widensWebhook(old, { options: { chat_filter: "all", chat_accounts: ["main"] } })).toBe(true);
    expect(widensWebhook(old, { options: { chat_filter: "notify", chat_accounts: ["external"] } })).toBe(true);
    expect(widensWebhook({ ...old, enabled: false }, { enabled: true })).toBe(true);
    expect(widensWebhook(old, { options: { ...old.options, task_notes: true } })).toBe(true);
    expect(widensWebhook({ ...old, options: { ...old.options, task_notes: true } }, { options: { ...old.options, task_notes: false } })).toBe(false);
  });
});

describe("verifySnippets", () => {
  it("checks the timestamp window and signs ts.body", () => {
    const s = verifySnippets(300);
    expect(s.python).toContain("> 300");
    expect(s.python).toContain('ts.encode() + b"." + body');
    expect(s.python).toContain("compare_digest");
    expect(s.node).toContain("> 300");
    expect(s.node).toContain("timingSafeEqual");
  });
});

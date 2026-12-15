import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { AgentsSettings, mcpEndpoint, offeredScopes, setupSnippets } from "../AgentsSettings";
import { answerConfirm } from "@/test/confirm";

const h = vi.hoisted(() => ({
  create: vi.fn(),
  revoke: vi.fn(),
  update: vi.fn(),
  tokens: [] as unknown[],
  audit: [] as unknown[],
  demo: false,
  oauth: false,
  chat: false,
  files: false,
  enabled: [] as boolean[],
}));

vi.mock("@/hooks/useAppTokens", async (importOriginal) => {
  const real = await importOriginal<typeof import("@/hooks/useAppTokens")>();
  return {
    ...real,
    useAppTokens: (enabled = true) => {
      h.enabled.push(enabled);
      return { data: enabled ? h.tokens : undefined, isLoading: false, isError: false };
    },
    useMcpAudit: (enabled = true) => ({ data: enabled ? h.audit : undefined, isLoading: false, isError: false }),
    useCreateMcpToken: () => ({ mutate: h.create, isPending: false }),
    useRevokeAppToken: () => ({ mutate: h.revoke, isPending: false }),
    useUpdateTokenScopes: () => ({ mutate: h.update, isPending: false }),
  };
});

vi.mock("@/hooks/usePgp", () => ({ useServerCapability: (cap: string) => (cap === "demo" && h.demo) || (cap === "mcp_oauth" && h.oauth) }));
vi.mock("@/hooks/useMfa", () => ({ useMfaStatus: () => ({ data: { totp_enabled: false, passkey_count: 0, second_factor_count: 0 } }) }));
vi.mock("@/hooks/useChat", () => ({ useChatAvailable: () => h.chat }));
vi.mock("@/hooks/useFiles", () => ({ useFilesEnabled: () => h.files }));
vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

const now = Math.floor(Date.now() / 1000);
const TOKEN = "rave_0a1b2c3d4e5f60718a_c2VjcmV0LXNlY3JldC1zZWNyZXQtc2VjcmV0LXNlY3JldA";

describe("AgentsSettings", () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    h.create.mockReset();
    h.revoke.mockReset();
    h.update.mockReset();
    h.demo = false;
    h.oauth = false;
    h.chat = false;
    h.files = false;
    h.enabled = [];
    h.tokens = [
      { id: "aa", name: "Claude laptop", scope: "mail.read mail.draft calendar.read", created_at: now - 86400, last_used_at: now - 600 },
      { id: "dd", name: "Old agent", scope: "mail.read", created_at: now - 100 * 86400, last_used_at: null, expired: true },
      { id: "bb", name: "Badge script", scope: "unread:read", created_at: now - 100, last_used_at: null },
    ];
    h.audit = [
      { id: 2, at: now - 60, token_id: "aa", token_name: "Claude laptop", tool: "search_mail", args_summary: '{"query":"invoice"}', outcome: "ok", result_count: 3, error: null, duration_ms: 12 },
      { id: 1, at: now - 120, token_id: "aa", token_name: "Claude laptop", tool: "send_draft", args_summary: "{}", outcome: "error", result_count: null, error: "This token does not have the scope mail.send.", duration_ms: 2 },
      { id: 0, at: now - 180, token_id: "aa", token_name: "Claude laptop", tool: "send_draft", args_summary: "{}", outcome: "ok", result_count: 1, error: null, duration_ms: 9, detail: '{"recipients":["bob@example.com"],"subject":"Numbers","outbox_id":"o1"}' },
      { id: -1, at: now - 240, token_id: "aa", token_name: "Claude laptop", tool: "list_folders", args_summary: "{}", outcome: "limited", result_count: null, error: "Rate limit for this token reached", duration_ms: 0 },
    ];
  });

  it("lists only agent tokens with their permissions, and the endpoint", () => {
    render(<AgentsSettings />);
    const rows = screen.getAllByTestId("mcp-token-row");
    expect(rows).toHaveLength(2);
    expect(within(rows[0]).queryByTestId("mcp-token-expired")).toBeNull();
    expect(within(rows[1]).getByTestId("mcp-token-expired").textContent).toMatch(/unused for 90 days/);
    expect(within(rows[0]).getByText("Claude laptop")).toBeDefined();
    expect(within(rows[0]).getByText("Read mail")).toBeDefined();
    expect(within(rows[0]).getByText("Write drafts")).toBeDefined();
    expect(within(rows[0]).queryByText("Send drafts")).toBeNull();
    expect(within(rows[0]).getByText(/Last used 10 min ago/)).toBeDefined();
    expect(screen.queryByText("Badge script")).toBeNull();
    expect(screen.getByTestId("mcp-endpoint").textContent).toBe(mcpEndpoint());
    expect(mcpEndpoint("https://mail.example.com")).toBe("https://mail.example.com/api/mcp");
  });

  it("marks OAuth connections and says how to add Rave as a connector", async () => {
    h.oauth = true;
    h.tokens = [{ id: "cc", name: "Claude", scope: "mail.read", created_at: now - 60, last_used_at: null, oauth: true }, ...h.tokens];
    render(<AgentsSettings />);
    const rows = screen.getAllByTestId("mcp-token-row");
    expect(within(rows[0]).getByTestId("mcp-token-oauth").textContent).toBe("Connected app");
    expect(within(rows[1]).queryByTestId("mcp-token-oauth")).toBeNull();
    const connector = screen.getByTestId("mcp-connector");
    expect(connector.textContent).toContain(mcpEndpoint());
    expect(connector.textContent).toMatch(/Add custom connector/);
    fireEvent.click(within(rows[0]).getByRole("button", { name: "Revoke Claude" }));
    expect(await answerConfirm("Revoke")).toMatch(/Disconnect “Claude”/);
    expect(h.revoke).toHaveBeenCalledWith("cc", expect.anything());
  });

  it("shows no connector hint where OAuth is off", () => {
    render(<AgentsSettings />);
    expect(screen.queryByTestId("mcp-connector")).toBeNull();
  });

  it("creates a token with the default scopes ticked and send unticked, warning when send is ticked", () => {
    render(<AgentsSettings />);
    fireEvent.click(screen.getByRole("button", { name: /New agent token/ }));
    const form = screen.getByTestId("mcp-token-form");
    const box = (label: string) => within(form).getByRole("checkbox", { name: new RegExp(label) });
    expect(box("Read mail").getAttribute("aria-checked")).toBe("true");
    expect(box("Write drafts").getAttribute("aria-checked")).toBe("true");
    expect(box("Read calendar").getAttribute("aria-checked")).toBe("true");
    expect(box("Read tasks").getAttribute("aria-checked")).toBe("true");
    expect(box("Change tasks").getAttribute("aria-checked")).toBe("false");
    expect(box("Read contacts").getAttribute("aria-checked")).toBe("true");
    expect(box("Change contacts").getAttribute("aria-checked")).toBe("false");
    expect(box("Read settings").getAttribute("aria-checked")).toBe("true");
    expect(box("Organise mail").getAttribute("aria-checked")).toBe("false");
    expect(box("Send drafts").getAttribute("aria-checked")).toBe("false");
    expect(screen.queryByRole("alert")).toBeNull();

    fireEvent.click(box("Send drafts"));
    expect(screen.getByRole("alert").textContent).toMatch(/send mail in your name/);
    fireEvent.click(box("Read calendar"));
    fireEvent.click(box("Read tasks"));

    fireEvent.change(screen.getByLabelText("Token name"), { target: { value: " Claude " } });
    fireEvent.click(within(form).getByRole("button", { name: "Create" }));
    expect(h.create).toHaveBeenCalledWith(
      { name: "Claude", scopes: ["mail.read", "mail.draft", "mail.send", "contacts.read", "settings.read"] },
      expect.anything(),
    );

    const { onSuccess } = h.create.mock.calls[0][1];
    act(() => onSuccess({ id: "cc", name: "Claude", scope: "mail.read mail.draft mail.send", created_at: now, last_used_at: null, token: TOKEN }));
    const shown = screen.getByTestId("new-mcp-token");
    expect(within(shown).getByText(TOKEN)).toBeDefined();
    expect(within(shown).getByText(/shown only once/)).toBeDefined();
    // The setup snippets now carry the token, except Claude Code's: it reads
    // the token at a prompt, so it stays out of the shell's history.
    expect(screen.getByText(new RegExp(`Header: Authorization: Bearer ${TOKEN}`))).toBeDefined();
    const claudeCode = screen.getByText(/claude mcp add --transport http rave/);
    expect(claudeCode.textContent).toContain('--header "Authorization: Bearer $RAVE_MCP_TOKEN"');
    expect(claudeCode.textContent).not.toContain(TOKEN);
    expect(screen.getByText(/stays out of your shell history/)).toBeDefined();
    fireEvent.click(within(shown).getByRole("button", { name: "Done" }));
    expect(screen.queryByText(TOKEN)).toBeNull();
  });

  it("needs a name and at least one permission", () => {
    render(<AgentsSettings />);
    fireEvent.click(screen.getByRole("button", { name: /New agent token/ }));
    const form = screen.getByTestId("mcp-token-form");
    const create = within(form).getByRole("button", { name: "Create" }) as HTMLButtonElement;
    expect(create.disabled).toBe(true);
    fireEvent.change(screen.getByLabelText("Token name"), { target: { value: "x" } });
    expect(create.disabled).toBe(false);
    for (const label of ["Read mail", "Write drafts", "Read calendar", "Read tasks", "Read contacts", "Read settings"]) {
      fireEvent.click(within(form).getByRole("checkbox", { name: new RegExp(label) }));
    }
    expect(create.disabled).toBe(true);
    expect(screen.getByText("Tick at least one permission.")).toBeDefined();
  });

  it("offers changing filters, unticked, saying it only files and tags", () => {
    render(<AgentsSettings />);
    fireEvent.click(screen.getByRole("button", { name: /New agent token/ }));
    const form = screen.getByTestId("mcp-token-form");
    const box = within(form).getByRole("checkbox", { name: /Change filters/ });
    expect(box.getAttribute("aria-checked")).toBe("false");
    expect(within(form).getByText(/never forwarding, replies or deleting, and never your own filters/)).toBeDefined();
    fireEvent.click(box);
    fireEvent.change(screen.getByLabelText("Token name"), { target: { value: "Sorter" } });
    fireEvent.click(within(form).getByRole("button", { name: "Create" }));
    expect(h.create.mock.calls[0][0].scopes).toEqual(["mail.read", "mail.draft", "calendar.read", "tasks.read", "contacts.read", "settings.read", "filters.write"]);
  });

  it("offers the contact and settings permissions, explained, and lists them on tokens", () => {
    h.tokens = [{ id: "ee", name: "Address helper", scope: "contacts.read contacts.write settings.read", created_at: now - 60, last_used_at: null }];
    render(<AgentsSettings />);
    const row = screen.getByTestId("mcp-token-row");
    for (const label of ["Read contacts", "Change contacts", "Read settings"]) expect(within(row).getByText(label)).toBeDefined();
    expect(within(row).queryByText("Read mail")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /New agent token/ }));
    const form = screen.getByTestId("mcp-token-form");
    expect(within(form).getByText(/by name, company, address or phone/)).toBeDefined();
    expect(within(form).getByText(/not read-only ones/)).toBeDefined();
    expect(within(form).getByText(/vacation reply, filters and tags; never changes them/)).toBeDefined();
    expect(within(form).getByText(/change and delete events in your calendars, meetings you organize included/)).toBeDefined();
    // Changing contacts is never ticked to start with.
    fireEvent.click(within(form).getByRole("checkbox", { name: /Change contacts/ }));
    fireEvent.change(screen.getByLabelText("Token name"), { target: { value: "Helper" } });
    fireEvent.click(within(form).getByRole("button", { name: "Create" }));
    expect(h.create.mock.calls[0][0].scopes).toEqual(["mail.read", "mail.draft", "calendar.read", "tasks.read", "contacts.read", "contacts.write", "settings.read"]);
  });

  it("has every permission's label and explanation in all twelve languages", () => {
    const all = import.meta.glob("@/messages/*.json", { eager: true, import: "default" }) as Record<string, { settings: { agents: { scopes: Record<string, string> } } }>;
    const keys = ["contactsRead", "contactsWrite", "settingsRead", "filtersWrite", "mailRead", "tasksWrite", "calendarWrite", "chatRead", "chatSend", "filesRead", "filesWrite"];
    expect(Object.keys(all)).toHaveLength(12);
    for (const [file, m] of Object.entries(all)) {
      for (const k of keys) {
        expect(m.settings.agents.scopes[k], `${file} ${k}`).toBeTruthy();
        expect(m.settings.agents.scopes[`${k}Hint`], `${file} ${k}Hint`).toBeTruthy();
      }
      expect((m.settings.agents as unknown as Record<string, string>).chatSendWarning, `${file} chatSendWarning`).toBeTruthy();
    }
  });

  it("offers chat permissions only when the server has chat, never ticked, warning about sending", () => {
    expect(offeredScopes(false).some((s) => s.startsWith("chat."))).toBe(false);
    expect(offeredScopes(true)).toContain("chat.send");
    render(<AgentsSettings />);
    fireEvent.click(screen.getByRole("button", { name: /New agent token/ }));
    expect(screen.queryByRole("checkbox", { name: /Read chats/ })).toBeNull();
  });

  it("offers reading files only when the server has Files, never ticked", () => {
    expect(offeredScopes(true).some((s) => s.startsWith("files."))).toBe(false);
    expect(offeredScopes(false, true)).toContain("files.read");
    render(<AgentsSettings />);
    fireEvent.click(screen.getByRole("button", { name: /New agent token/ }));
    expect(screen.queryByRole("checkbox", { name: /Read files/ })).toBeNull();
  });

  it("creates a token that may read files", () => {
    h.files = true;
    h.tokens = [{ id: "gg", name: "File helper", scope: "files.read", created_at: now - 60, last_used_at: null }];
    render(<AgentsSettings />);
    expect(within(screen.getByTestId("mcp-token-row")).getByText("Read files")).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: /New agent token/ }));
    const form = screen.getByTestId("mcp-token-form");
    const box = within(form).getByRole("checkbox", { name: /Read files/ });
    expect(box.getAttribute("aria-checked")).toBe("false");
    expect(within(form).getByText(/download small ones; never changes them/)).toBeDefined();
    expect(within(form).getByRole("checkbox", { name: /Change files/ }).getAttribute("aria-checked")).toBe("false");
    expect(within(form).getByText(/never deletes, trashes or overwrites them/)).toBeDefined();
    fireEvent.click(box);
    fireEvent.change(screen.getByLabelText("Token name"), { target: { value: "File helper" } });
    fireEvent.click(within(form).getByRole("button", { name: "Create" }));
    expect(h.create.mock.calls[0][0].scopes).toEqual(["mail.read", "mail.draft", "calendar.read", "tasks.read", "contacts.read", "settings.read", "files.read"]);
  });

  it("creates a token that may read and send chat messages", () => {
    h.chat = true;
    h.tokens = [{ id: "ff", name: "Chat helper", scope: "chat.read chat.send", created_at: now - 60, last_used_at: null }];
    render(<AgentsSettings />);
    const row = screen.getByTestId("mcp-token-row");
    expect(within(row).getByText("Read chats")).toBeDefined();
    expect(within(row).getByText("Send chat messages").className).toMatch(/amber/);
    fireEvent.click(screen.getByRole("button", { name: /New agent token/ }));
    const form = screen.getByTestId("mcp-token-form");
    const box = (label: string) => within(form).getByRole("checkbox", { name: new RegExp(label) });
    expect(box("Read chats").getAttribute("aria-checked")).toBe("false");
    expect(box("Send chat messages").getAttribute("aria-checked")).toBe("false");
    expect(within(form).getByText(/at once and with no undo/)).toBeDefined();
    expect(screen.queryByRole("alert")).toBeNull();
    fireEvent.click(box("Read chats"));
    fireEvent.click(box("Send chat messages"));
    expect(screen.getByRole("alert").textContent).toMatch(/cannot be called back/);
    fireEvent.change(screen.getByLabelText("Token name"), { target: { value: "Chat helper" } });
    fireEvent.click(within(form).getByRole("button", { name: "Create" }));
    expect(h.create.mock.calls[0][0].scopes).toEqual(["mail.read", "mail.draft", "calendar.read", "tasks.read", "contacts.read", "settings.read", "chat.read", "chat.send"]);
  });

  it("revokes a token after confirming", async () => {
    render(<AgentsSettings />);
    const button = screen.getByRole("button", { name: "Revoke Claude laptop" });
    fireEvent.click(button);
    expect(await answerConfirm("Cancel")).toMatch(/Revoke the token “Claude laptop”/);
    expect(h.revoke).not.toHaveBeenCalled();
    fireEvent.click(button);
    await answerConfirm("Revoke");
    expect(h.revoke).toHaveBeenCalledWith("aa", expect.anything());
  });

  it("edits a token's permissions, warning about sending and noting that adding asks for the password", () => {
    render(<AgentsSettings />);
    fireEvent.click(screen.getByRole("button", { name: "Edit permissions of Claude laptop" }));
    const form = screen.getByTestId("mcp-token-edit-form");
    const box = (label: string) => within(form).getByRole("checkbox", { name: new RegExp(label) });
    expect(box("Read mail").getAttribute("aria-checked")).toBe("true");
    expect(box("Write drafts").getAttribute("aria-checked")).toBe("true");
    expect(box("Read calendar").getAttribute("aria-checked")).toBe("true");
    expect(box("Send drafts").getAttribute("aria-checked")).toBe("false");
    expect(within(form).queryByText(/asks for your password again/)).toBeNull();

    // Narrowing: no note.
    fireEvent.click(box("Read calendar"));
    expect(within(form).queryByText(/asks for your password again/)).toBeNull();
    // Widening: the send warning and the note.
    fireEvent.click(box("Send drafts"));
    expect(within(form).getByRole("alert").textContent).toMatch(/send mail in your name/);
    expect(within(form).getByText(/asks for your password again/)).toBeDefined();
    fireEvent.click(within(form).getByRole("button", { name: "Save" }));
    expect(h.update).toHaveBeenCalledWith({ id: "aa", scopes: ["mail.read", "mail.draft", "mail.send"] }, expect.anything());
    act(() => h.update.mock.calls[0][1].onSuccess());
    expect(screen.queryByTestId("mcp-token-edit-form")).toBeNull();
  });

  it("will not save a token without permissions, and keeps chat permissions it has untickable", () => {
    h.tokens = [{ id: "ff", name: "Chat helper", scope: "mail.read chat.send", created_at: now - 60, last_used_at: null }];
    render(<AgentsSettings />);
    fireEvent.click(screen.getByRole("button", { name: "Edit permissions of Chat helper" }));
    const form = screen.getByTestId("mcp-token-edit-form");
    // Chat is not offered for new tokens here, but the token's own chat permission can be removed.
    expect(within(form).queryByRole("checkbox", { name: /Read chats/ })).toBeNull();
    fireEvent.click(within(form).getByRole("checkbox", { name: /Send chat messages/ }));
    fireEvent.click(within(form).getByRole("checkbox", { name: /Read mail/ }));
    const save = within(form).getByRole("button", { name: "Save" }) as HTMLButtonElement;
    expect(save.disabled).toBe(true);
    expect(within(form).getByText("Tick at least one permission.")).toBeDefined();
    fireEvent.click(within(form).getByRole("button", { name: "Cancel" }));
    expect(screen.queryByTestId("mcp-token-edit-form")).toBeNull();
    expect(h.update).not.toHaveBeenCalled();
  });

  it("asks for the password when the server wants a re-authentication", async () => {
    const { useAgentsReauthStore } = await import("@/hooks/useReauth");
    render(<AgentsSettings />);
    expect(screen.queryByRole("dialog")).toBeNull();
    let answer: Promise<boolean> | undefined;
    act(() => {
      answer = useAgentsReauthStore.getState().ask();
    });
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByText(/give an agent more permissions/)).toBeDefined();
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await expect(answer).resolves.toBe(false);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("has the editing texts in all twelve languages", () => {
    const all = import.meta.glob("@/messages/*.json", { eager: true, import: "default" }) as Record<string, { settings: { agents: Record<string, unknown> } }>;
    for (const [file, m] of Object.entries(all)) {
      for (const k of ["edit", "editNamed", "updated", "updateFailed", "widenNote", "reauthTitle", "reauthDescription"]) {
        expect(m.settings.agents[k], `${file} ${k}`).toBeTruthy();
      }
    }
  });

  it("shows the activity log", () => {
    render(<AgentsSettings />);
    const rows = screen.getAllByTestId("mcp-audit-row");
    expect(rows).toHaveLength(4);
    expect(within(rows[0]).getByText("search_mail")).toBeDefined();
    expect(within(rows[0]).getByText("3 results")).toBeDefined();
    expect(within(rows[0]).getByText('{"query":"invoice"}')).toBeDefined();
    expect(within(rows[1]).getByText("Error")).toBeDefined();
    expect(within(rows[1]).getByText(/scope mail.send/)).toBeDefined();
    expect(within(rows[2]).getByTestId("mcp-audit-detail").textContent).toContain("bob@example.com");
    expect(within(rows[3]).getByText("Rate limited")).toBeDefined();
  });

  it("is locked in the demo and asks the server nothing", () => {
    h.demo = true;
    render(<AgentsSettings />);
    const button = screen.getByRole("button", { name: /New agent token/ });
    expect(button.getAttribute("aria-disabled")).toBe("true");
    fireEvent.click(button);
    expect(screen.queryByTestId("mcp-token-form")).toBeNull();
    expect(screen.getAllByText(/AI agents can't reach the shared demo mailbox/).length).toBeGreaterThan(0);
    expect(h.enabled.every((e) => e === false)).toBe(true);
    expect(screen.queryAllByTestId("mcp-token-row")).toHaveLength(0);
  });

  it("builds setup snippets for Claude Code, Claude Desktop and other clients", () => {
    const s = setupSnippets("https://mail.example.com/api/mcp", "T");
    expect(s.claudeCode).toBe(
      'read -rs RAVE_MCP_TOKEN\nclaude mcp add --transport http rave https://mail.example.com/api/mcp --header "Authorization: Bearer $RAVE_MCP_TOKEN"',
    );
    const desktop = JSON.parse(s.claudeDesktop);
    expect(desktop.mcpServers.rave.args).toContain("https://mail.example.com/api/mcp");
    expect(desktop.mcpServers.rave.env.AUTH_HEADER).toBe("Bearer T");
    expect(s.generic).toContain("Authorization: Bearer T");
  });

  it("speaks Swedish", () => {
    renderWithIntl(<AgentsSettings />, { locale: "sv" });
    expect(screen.getByText("AI-agenter (MCP)")).toBeDefined();
    expect(screen.getByRole("button", { name: /Ny agenttoken/ })).toBeDefined();
    expect(screen.getAllByText("Läsa post").length).toBeGreaterThan(0);
    fireEvent.click(screen.getByRole("button", { name: /Ny agenttoken/ }));
    expect(screen.getByRole("checkbox", { name: /Läsa kontakter/ }).getAttribute("aria-checked")).toBe("true");
    expect(screen.getByRole("checkbox", { name: /Ändra kontakter/ }).getAttribute("aria-checked")).toBe("false");
    expect(screen.getByRole("checkbox", { name: /Läsa inställningar/ }).getAttribute("aria-checked")).toBe("true");
    expect(screen.queryByRole("checkbox", { name: /Läsa chattar/ })).toBeNull();
    expect(screen.getByRole("button", { name: "Ändra behörigheter för Claude laptop" })).toBeDefined();
  });
});

"use client";

import { useState, type FormEvent } from "react";
import { AlertTriangle, Bot, Check, Copy, Plus } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { DemoLocked, LOCKED_CLASS, useDemo } from "@/components/shared/DemoLocked";
import {
  MCP_SCOPES,
  SCOPE_KEYS,
  SENDING,
  isMcpToken,
  useAppTokens,
  useCreateMcpToken,
  useMcpAudit,
  useRevokeAppToken,
  useUpdateTokenScopes,
  widensScopes,
  type AppToken,
  type CreatedAppToken,
  type McpScope,
} from "@/hooks/useAppTokens";
import { useChatAvailable } from "@/hooks/useChat";
import { useFilesEnabled } from "@/hooks/useFiles";
import { useServerCapability } from "@/hooks/usePgp";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { formatAgo, formatDateTime } from "./format";
import { CheckRow, SettingsBlock, SettingsLoading, SettingsPage, SettingsRow, SettingsSection } from "./SettingsUi";
import { copyText } from "@/lib/clipboard";
import { ApiRequestError } from "@/lib/apiErrors";
import { reauthenticateSecurity, useAgentsReauthStore } from "@/hooks/useReauth";
import { ReauthPrompt } from "./ReauthDialog";
import { confirmDialog } from "@/components/shared/ConfirmDialog";

/**
 * Ticked when the form opens: reading mail, contacts and settings, drafting,
 * and reading the calendar and tasks. Never sending, nor changing the
 * calendar, tasks, contacts or filters, nor chat (personal: family and work
 * chats), nor Files (private documents).
 */
export const DEFAULT_SCOPES: McpScope[] = ["mail.read", "mail.draft", "calendar.read", "tasks.read", "contacts.read", "settings.read"];

/** The scopes offered: the chat ones only when this server has chat, the Files one only with Files. */
export function offeredScopes(chat: boolean, files = false): McpScope[] {
  return MCP_SCOPES.filter((s) => (chat || !s.startsWith("chat.")) && (files || !s.startsWith("files.")));
}

/** Where AI clients reach this server: `<origin><BASE_PATH>/api/mcp`. */
export function mcpEndpoint(origin: string = typeof window === "undefined" ? "" : window.location.origin): string {
  return `${origin}${process.env.NEXT_PUBLIC_BASE_PATH || ""}/api/mcp`;
}

/** The shell variable the Claude Code snippet reads the token into. */
export const TOKEN_VARIABLE = "RAVE_MCP_TOKEN";

/**
 * Setup snippets for the clients people use most, with the token when there
 * is one. Claude Code's reads the token at a hidden prompt into a shell
 * variable instead: a token typed into the command would stay in the
 * shell's history.
 */
export function setupSnippets(endpoint: string, token: string): { claudeCode: string; claudeDesktop: string; generic: string } {
  return {
    claudeCode: [
      `read -rs ${TOKEN_VARIABLE}`,
      `claude mcp add --transport http rave ${endpoint} --header "Authorization: Bearer $${TOKEN_VARIABLE}"`,
    ].join("\n"),
    claudeDesktop: JSON.stringify(
      {
        mcpServers: {
          rave: {
            command: "npx",
            args: ["-y", "mcp-remote", endpoint, "--header", "Authorization:${AUTH_HEADER}"],
            env: { AUTH_HEADER: `Bearer ${token}` },
          },
        },
      },
      null,
      2,
    ),
    generic: `URL: ${endpoint}\nTransport: Streamable HTTP\nHeader: Authorization: Bearer ${token}`,
  };
}

export function CopyButton({ text, label }: { text: string; label: string }) {
  const tc = useTranslations("common");
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    // On failure the text stays selectable to copy by hand.
    if (!(await copyText(text))) return;
    setCopied(true);
    setTimeout(() => setCopied(false), 2000);
  };
  return (
    <Button variant="outline" size="sm" onClick={copy} aria-label={`${tc("copy")}: ${label}`}>
      {copied ? <Check className="size-3.5" /> : <Copy className="size-3.5" />}
      {copied ? tc("copied") : tc("copy")}
    </Button>
  );
}

export function CodeBlock({ code, label }: { code: string; label: string }) {
  return (
    <div className="space-y-1.5">
      <div className="flex items-center justify-between gap-2">
        <span className="text-xs font-medium text-muted-foreground">{label}</span>
        <CopyButton text={code} label={label} />
      </div>
      <pre className="overflow-x-auto whitespace-pre-wrap break-all rounded-md border border-border bg-muted px-3 py-2 font-mono text-xs">
        {code}
      </pre>
    </div>
  );
}

/** The permission checkboxes, with the warnings for the scopes that send. */
function ScopeFields({ offered, scopes, toggle }: { offered: McpScope[]; scopes: McpScope[]; toggle: (s: McpScope) => void }) {
  const t = useTranslations("settings.agents");
  const ts = useTranslations("settings.agents.scopes");
  return (
    <>
      <fieldset>
        <legend className="text-sm font-medium">{t("scopesLabel")}</legend>
        <div className="mt-1">
          {offered.map((s) => (
            <CheckRow key={s} checked={scopes.includes(s)} onChange={() => toggle(s)}>
              <span className="block">{ts(SCOPE_KEYS[s])}</span>
              <span className="block text-xs text-muted-foreground">{ts(`${SCOPE_KEYS[s]}Hint`)}</span>
            </CheckRow>
          ))}
        </div>
      </fieldset>
      {scopes.includes("mail.send") && (
        <p role="alert" className="flex items-start gap-2 rounded-md bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-400">
          <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
          {t("sendWarning")}
        </p>
      )}
      {scopes.includes("chat.send") && (
        <p role="alert" className="flex items-start gap-2 rounded-md bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-400">
          <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
          {t("chatSendWarning")}
        </p>
      )}
      {scopes.length === 0 && <p className="text-xs text-destructive">{t("noScope")}</p>}
    </>
  );
}

/** Asked for when a token gets more permissions (mounted only while asking, so no status is fetched before). */
function AgentsReauthDialog() {
  const t = useTranslations("settings.agents");
  const open = useAgentsReauthStore((s) => s.pending !== null);
  if (!open) return null;
  return (
    <ReauthPrompt
      store={useAgentsReauthStore}
      reauthenticate={reauthenticateSecurity}
      title={t("reauthTitle")}
      description={t("reauthDescription")}
      idPrefix="agents-reauth"
    />
  );
}

/**
 * Settings → AI agents (MCP): the endpoint, tokens with scopes for AI
 * assistants (Claude Desktop, Claude Code, other MCP clients), setup
 * snippets and what the agents did. The token is shown once; the server
 * keeps its hash. In the demo the controls are locked (the server refuses
 * MCP there).
 */
export function AgentsSettings() {
  const t = useTranslations("settings.agents");
  const tc = useTranslations("common");
  const demo = useDemo();
  const all = useAppTokens(!demo);
  const tokens = all.data?.filter((tok) => isMcpToken(tok.scope));
  const audit = useMcpAudit(!demo);
  const create = useCreateMcpToken();
  const revoke = useRevokeAppToken();
  const update = useUpdateTokenScopes();
  const [adding, setAdding] = useState(false);
  const [name, setName] = useState("");
  const [scopes, setScopes] = useState<McpScope[]>(DEFAULT_SCOPES);
  const [created, setCreated] = useState<CreatedAppToken | null>(null);
  const offered = offeredScopes(useChatAvailable(), useFilesEnabled());
  // Apps may connect by signing in (OAuth, claude.ai connectors).
  const oauth = useServerCapability("mcp_oauth", false);

  const endpoint = mcpEndpoint();
  const snippets = setupSnippets(endpoint, created?.token ?? "YOUR_TOKEN");
  const ts = useTranslations("settings.agents.scopes");
  const scopeLabel = (s: McpScope) => ts(SCOPE_KEYS[s]);

  const toggle = (s: McpScope) => setScopes((cur) => (cur.includes(s) ? cur.filter((x) => x !== s) : [...cur, s]));

  // Editing one token's permissions: its id and the ticked scopes.
  const [editing, setEditing] = useState<string | null>(null);
  const [editScopes, setEditScopes] = useState<McpScope[]>([]);
  const toggleEdit = (s: McpScope) => setEditScopes((cur) => (cur.includes(s) ? cur.filter((x) => x !== s) : [...cur, s]));
  const scopesOf = (token: AppToken) => MCP_SCOPES.filter((s) => token.scope.split(/\s+/).includes(s));
  // A scope the token has stays offered (to untick) even where it is no longer offered for new tokens.
  const editOffered = (token: AppToken) => MCP_SCOPES.filter((s) => offered.includes(s) || scopesOf(token).includes(s));

  const openEdit = (token: AppToken) => {
    setEditing(token.id);
    setEditScopes(scopesOf(token));
  };

  const saveEdit = (e: FormEvent, token: AppToken) => {
    e.preventDefault();
    if (editScopes.length === 0) return;
    const ordered = MCP_SCOPES.filter((s) => editScopes.includes(s));
    update.mutate(
      { id: token.id, scopes: ordered },
      {
        onSuccess: () => {
          toast.success(t("updated"));
          setEditing(null);
        },
        onError: (err) => {
          // The re-authentication was cancelled: nothing changed, the form stays open.
          if (err instanceof ApiRequestError && err.code === "REAUTH_REQUIRED") return;
          toast.error(t("updateFailed", { error: err.message }));
        },
      },
    );
  };

  const openForm = () => {
    setAdding(true);
    setName("");
    setScopes(DEFAULT_SCOPES);
  };

  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!name.trim() || scopes.length === 0) return;
    const ordered = MCP_SCOPES.filter((s) => scopes.includes(s));
    create.mutate(
      { name: name.trim(), scopes: ordered },
      {
        onSuccess: (token) => {
          setCreated(token);
          setAdding(false);
          setName("");
        },
        onError: (err) => toast.error(t("createFailed", { error: err.message })),
      },
    );
  };

  const remove = async (token: AppToken) => {
    const message = token.oauth ? t("confirmDisconnect", { name: token.name }) : t("confirmRevoke", { name: token.name });
    if (!(await confirmDialog({ message, confirmLabel: t("revoke"), destructive: true }))) return;
    revoke.mutate(token.id, {
      onSuccess: () => toast.success(t("revoked")),
      onError: (err) => toast.error(t("revokeFailed", { error: err.message })),
    });
  };

  const createButton = demo ? (
    <DemoLocked reason="lockedAgents">
      {(locked) => (
        <Button variant="outline" size="sm" className={LOCKED_CLASS} {...locked}>
          <Plus className="size-4" />
          {t("create")}
        </Button>
      )}
    </DemoLocked>
  ) : (
    !adding && (
      <Button variant="outline" size="sm" onClick={openForm}>
        <Plus className="size-4" />
        {t("create")}
      </Button>
    )
  );

  return (
    <SettingsPage title={t("title")} description={t("description")}>
      <SettingsSection title={t("endpointTitle")}>
        <SettingsRow id="setting-mcp-endpoint" label={t("endpoint")} description={t("endpointHint")}>
          <div className="flex items-center gap-2">
            <code className="select-all break-all rounded-md border border-border bg-muted px-2 py-1 font-mono text-xs" data-testid="mcp-endpoint">
              {endpoint}
            </code>
            <CopyButton text={endpoint} label={t("endpoint")} />
          </div>
        </SettingsRow>
      </SettingsSection>

      <SettingsSection id="setting-mcp" title={t("tokensTitle")} description={t("safety")} actions={createButton}>
        {created && (
          <div className="space-y-3 p-4" data-testid="new-mcp-token">
            <p className="text-sm">{t("createdFor", { name: created.name })}</p>
            <div className="flex items-center gap-2">
              <code className="min-w-0 flex-1 select-all break-all rounded-md border border-border bg-muted px-3 py-2 font-mono text-sm">
                {created.token}
              </code>
              <CopyButton text={created.token} label={t("tokenLabel")} />
            </div>
            <p role="note" className="rounded-md bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-400">
              {t("shownOnce")}
            </p>
            <div className="flex justify-end">
              <Button size="sm" onClick={() => setCreated(null)}>
                {tc("done")}
              </Button>
            </div>
          </div>
        )}
        {adding && !demo && (
          <form onSubmit={submit} className="space-y-3 p-4" data-testid="mcp-token-form">
            <Input
              autoFocus
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder={t("namePlaceholder")}
              aria-label={t("name")}
              maxLength={64}
            />
            <ScopeFields offered={offered} scopes={scopes} toggle={toggle} />
            <div className="flex gap-2">
              <Button type="submit" size="sm" disabled={!name.trim() || scopes.length === 0 || create.isPending}>
                {tc("create")}
              </Button>
              <Button type="button" variant="outline" size="sm" onClick={() => setAdding(false)}>
                {tc("cancel")}
              </Button>
            </div>
          </form>
        )}
        {all.isLoading && (
          <div className="p-4">
            <SettingsLoading label={t("loading")} />
          </div>
        )}
        {all.isError && <p className="p-4 text-sm text-destructive">{t("loadFailed")}</p>}
        {(demo || tokens?.length === 0) && !created && !adding && <p className="p-4 text-sm text-muted-foreground">{t("none")}</p>}
        {tokens?.map((token) => (
          <div key={token.id} data-testid="mcp-token-row">
            <div className="flex items-center gap-3 p-4">
              <div className="rounded-md bg-muted p-1.5 text-muted-foreground">
                <Bot className="size-4" />
              </div>
              <div className="min-w-0 flex-1">
                <div className="flex min-w-0 items-center gap-2">
                  <span className="truncate text-sm font-medium">{token.name}</span>
                  {token.oauth && (
                    <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-[11px] text-muted-foreground" data-testid="mcp-token-oauth">
                      {t("connectedApp")}
                    </span>
                  )}
                </div>
                <div className="mt-1 flex flex-wrap gap-1">
                  {MCP_SCOPES.filter((s) => token.scope.split(" ").includes(s)).map((s) => (
                    <span
                      key={s}
                      className={cn(
                        "rounded border px-1.5 py-0.5 text-[11px]",
                        SENDING.includes(s) ? "border-amber-500/40 text-amber-700 dark:text-amber-400" : "border-border text-muted-foreground",
                      )}
                    >
                      {scopeLabel(s)}
                    </span>
                  ))}
                </div>
                <p className="mt-1 text-xs text-muted-foreground">
                  {t("created", { time: formatDateTime(token.created_at) })}
                  {" · "}
                  {token.last_used_at ? t("lastUsed", { ago: formatAgo(token.last_used_at).toLocaleLowerCase() }) : t("neverUsed")}
                </p>
                {token.expired && (
                  <p className="mt-1 text-xs text-destructive" data-testid="mcp-token-expired">
                    {t("expired")}
                  </p>
                )}
              </div>
              {editing !== token.id && (
                <Button variant="outline" size="sm" onClick={() => openEdit(token)} aria-label={t("editNamed", { name: token.name })}>
                  {t("edit")}
                </Button>
              )}
              <Button
                variant="outline"
                size="sm"
                onClick={() => void remove(token)}
                disabled={revoke.isPending && revoke.variables === token.id}
                aria-label={t("revokeNamed", { name: token.name })}
              >
                {t("revoke")}
              </Button>
            </div>
            {editing === token.id && (
              <form onSubmit={(e) => saveEdit(e, token)} className="space-y-3 px-4 pb-4" data-testid="mcp-token-edit-form">
                <ScopeFields offered={editOffered(token)} scopes={editScopes} toggle={toggleEdit} />
                {widensScopes(token.scope, editScopes) && <p className="text-xs text-muted-foreground">{t("widenNote")}</p>}
                <div className="flex gap-2">
                  <Button type="submit" size="sm" disabled={editScopes.length === 0 || update.isPending}>
                    {tc("save")}
                  </Button>
                  <Button type="button" variant="outline" size="sm" onClick={() => setEditing(null)}>
                    {tc("cancel")}
                  </Button>
                </div>
              </form>
            )}
          </div>
        ))}
      </SettingsSection>

      <SettingsSection id="setting-mcp-setup" title={t("setupTitle")} description={created ? t("setupWithToken") : t("setupHint")}>
        <SettingsBlock>
          {oauth && (
            <div className="space-y-1.5" data-testid="mcp-connector">
              <CodeBlock code={endpoint} label={t("connectorTitle")} />
              <p className="text-xs text-muted-foreground">{t("connectorHint")}</p>
            </div>
          )}
          <CodeBlock code={snippets.claudeCode} label={t("setupClaudeCode")} />
          <p className="text-xs text-muted-foreground">{t("setupClaudeCodeNote")}</p>
          <CodeBlock code={snippets.claudeDesktop} label={t("setupClaudeDesktop")} />
          <CodeBlock code={snippets.generic} label={t("setupGeneric")} />
        </SettingsBlock>
      </SettingsSection>

      <SettingsSection id="setting-mcp-audit" title={t("auditTitle")} description={t("auditDescription")}>
        {audit.isError && <p className="p-4 text-sm text-destructive">{t("auditFailed")}</p>}
        {(demo || audit.data?.length === 0) && <p className="p-4 text-sm text-muted-foreground">{t("auditNone")}</p>}
        {audit.data?.map((e) => (
          <div key={e.id} className="space-y-0.5 px-4 py-2.5" data-testid="mcp-audit-row">
            <div className="flex flex-wrap items-baseline gap-x-2 text-sm">
              <span className="font-mono text-xs">{e.tool}</span>
              <span className={cn("text-xs", e.outcome === "ok" ? "text-muted-foreground" : "text-destructive")}>
                {e.outcome === "ok"
                  ? e.result_count !== null
                    ? t("auditCount", { count: e.result_count })
                    : t("auditOk")
                  : e.outcome === "limited"
                    ? t("auditLimited")
                    : t("auditError")}
              </span>
              <span className="ml-auto text-xs text-muted-foreground">
                {e.token_name} · {formatAgo(e.at)}
              </span>
            </div>
            <p className="truncate font-mono text-[11px] text-muted-foreground" title={e.args_summary}>
              {e.args_summary}
            </p>
            {e.detail && (
              <p className="truncate font-mono text-[11px]" title={e.detail} data-testid="mcp-audit-detail">
                {e.detail}
              </p>
            )}
            {e.error && <p className="text-xs text-destructive">{e.error}</p>}
          </div>
        ))}
      </SettingsSection>
      <AgentsReauthDialog />
    </SettingsPage>
  );
}

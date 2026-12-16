"use client";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { apiDelete, apiGet, apiPatch, apiPost } from "@/lib/api";
import { useAgentsReauthStore, useSecurityReauthStore, withReauth } from "@/hooks/useReauth";
import { useAuthStore } from "@/stores/useAuthStore";

/** An app token as listed (the token itself is only in the create response). */
export interface AppToken {
  id: string;
  name: string;
  scope: string;
  /** Unix seconds. */
  created_at: number;
  last_used_at: number | null;
  /** An agent token unused for 90 days: it no longer works. */
  expired?: boolean;
  /** A connection an app made by signing in with OAuth (claude.ai): no token to copy; revoking disconnects it. */
  oauth?: boolean;
}

export interface CreatedAppToken extends AppToken {
  /** `rave_<id>_<secret>`: shown once, the server keeps only a hash. */
  token: string;
  /** The user name a WebDAV client signs in with (the Rave login). */
  login?: string;
}

/** The scope of WebDAV app passwords (Files on your computer, `/dav/files/`). */
export const WEBDAV_SCOPE = "files:webdav";

/** Whether a token is a WebDAV app password. */
export function isWebdavToken(scope: string): boolean {
  return scope.split(/\s+/).includes(WEBDAV_SCOPE);
}

/**
 * The scopes of MCP tokens (Settings → AI agents); see docs/mcp.md. The chat
 * scopes are offered only when the server offers the user chat, the Files
 * scope only when the server has Files; the server refuses them otherwise.
 */
export const MCP_SCOPES = [
  "mail.read",
  "mail.draft",
  "mail.organize",
  "mail.send",
  "calendar.read",
  "calendar.write",
  "tasks.read",
  "tasks.write",
  "contacts.read",
  "contacts.write",
  "settings.read",
  "filters.write",
  "files.read",
  "files.write",
  "chat.read",
  "chat.send",
] as const;
export type McpScope = (typeof MCP_SCOPES)[number];

/** Message keys of the scopes (settings.agents.scopes.*). */
export const SCOPE_KEYS = {
  "mail.read": "mailRead",
  "mail.draft": "mailDraft",
  "mail.organize": "mailOrganize",
  "mail.send": "mailSend",
  "calendar.read": "calendarRead",
  "calendar.write": "calendarWrite",
  "tasks.read": "tasksRead",
  "tasks.write": "tasksWrite",
  "contacts.read": "contactsRead",
  "contacts.write": "contactsWrite",
  "settings.read": "settingsRead",
  "filters.write": "filtersWrite",
  "files.read": "filesRead",
  "files.write": "filesWrite",
  "chat.read": "chatRead",
  "chat.send": "chatSend",
} as const satisfies Record<McpScope, string>;

/** Scopes that send something in the user's name (marked in amber, with a warning). */
export const SENDING: readonly McpScope[] = ["mail.send", "chat.send"];

/** Whether a token is an AI agent's (MCP scopes) rather than a badge token. */
export function isMcpToken(scope: string): boolean {
  return scope.split(/\s+/).some((s) => (MCP_SCOPES as readonly string[]).includes(s));
}

/**
 * Tokens for the user's own programs: badge tokens (Settings → Security) and
 * AI agents' MCP tokens (Settings → AI agents), told apart by their scope.
 */
export function useAppTokens(enabled = true) {
  const account = useAuthStore((s) => s.activeAccountId);
  return useQuery({
    queryKey: ["app-tokens", account],
    queryFn: () => apiGet<{ tokens: AppToken[] }>("/tokens").then((r) => r.tokens),
    enabled: !!account && enabled,
  });
}

export function useCreateAppToken() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (name: string) => apiPost<CreatedAppToken>("/tokens", { name }),
    onSettled: () => qc.invalidateQueries({ queryKey: ["app-tokens"] }),
  });
}

/**
 * A WebDAV app password for one device. It can change and delete files, so
 * the server wants a recent re-authentication: on REAUTH_REQUIRED Settings →
 * Security's reauth dialog asks and the request is sent again.
 */
export function useCreateWebdavPassword() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (name: string) => withReauth(useSecurityReauthStore, () => apiPost<CreatedAppToken>("/tokens", { name, scope: WEBDAV_SCOPE })),
    onSettled: () => qc.invalidateQueries({ queryKey: ["app-tokens"] }),
  });
}

/** An agent token. One with `files.write` needs a recent re-authentication (the agents' reauth dialog asks, then it is sent again). */
export function useCreateMcpToken() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ name, scopes }: { name: string; scopes: McpScope[] }) =>
      withReauth(useAgentsReauthStore, () => apiPost<CreatedAppToken>("/tokens", { name, scopes })),
    onSettled: () => qc.invalidateQueries({ queryKey: ["app-tokens"] }),
  });
}

/** Whether going from scope list `old` to `next` adds a permission (the server then asks for the password again). */
export function widensScopes(old: string, next: readonly string[]): boolean {
  const had = old.split(/\s+/);
  return next.some((s) => !had.includes(s));
}

/**
 * Change an agent token's permissions. Adding one needs a recent
 * re-authentication: on REAUTH_REQUIRED the agents' reauth dialog asks and
 * the change is sent again.
 */
export function useUpdateTokenScopes() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ id, scopes }: { id: string; scopes: McpScope[] }) =>
      withReauth(useAgentsReauthStore, () => apiPatch<{ id: string; scope: string }>(`/tokens/${encodeURIComponent(id)}`, { scopes })),
    onSettled: () => {
      qc.invalidateQueries({ queryKey: ["app-tokens"] });
      qc.invalidateQueries({ queryKey: ["mcp-audit"] });
    },
  });
}

/** One MCP tool call, as the audit log keeps it (no message bodies). */
export interface McpAuditEntry {
  id: number;
  /** Unix seconds. */
  at: number;
  token_id: string;
  token_name: string;
  tool: string;
  /** JSON, strings cut short. */
  args_summary: string;
  /** "limited": refused by the rate limit (one entry a minute, however many). */
  outcome: "ok" | "error" | "limited";
  result_count: number | null;
  error: string | null;
  duration_ms: number;
  /** JSON: where a send or an invitation answer went (addresses, subject, organizer); never a body. */
  detail?: string | null;
}

/** What AI agents did in the last 30 days (newest first). */
export function useMcpAudit(enabled = true) {
  const account = useAuthStore((s) => s.activeAccountId);
  return useQuery({
    queryKey: ["mcp-audit", account],
    queryFn: () => apiGet<{ entries: McpAuditEntry[] }>("/mcp/audit?limit=100").then((r) => r.entries),
    enabled: !!account && enabled,
    refetchInterval: 30_000,
  });
}

export function useRevokeAppToken() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => apiDelete(`/tokens/${encodeURIComponent(id)}`),
    onSettled: () => qc.invalidateQueries({ queryKey: ["app-tokens"] }),
  });
}

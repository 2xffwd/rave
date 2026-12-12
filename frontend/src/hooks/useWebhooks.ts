"use client";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { apiDelete, apiGet, apiPatch, apiPost } from "@/lib/api";
import { useWebhooksReauthStore, withReauth } from "@/hooks/useReauth";
import { useAuthStore } from "@/stores/useAuthStore";

/** The events a hook can take (docs/webhooks.md). */
export const WEBHOOK_EVENTS = [
  "message.received",
  "chat.message.received",
  "task.created",
  "task.updated",
  "task.completed",
  "task.deleted",
] as const;
export type WebhookEvent = (typeof WEBHOOK_EVENTS)[number];
/** The task events (a storm of them goes as one `task.many_changed`). */
export const TASK_EVENTS: readonly WebhookEvent[] = ["task.created", "task.updated", "task.completed", "task.deleted"];

/** Which chat messages a hook gets. */
export type ChatFilter = "notify" | "direct_or_mention" | "all";
export const CHAT_FILTERS: readonly ChatFilter[] = ["notify", "direct_or_mention", "all"];
export type ChatAccount = "main" | "external";

export interface WebhookOptions {
  chat_filter: ChatFilter;
  chat_accounts: ChatAccount[];
  /** Task events carry the task's notes. */
  task_notes?: boolean;
  /** Where Rave is opened: task events link to the task there (set from the page). */
  app_url?: string;
}

export const DEFAULT_OPTIONS: WebhookOptions = { chat_filter: "notify", chat_accounts: ["main", "external"], task_notes: false };

/** The address this page runs at, for links in task events (`https://host/path/`). */
export function appUrl(): string {
  const { origin, pathname } = window.location;
  return origin + pathname.replace(/[^/]*$/, "");
}

/** A hook as listed: never its URL (only `scheme://host[:port]`) nor its secret. */
export interface Webhook {
  id: string;
  name: string;
  target: string;
  events: WebhookEvent[];
  scopes: string[];
  options: WebhookOptions;
  token_id: string | null;
  enabled: boolean;
  /** gone | failing | password_changed | token_revoked | account_reset | user */
  disabled_reason: string | null;
  fail_streak: number;
  /** Unix seconds. */
  last_success_at: number | null;
  last_attempt_at: number | null;
  last_error: string | null;
  previous_secret_until: number | null;
  queued: number;
  created_at: number;
  updated_at: number;
}

export interface WebhookList {
  webhooks: Webhook[];
  max: number;
  /** The administrator allows some private hosts (WEBHOOK_ALLOWED_PRIVATE_HOSTS). */
  private_hosts: boolean;
  chat_available: boolean;
  /** Rave keeps the mail login, so new mail is seen without a browser open. */
  login_kept: boolean;
  replay_window_secs: number;
}

/** A hook with its secret: in the answer to create and rotate only. */
export interface WebhookWithSecret {
  webhook: Webhook;
  secret: string;
}

export interface WebhookAttempt {
  event_id: string;
  event_type: string;
  at: number;
  attempt: number;
  status: number | null;
  /** timeout | connect | refused_host | tls | redirect | bad_url | burst:<n> */
  error: string | null;
  duration_ms: number;
}

export interface WebhookEventState {
  event_id: string;
  event_type: string;
  /** queued | delivered | failed | dropped */
  state: string;
  attempts: number;
  created_at: number;
  next_attempt_at: number | null;
}

export interface WebhookTestResult {
  ok: boolean;
  status: number | null;
  error: string | null;
  duration_ms: number;
}

const KEY = ["webhooks"];

export function useWebhooks(enabled = true) {
  const account = useAuthStore((s) => s.activeAccountId);
  return useQuery({
    queryKey: [...KEY, account],
    queryFn: () => apiGet<WebhookList>("/webhooks"),
    enabled: !!account && enabled,
  });
}

/** Calls that need a recent re-authentication ask through the webhooks' dialog and run again. */
function reauthed<T>(fn: () => Promise<T>): Promise<T> {
  return withReauth(useWebhooksReauthStore, fn);
}

export interface WebhookInput {
  name: string;
  url: string;
  events: WebhookEvent[];
  options: WebhookOptions;
}

export function useCreateWebhook() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (input: WebhookInput) => reauthed(() => apiPost<WebhookWithSecret>("/webhooks", { ...input })),
    onSettled: () => qc.invalidateQueries({ queryKey: KEY }),
  });
}

export type WebhookChange = Partial<WebhookInput> & { enabled?: boolean };

export function useUpdateWebhook() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ id, change }: { id: string; change: WebhookChange }) =>
      reauthed(() => apiPatch<{ webhook: Webhook }>(`/webhooks/${encodeURIComponent(id)}`, change)),
    onSettled: () => qc.invalidateQueries({ queryKey: KEY }),
  });
}

export function useRotateWebhookSecret() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ id, grace }: { id: string; grace: boolean }) =>
      reauthed(() => apiPost<WebhookWithSecret>(`/webhooks/${encodeURIComponent(id)}/secret`, { grace })),
    onSettled: () => qc.invalidateQueries({ queryKey: KEY }),
  });
}

export function useDeleteWebhook() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => apiDelete<{ deleted: boolean }>(`/webhooks/${encodeURIComponent(id)}`),
    onSettled: () => qc.invalidateQueries({ queryKey: KEY }),
  });
}

export function useTestWebhook() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => apiPost<WebhookTestResult>(`/webhooks/${encodeURIComponent(id)}/test`, {}),
    onSettled: (_d, _e, id) => {
      qc.invalidateQueries({ queryKey: KEY });
      qc.invalidateQueries({ queryKey: ["webhook-deliveries", id] });
    },
  });
}

export function useWebhookDeliveries(id: string | null) {
  return useQuery({
    queryKey: ["webhook-deliveries", id],
    queryFn: () =>
      apiGet<{ attempts: WebhookAttempt[]; events: WebhookEventState[] }>(`/webhooks/${encodeURIComponent(id ?? "")}/deliveries?limit=30`),
    enabled: !!id,
  });
}

export function useRedeliverWebhook() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ id, eventId }: { id: string; eventId: string }) =>
      apiPost<{ queued: boolean }>(`/webhooks/${encodeURIComponent(id)}/deliveries/${encodeURIComponent(eventId)}/redeliver`, {}),
    onSettled: (_d, _e, v) => qc.invalidateQueries({ queryKey: ["webhook-deliveries", v.id] }),
  });
}

/** Whether a change asks for the password again (the server decides; this only says so beforehand). */
export function widensWebhook(old: Webhook, change: WebhookChange): boolean {
  if (change.url !== undefined && change.url !== "") return true;
  if (change.enabled === true && !old.enabled) return true;
  if (change.events?.some((e) => !old.events.includes(e))) return true;
  if (change.options) {
    const rank = (f: ChatFilter) => CHAT_FILTERS.indexOf(f);
    if (rank(change.options.chat_filter) > rank(old.options.chat_filter)) return true;
    if (change.options.chat_accounts.some((a) => !old.options.chat_accounts.includes(a))) return true;
    if (change.options.task_notes && !old.options.task_notes) return true;
  }
  return false;
}

/** Signature checks for the secret dialog: Python and Node, timestamp window included. */
export function verifySnippets(windowSecs: number): { python: string; node: string } {
  return {
    python: [
      "import hmac, hashlib, time",
      "",
      "def verify(secret: str, headers, body: bytes) -> bool:",
      '    ts = headers["X-Rave-Timestamp"]',
      `    if abs(time.time() - int(ts)) > ${windowSecs}:`,
      "        return False",
      '    mac = hmac.new(secret.encode(), ts.encode() + b"." + body, hashlib.sha256).hexdigest()',
      '    return hmac.compare_digest("sha256=" + mac, headers["X-Rave-Signature"])',
    ].join("\n"),
    node: [
      'const crypto = require("crypto");',
      "",
      "function verify(secret, headers, rawBody) {",
      '  const ts = headers["x-rave-timestamp"];',
      `  if (Math.abs(Date.now() / 1000 - Number(ts)) > ${windowSecs}) return false;`,
      '  const mac = crypto.createHmac("sha256", secret).update(`${ts}.`).update(rawBody).digest("hex");',
      '  const a = Buffer.from(`sha256=${mac}`), b = Buffer.from(headers["x-rave-signature"] || "");',
      "  return a.length === b.length && crypto.timingSafeEqual(a, b);",
      "}",
    ].join("\n"),
  };
}

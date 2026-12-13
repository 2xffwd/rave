"use client";

import { useState, type FormEvent } from "react";
import { Plus, Webhook as WebhookIcon } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  CHAT_FILTERS,
  DEFAULT_OPTIONS,
  MAIL_FOLDERS,
  TASK_EVENTS,
  WEBHOOK_EVENTS,
  appUrl,
  useCreateWebhook,
  useDeleteWebhook,
  useRedeliverWebhook,
  useRotateWebhookSecret,
  useTestWebhook,
  useUpdateWebhook,
  useMailFolders,
  useWebhookDeliveries,
  useWebhooks,
  verifySnippets,
  widensWebhook,
  type ChatAccount,
  type ChatFilter,
  type MailFolders,
  type Webhook,
  type WebhookEvent,
  type WebhookOptions,
  type WebhookWithSecret,
} from "@/hooks/useWebhooks";
import { reauthenticateSecurity, useWebhooksReauthStore } from "@/hooks/useReauth";
import { ApiRequestError } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { decodeImapUtf7 } from "@/lib/imapUtf7";
import { cn } from "@/lib/utils";
import { CodeBlock, CopyButton } from "./AgentsSettings";
import { formatAgo } from "./format";
import { ReauthPrompt } from "./ReauthDialog";
import { CheckRow, SettingsBlock, SettingsLoading, SettingsPage, SettingsSection, StatusBadge, fieldLabelClass } from "./SettingsUi";
import { confirmDialog } from "@/components/shared/ConfirmDialog";

type EventKey = "mail" | "chat" | "taskCreated" | "taskUpdated" | "taskCompleted" | "taskDeleted";
const EVENT_KEYS: Record<WebhookEvent, EventKey> = {
  "message.received": "mail",
  "chat.message.received": "chat",
  "task.created": "taskCreated",
  "task.updated": "taskUpdated",
  "task.completed": "taskCompleted",
  "task.deleted": "taskDeleted",
};
type FoldersKey = "foldersInbox" | "foldersAll" | "foldersPicked";
const FOLDERS_KEYS: Record<MailFolders, FoldersKey> = { inbox: "foldersInbox", all: "foldersAll", picked: "foldersPicked" };
type FilterKey = "filterNotify" | "filterDirect" | "filterAll";
const FILTER_KEYS: Record<ChatFilter, FilterKey> = { notify: "filterNotify", direct_or_mention: "filterDirect", all: "filterAll" };
type ReasonKey = "reasonGone" | "reasonFailing" | "reasonPassword" | "reasonToken" | "reasonReset" | "reasonUser";
const REASON_KEYS: Record<string, ReasonKey> = {
  gone: "reasonGone",
  failing: "reasonFailing",
  password_changed: "reasonPassword",
  token_revoked: "reasonToken",
  account_reset: "reasonReset",
  user: "reasonUser",
};
const STATE_KEYS: Record<string, "stateQueued" | "stateDelivered" | "stateFailed" | "stateDropped"> = {
  queued: "stateQueued",
  delivered: "stateDelivered",
  failed: "stateFailed",
  dropped: "stateDropped",
};
type RefusedKey = "urlBad" | "urlRefused" | "urlHttp";
const REFUSED_KEYS: Record<string, RefusedKey> = { bad_url: "urlBad", refused: "urlRefused", http_not_allowed: "urlHttp" };

/** The form's fields, for a new hook or an edit. */
interface Draft {
  name: string;
  url: string;
  events: WebhookEvent[];
  options: WebhookOptions;
}

const EMPTY: Draft = { name: "", url: "", events: ["message.received"], options: DEFAULT_OPTIONS };

/** Why a save failed, in words: a refused address says what to do about it. */
function useSaveError() {
  const t = useTranslations("settings.webhooks");
  return (err: Error): string | null => {
    if (err instanceof ApiRequestError) {
      if (err.code === "REAUTH_REQUIRED") return null;
      if (err.code === "WEBHOOK_URL_REFUSED") return t(REFUSED_KEYS[err.detail ?? ""] ?? "urlBad");
      if (err.code === "WEBHOOK_LIMIT") return t("limit");
    }
    return t("saveFailed", { error: err.message });
  };
}

function HookForm({
  initial,
  old,
  chat,
  privateHosts,
  pending,
  onSubmit,
  onCancel,
}: {
  initial: Draft;
  /** The hook being edited: the URL may stay empty (kept). */
  old?: Webhook;
  chat: boolean;
  privateHosts: boolean;
  pending: boolean;
  onSubmit: (d: Draft) => void;
  onCancel: () => void;
}) {
  const t = useTranslations("settings.webhooks");
  const tc = useTranslations("common");
  const [d, setD] = useState<Draft>(initial);
  const offered = WEBHOOK_EVENTS.filter((e) => chat || e !== "chat.message.received" || d.events.includes(e));
  const toggleEvent = (e: WebhookEvent) =>
    setD((cur) => ({ ...cur, events: cur.events.includes(e) ? cur.events.filter((x) => x !== e) : [...cur.events, e] }));
  const toggleAccount = (a: ChatAccount) =>
    setD((cur) => {
      const has = cur.options.chat_accounts.includes(a);
      return { ...cur, options: { ...cur.options, chat_accounts: has ? cur.options.chat_accounts.filter((x) => x !== a) : [...cur.options.chat_accounts, a] } };
    });
  const mailFolders = useMailFolders();
  const withMail = d.events.includes("message.received");
  const withChat = d.events.includes("chat.message.received");
  const withTasks = d.events.some((e) => TASK_EVENTS.includes(e));
  const folderMode = d.options.mail_folders ?? "inbox";
  const picked = d.options.mail_folder_list ?? [];
  // Picked folders no longer in the list (renamed or deleted) stay visible, to be unticked.
  const pickable = [...mailFolders.names, ...picked.filter((f) => !mailFolders.names.includes(f))];
  const setFolderMode = (m: MailFolders) => setD((cur) => ({ ...cur, options: { ...cur.options, mail_folders: m } }));
  const togglePicked = (f: string) =>
    setD((cur) => {
      const list = cur.options.mail_folder_list ?? [];
      return { ...cur, options: { ...cur.options, mail_folder_list: list.includes(f) ? list.filter((x) => x !== f) : [...list, f] } };
    });
  const editing = old !== undefined;
  const foldersOk = !withMail || folderMode !== "picked" || picked.length > 0;
  const valid = d.name.trim() !== "" && (editing || d.url.trim() !== "") && d.events.length > 0 && foldersOk;
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!valid) return;
    // Only the picked mode keeps a list; without new-mail events the choice goes back to the inbox.
    const mode: MailFolders = withMail ? folderMode : "inbox";
    const options = { ...d.options, mail_folders: mode, mail_folder_list: mode === "picked" ? picked : [] };
    onSubmit({ ...d, name: d.name.trim(), url: d.url.trim(), options });
  };
  const widens = old !== undefined && widensWebhook(old, { events: d.events, options: d.options, url: d.url.trim() }, mailFolders.excluded);
  return (
    <form onSubmit={submit} className="space-y-3 p-4" data-testid="webhook-form">
      <div>
        <label className={fieldLabelClass} htmlFor="webhook-name">
          {t("name")}
        </label>
        <Input id="webhook-name" autoFocus value={d.name} onChange={(e) => setD({ ...d, name: e.target.value })} placeholder={t("namePlaceholder")} maxLength={64} />
      </div>
      <div>
        <label className={fieldLabelClass} htmlFor="webhook-url">
          {t("url")}
        </label>
        <Input
          id="webhook-url"
          type="url"
          inputMode="url"
          autoComplete="off"
          spellCheck={false}
          value={d.url}
          onChange={(e) => setD({ ...d, url: e.target.value })}
          placeholder={editing ? t("urlKeep") : "https://"}
        />
        <p className="mt-1 text-xs text-muted-foreground">{privateHosts ? t("urlHintPrivate") : t("urlHint")}</p>
      </div>
      <div>
        <span className={fieldLabelClass}>{t("eventsLabel")}</span>
        {offered.map((e) => (
          <CheckRow key={e} checked={d.events.includes(e)} onChange={() => toggleEvent(e)} hint={t(`${EVENT_KEYS[e]}Hint`)}>
            {t(EVENT_KEYS[e])}
          </CheckRow>
        ))}
      </div>
      {withMail && (
        <div className="space-y-2 rounded-md border border-border p-3" data-testid="webhook-mail-options">
          <span className={fieldLabelClass}>{t("foldersLabel")}</span>
          <div role="radiogroup" aria-label={t("foldersLabel")} className="space-y-1">
            {MAIL_FOLDERS.map((m) => (
              <label key={m} className="flex cursor-pointer items-center gap-2 text-sm">
                <input type="radio" name="webhook-mail-folders" checked={folderMode === m} onChange={() => setFolderMode(m)} />
                {t(FOLDERS_KEYS[m])}
              </label>
            ))}
          </div>
          {folderMode === "all" && <p className="text-xs text-muted-foreground">{t("foldersAllHint")}</p>}
          {folderMode === "picked" && (
            <div data-testid="webhook-folder-list">
              {pickable.length === 0 && <p className="text-xs text-muted-foreground">{t("foldersNone")}</p>}
              <div className="max-h-56 overflow-y-auto">
                {pickable.map((f) => (
                  <CheckRow key={f} checked={picked.includes(f)} onChange={() => togglePicked(f)}>
                    {f.toUpperCase() === "INBOX" ? t("foldersInboxName") : decodeImapUtf7(f)}
                  </CheckRow>
                ))}
              </div>
              {picked.length === 0 && <p className="text-xs text-destructive">{t("foldersPickOne")}</p>}
            </div>
          )}
          {folderMode !== "inbox" && <p className="text-xs text-muted-foreground">{t("foldersMoves")}</p>}
        </div>
      )}
      {withChat && (
        <div className="space-y-2 rounded-md border border-border p-3" data-testid="webhook-chat-options">
          <span className={fieldLabelClass}>{t("filterLabel")}</span>
          <div role="radiogroup" aria-label={t("filterLabel")} className="space-y-1">
            {CHAT_FILTERS.map((f) => (
              <label key={f} className="flex cursor-pointer items-center gap-2 text-sm">
                <input
                  type="radio"
                  name="webhook-chat-filter"
                  checked={d.options.chat_filter === f}
                  onChange={() => setD({ ...d, options: { ...d.options, chat_filter: f } })}
                />
                {t(FILTER_KEYS[f])}
              </label>
            ))}
          </div>
          <span className={fieldLabelClass}>{t("accountsLabel")}</span>
          <CheckRow checked={d.options.chat_accounts.includes("main")} onChange={() => toggleAccount("main")}>
            {t("accountMain")}
          </CheckRow>
          <CheckRow checked={d.options.chat_accounts.includes("external")} onChange={() => toggleAccount("external")}>
            {t("accountExternal")}
          </CheckRow>
          <p role="note" className="rounded-md bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-400">
            {t("chatWarning")}
          </p>
        </div>
      )}
      {withTasks && (
        <div className="space-y-2 rounded-md border border-border p-3" data-testid="webhook-task-options">
          <CheckRow
            checked={d.options.task_notes ?? false}
            onChange={() => setD({ ...d, options: { ...d.options, task_notes: !(d.options.task_notes ?? false) } })}
            hint={t("taskNotesHint")}
          >
            {t("taskNotes")}
          </CheckRow>
          <p className="text-xs text-muted-foreground">{t("taskStorms")}</p>
        </div>
      )}
      <p className="text-xs text-muted-foreground">{t("metadataOnly")}</p>
      {widens && <p className="text-xs text-muted-foreground">{t("widenNote")}</p>}
      <div className="flex gap-2">
        <Button type="submit" size="sm" disabled={!valid || pending}>
          {editing ? tc("save") : tc("create")}
        </Button>
        <Button type="button" variant="outline" size="sm" onClick={onCancel}>
          {tc("cancel")}
        </Button>
      </div>
    </form>
  );
}

/** The secret, once, with how to check it. */
function SecretBox({ shown, windowSecs, onDone }: { shown: WebhookWithSecret; windowSecs: number; onDone: () => void }) {
  const t = useTranslations("settings.webhooks");
  const tc = useTranslations("common");
  const snippets = verifySnippets(windowSecs);
  return (
    <div className="space-y-3 p-4" data-testid="webhook-secret">
      <p className="text-sm">{t("secretFor", { name: shown.webhook.name })}</p>
      <div className="flex items-center gap-2">
        <code className="min-w-0 flex-1 select-all break-all rounded-md border border-border bg-muted px-3 py-2 font-mono text-sm">{shown.secret}</code>
        <CopyButton text={shown.secret} label={t("secret")} />
      </div>
      <p role="note" className="rounded-md bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-400">
        {t("secretOnce")}
      </p>
      {shown.webhook.previous_secret_until && <p className="text-xs text-muted-foreground">{t("secretGrace")}</p>}
      <p className="text-xs text-muted-foreground">{t("verifyHint")}</p>
      <CodeBlock code={snippets.python} label="Python" />
      <CodeBlock code={snippets.node} label="Node.js" />
      <p className="text-xs text-muted-foreground">{t("homeAssistantHint")}</p>
      <div className="flex justify-end">
        <Button size="sm" onClick={onDone}>
          {tc("done")}
        </Button>
      </div>
    </div>
  );
}

function DeliveryLog({ hook }: { hook: Webhook }) {
  const t = useTranslations("settings.webhooks");
  const log = useWebhookDeliveries(hook.id);
  const redeliver = useRedeliverWebhook();
  if (log.isLoading) {
    return (
      <div className="px-4 pb-4">
        <SettingsLoading label={t("logLoading")} />
      </div>
    );
  }
  if (log.isError) return <p className="px-4 pb-4 text-sm text-destructive">{t("logFailed")}</p>;
  const attempts = log.data?.attempts ?? [];
  const events = log.data?.events ?? [];
  const again = (eventId: string) =>
    redeliver.mutate(
      { id: hook.id, eventId },
      { onSuccess: () => toast.success(t("redelivered")), onError: (err) => toast.error(t("saveFailed", { error: err.message })) },
    );
  return (
    <div className="space-y-3 px-4 pb-4" data-testid="webhook-log">
      {attempts.length === 0 && <p className="text-sm text-muted-foreground">{t("logEmpty")}</p>}
      {attempts.length > 0 && (
        <ul className="space-y-1 text-xs">
          {attempts.map((a, i) => {
            const burst = a.error?.startsWith("burst:");
            const ok = a.status !== null && a.status >= 200 && a.status < 300;
            return (
              <li key={`${a.event_id}-${a.at}-${i}`} className="flex flex-wrap items-baseline gap-x-2">
                <span className="font-mono">{a.event_type}</span>
                <span className={cn(ok ? "text-green-700 dark:text-green-400" : burst ? "text-muted-foreground" : "text-destructive")}>
                  {burst
                    ? t("logBurst", { count: Number(a.error?.slice(6) ?? 0) })
                    : [a.status !== null ? `HTTP ${a.status}` : null, a.error].filter(Boolean).join(" · ")}
                </span>
                {!burst && <span className="text-muted-foreground">{t("logAttempt", { n: a.attempt, ms: a.duration_ms })}</span>}
                <span className="ml-auto text-muted-foreground">{formatAgo(a.at)}</span>
              </li>
            );
          })}
        </ul>
      )}
      {events.some((e) => e.state !== "queued") && (
        <div>
          <span className={fieldLabelClass}>{t("eventsRecent")}</span>
          <ul className="space-y-1 text-xs">
            {events.map((e) => (
              <li key={e.event_id} className="flex flex-wrap items-center gap-x-2">
                <span className="font-mono">{e.event_type}</span>
                <StatusBadge tone={e.state === "delivered" ? "ok" : e.state === "queued" ? "muted" : "error"}>{t(STATE_KEYS[e.state] ?? "stateQueued")}</StatusBadge>
                <span className="text-muted-foreground">{formatAgo(e.created_at)}</span>
                {e.state !== "queued" && (
                  <Button variant="ghost" size="sm" className="ml-auto h-6 px-2 text-xs" onClick={() => again(e.event_id)} disabled={redeliver.isPending}>
                    {t("redeliver")}
                  </Button>
                )}
              </li>
            ))}
          </ul>
        </div>
      )}
    </div>
  );
}

function ReauthDialog() {
  const t = useTranslations("settings.webhooks");
  const open = useWebhooksReauthStore((s) => s.pending !== null);
  if (!open) return null;
  return (
    <ReauthPrompt
      store={useWebhooksReauthStore}
      reauthenticate={reauthenticateSecurity}
      title={t("reauthTitle")}
      description={t("reauthDescription")}
      idPrefix="webhooks-reauth"
    />
  );
}

/**
 * Settings → Webhooks: addresses Rave tells about new mail (the inbox or chosen folders) and
 * new chat messages (who, where, when; never the content), signed with a
 * secret shown once. For Home Assistant, n8n and agent runners that then read
 * the message through MCP (docs/webhooks.md).
 */
export function WebhooksSettings() {
  const t = useTranslations("settings.webhooks");
  const tc = useTranslations("common");
  const list = useWebhooks();
  const create = useCreateWebhook();
  const update = useUpdateWebhook();
  const rotate = useRotateWebhookSecret();
  const remove = useDeleteWebhook();
  const test = useTestWebhook();
  const saveError = useSaveError();
  const [adding, setAdding] = useState(false);
  const [editing, setEditing] = useState<string | null>(null);
  const [logOf, setLogOf] = useState<string | null>(null);
  const [shown, setShown] = useState<WebhookWithSecret | null>(null);
  const data = list.data;
  const hooks = data?.webhooks ?? [];
  const full = data ? hooks.length >= data.max : false;

  /** The folders a hook's new-mail events cover, when not only the inbox. */
  const mailScope = (hook: Webhook): string | null => {
    const mode = hook.options.mail_folders ?? "inbox";
    if (mode === "all") return t("foldersAll");
    if (mode !== "picked") return null;
    return (hook.options.mail_folder_list ?? []).map((f) => (f.toUpperCase() === "INBOX" ? t("foldersInboxName") : decodeImapUtf7(f))).join(", ");
  };

  const fail = (err: Error) => {
    const msg = saveError(err);
    if (msg) toast.error(msg);
  };

  const add = (d: Draft) =>
    create.mutate({ ...d, options: { ...d.options, app_url: appUrl() } }, {
      onSuccess: (r) => {
        setShown(r);
        setAdding(false);
      },
      onError: fail,
    });

  const save = (hook: Webhook, d: Draft) => {
    const change = { name: d.name, events: d.events, options: { ...d.options, app_url: appUrl() }, ...(d.url ? { url: d.url } : {}) };
    update.mutate(
      { id: hook.id, change },
      {
        onSuccess: () => {
          toast.success(t("saved"));
          setEditing(null);
        },
        onError: fail,
      },
    );
  };

  const setEnabled = (hook: Webhook, enabled: boolean) =>
    update.mutate({ id: hook.id, change: { enabled } }, { onSuccess: () => toast.success(enabled ? t("turnedOn") : t("turnedOff")), onError: fail });

  const newSecret = async (hook: Webhook) => {
    if (!(await confirmDialog({ message: t("confirmRotate", { name: hook.name }), confirmLabel: t("rotate") }))) return;
    rotate.mutate({ id: hook.id, grace: true }, { onSuccess: setShown, onError: fail });
  };

  const del = async (hook: Webhook) => {
    if (!(await confirmDialog({ message: t("confirmDelete", { name: hook.name }), confirmLabel: tc("delete"), destructive: true }))) return;
    remove.mutate(hook.id, { onSuccess: () => toast.success(t("deleted")), onError: fail });
  };

  const sendTest = (hook: Webhook) =>
    test.mutate(hook.id, {
      onSuccess: (r) =>
        r.ok
          ? toast.success(t("testOk", { status: r.status ?? 0, ms: r.duration_ms }))
          : toast.error(t("testFailed", { error: [r.status !== null ? `HTTP ${r.status}` : null, r.error].filter(Boolean).join(" · ") })),
      onError: (err) => toast.error(t("testFailed", { error: err.message })),
    });

  const createButton = !adding && !shown && (
    <Button variant="outline" size="sm" onClick={() => setAdding(true)} disabled={full} title={full ? t("limit") : undefined}>
      <Plus className="size-4" />
      {t("create")}
    </Button>
  );

  return (
    <SettingsPage title={t("title")} description={t("description")}>
      {data && !data.login_kept && hooks.some((h) => h.enabled && h.events.includes("message.received")) && (
        <p role="note" className="rounded-md bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-400" data-testid="webhook-login-note">
          {t("loginNotKept")}
        </p>
      )}
      <SettingsSection id="setting-webhooks" title={t("listTitle")} description={t("listDescription")} actions={createButton}>
        {shown && <SecretBox shown={shown} windowSecs={data?.replay_window_secs ?? 300} onDone={() => setShown(null)} />}
        {adding && (
          <HookForm
            initial={EMPTY}
            chat={data?.chat_available ?? false}
            privateHosts={data?.private_hosts ?? false}
            pending={create.isPending}
            onSubmit={add}
            onCancel={() => setAdding(false)}
          />
        )}
        {list.isLoading && (
          <div className="p-4">
            <SettingsLoading label={t("loading")} />
          </div>
        )}
        {list.isError && <p className="p-4 text-sm text-destructive">{t("loadFailed")}</p>}
        {data && hooks.length === 0 && !adding && !shown && <p className="p-4 text-sm text-muted-foreground">{t("none")}</p>}
        {hooks.map((hook) => (
          <div key={hook.id} data-testid="webhook-row">
            <div className="flex flex-wrap items-start gap-3 p-4">
              <div className="rounded-md bg-muted p-1.5 text-muted-foreground">
                <WebhookIcon className="size-4" />
              </div>
              <div className="min-w-0 flex-1">
                <div className="flex flex-wrap items-center gap-2">
                  <span className="truncate text-sm font-medium">{hook.name}</span>
                  {hook.enabled ? (
                    <StatusBadge tone={hook.fail_streak > 0 ? "warn" : "ok"}>{hook.fail_streak > 0 ? t("failing", { count: hook.fail_streak }) : t("active")}</StatusBadge>
                  ) : (
                    <StatusBadge tone={hook.disabled_reason === "user" ? "muted" : "error"}>{t("off")}</StatusBadge>
                  )}
                </div>
                <div className="truncate font-mono text-xs text-muted-foreground">{hook.target}</div>
                <div className="mt-1 flex flex-wrap gap-1">
                  {hook.events.map((e) => (
                    <span key={e} className="rounded border border-border px-1.5 py-0.5 text-[11px] text-muted-foreground">
                      {t(EVENT_KEYS[e])}
                      {e === "message.received" && mailScope(hook) && ` · ${mailScope(hook)}`}
                    </span>
                  ))}
                </div>
                {!hook.enabled && hook.disabled_reason && hook.disabled_reason !== "user" && (
                  <p className="mt-1 text-xs text-destructive" data-testid="webhook-disabled-reason">
                    {t(REASON_KEYS[hook.disabled_reason] ?? "reasonFailing")}
                  </p>
                )}
                <p className="mt-1 text-xs text-muted-foreground">
                  {hook.last_success_at ? t("lastSuccess", { ago: formatAgo(hook.last_success_at) }) : t("neverDelivered")}
                  {hook.last_error && ` · ${t("lastError", { error: hook.last_error })}`}
                  {hook.queued > 0 && ` · ${t("queued", { count: hook.queued })}`}
                </p>
              </div>
              <div className="flex flex-wrap gap-1.5">
                <Button variant="outline" size="sm" onClick={() => sendTest(hook)} disabled={test.isPending} aria-label={t("testNamed", { name: hook.name })}>
                  {t("test")}
                </Button>
                <Button variant="outline" size="sm" onClick={() => setLogOf(logOf === hook.id ? null : hook.id)} aria-expanded={logOf === hook.id}>
                  {t("log")}
                </Button>
                <Button variant="outline" size="sm" onClick={() => setEditing(editing === hook.id ? null : hook.id)} aria-label={t("editNamed", { name: hook.name })}>
                  {t("edit")}
                </Button>
                <Button variant="outline" size="sm" onClick={() => setEnabled(hook, !hook.enabled)}>
                  {hook.enabled ? t("turnOff") : t("turnOn")}
                </Button>
                <Button variant="outline" size="sm" onClick={() => void newSecret(hook)}>
                  {t("rotate")}
                </Button>
                <Button variant="outline" size="sm" onClick={() => void del(hook)} aria-label={t("deleteNamed", { name: hook.name })}>
                  {tc("delete")}
                </Button>
              </div>
            </div>
            {editing === hook.id && (
              <HookForm
                  initial={{ name: hook.name, url: "", events: hook.events, options: hook.options }}
                  old={hook}
                  chat={data?.chat_available ?? false}
                  privateHosts={data?.private_hosts ?? false}
                  pending={update.isPending}
                  onSubmit={(d) => save(hook, d)}
                  onCancel={() => setEditing(null)}
                />
            )}
            {logOf === hook.id && <DeliveryLog hook={hook} />}
          </div>
        ))}
      </SettingsSection>

      <SettingsSection title={t("howTitle")} card={false}>
        <SettingsBlock>
          <p className="text-sm text-muted-foreground">{t("howBody")}</p>
          <p className="text-sm text-muted-foreground">{t("howMcp")}</p>
        </SettingsBlock>
      </SettingsSection>
      <ReauthDialog />
    </SettingsPage>
  );
}

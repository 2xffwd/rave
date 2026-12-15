"use client";

import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Archive, ExternalLink, RefreshCw, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { useQuota } from "@/hooks/useQuota";
import {
  useReclaimSpace,
  useRebuildSearchIndex,
  useServerStatus,
  type BodyCacheStatus,
  type MailBackupStatus,
  type ServerStatus,
  type SignInSetup,
} from "@/hooks/useStatus";
import { clearLocalCache } from "@/lib/clearLocalCache";
import { cn } from "@/lib/utils";
import { formatAgo, formatDateTime, formatSize, oneFullStop } from "./format";
import { useTranslations } from "@/lib/i18n";
import { formatNumber } from "@/lib/i18n/format";
import { SettingsLoading, SettingsPage, SettingsRow, SettingsSection, StatusBadge } from "./SettingsUi";
import { confirmDialog } from "@/components/shared/ConfirmDialog";

export const RELEASES_URL = "https://github.com/henrikekblad/rave/releases";
/** docs/attachment-search.md: what Tika still adds, and how to run without it. */
export const TIKA_OPTIONAL_DOCS_URL = "https://github.com/henrikekblad/rave/blob/main/docs/attachment-search.md#tika-optional";

const IDLE_LABEL = {
  connected: { text: "idleConnected", tone: "ok" },
  connecting: { text: "idleConnecting", tone: "warn" },
  error: { text: "idleError", tone: "error" },
  off: { text: "idleOff", tone: "muted" },
} as const satisfies Record<ServerStatus["sync"]["idle"], { text: string; tone: "ok" | "warn" | "error" | "muted" }>;

type BackgroundKey = "bgOff" | "bgNotSetUp" | "bgWatching" | "bgStandingBy";

function backgroundText(b: ServerStatus["background"]): { key: BackgroundKey; tone: "ok" | "warn" | "muted" } {
  if (!b.enabled) return { key: "bgOff", tone: "muted" };
  if (!b.remembered) return { key: "bgNotSetUp", tone: "muted" };
  if (b.watching) return { key: "bgWatching", tone: "ok" };
  return { key: "bgStandingBy", tone: "muted" };
}

type SearchStatus = NonNullable<ServerStatus["search"]>;
type Tone = "ok" | "warn" | "error" | "muted";

/** Attachment text: who reads it (Rave itself, the built-in OCR, the optional Tika) and how far the backfill has come. */
function AttachmentIndexRow({ search }: { search: SearchStatus }) {
  const t = useTranslations("settings.status");
  const a = search.attachments;
  if (!a) {
    return (
      <SettingsRow id="setting-attachment-index" label={t("attachmentText")} description={t("tikaOffDetail")}>
        <StatusBadge tone="muted">{t("tikaOff")}</StatusBadge>
      </SettingsRow>
    );
  }
  const counts = {
    done: formatNumber(a.done),
    messages: formatNumber(a.messages),
    attachments: formatNumber(a.attachments),
  };
  const progress = a.done >= a.messages ? t("attachmentProgressDone", counts) : t("attachmentProgress", counts);
  const failures = a.failed || a.retrying ? t("attachmentFailures", { failed: a.failed, retrying: a.retrying }) : "";
  const recheck = search.recheck
    ? t("attachmentRecheck", {
        checked: formatNumber(search.recheck.checked),
        messages: counts.messages,
        requeued: formatNumber(search.recheck.requeued),
      })
    : "";
  const f = search.files_text;
  const filesText = f
    ? f.pending > 0
      ? t("filesTextProgress", { pending: formatNumber(f.pending), files: formatNumber(f.files) })
      : t("filesTextDone", { files: formatNumber(f.files), text: formatNumber(f.with_text) })
    : "";
  const description = [
    search.builtin_text ? t("builtinText") : "",
    search.builtin_text && search.tika === "connected" ? t("tikaExtra") : "",
    search.tika === "unreachable" ? t("tikaUnreachableDetail") : "",
    search.builtin_ocr ? t("ocrBuiltin") : search.ocr ? t("tikaOcr") : "",
    search.builtin_ocr && search.ocr_langs ? t("ocrLanguages", { langs: search.ocr_langs.split("+").join(", ") }) : "",
    progress,
    failures,
    recheck,
    filesText,
  ]
    .filter(Boolean)
    .join(" ");
  // A missing Tika is nothing to report: Rave reads documents itself.
  const badge: { text: string; tone: Tone } =
    search.tika === "unreachable"
      ? { text: t("tikaUnreachable"), tone: "warn" }
      : search.builtin_text
        ? { text: t("builtinTextBadge"), tone: "ok" }
        : search.tika === "connected"
          ? { text: t("tikaConnected"), tone: "ok" }
          : { text: t("ocrBuiltinBadge"), tone: "ok" };
  return (
    <SettingsRow id="setting-attachment-index" label={t("attachmentText")} description={description}>
      <StatusBadge tone={badge.tone}>{badge.text}</StatusBadge>
    </SettingsRow>
  );
}

/**
 * Tika set up, though Rave reads attachment text itself (0.18 and later): it
 * only adds the few types Rave does not read and is a second try. Not when
 * Tika does the OCR (TIKA_OCR with the built-in OCR off): then it does more.
 */
function tikaIsOptional(search: SearchStatus): boolean {
  return search.tika !== "off" && !!search.builtin_text && !(search.ocr && !search.builtin_ocr);
}

/** Administrators: Tika is optional now, with where the docs say more. */
function TikaOptionalRow() {
  const t = useTranslations("settings.status");
  return (
    <SettingsRow id="setting-tika-optional" label={t("tikaOptional")} description={t("tikaOptionalNote")}>
      <a
        href={TIKA_OPTIONAL_DOCS_URL}
        target="_blank"
        rel="noopener noreferrer"
        className="inline-flex items-center gap-1 text-sm font-medium text-primary underline-offset-4 hover:underline"
      >
        {t("tikaOptionalLink")}
        <ExternalLink className="size-3.5" />
      </a>
    </SettingsRow>
  );
}

/** Whether search still asks the mail server (SERVER_SEARCH). */
function ServerSearchRow({ search }: { search: SearchStatus }) {
  const t = useTranslations("settings.status");
  const state: { text: string; badge: string; tone: Tone } =
    search.server_search === "off"
      ? { text: t("serverSearchOff"), badge: t("serverSearchOffBadge"), tone: "muted" }
      : search.server_search === "always"
        ? { text: t("serverSearchAlways"), badge: t("serverSearchUsedBadge"), tone: "muted" }
        : search.index_complete
          ? { text: t("serverSearchSkipped"), badge: t("serverSearchSkippedBadge"), tone: "ok" }
          : { text: t("serverSearchUsed"), badge: t("serverSearchUsedBadge"), tone: "muted" };
  return (
    <SettingsRow id="setting-server-search" label={t("serverSearch")} description={state.text}>
      <StatusBadge tone={state.tone}>{state.badge}</StatusBadge>
    </SettingsRow>
  );
}

/**
 * Message bodies kept on the server: the policy, their size, and the space
 * that dropped ones left in the database file ("Reclaim space").
 */
function BodyCacheRow({ cache }: { cache: BodyCacheStatus }) {
  const t = useTranslations("settings.status");
  const reclaim = useReclaimSpace();
  const running = !!cache.reclaim?.running || reclaim.isPending;
  const policy =
    cache.recent_days == null
      ? t("bodyCacheAll")
      : t("bodyCachePolicy", { days: cache.recent_days, openDays: cache.open_days });
  const parts = [
    t("bodyCacheSize", { size: formatSize(cache.bodies_bytes) }),
    policy,
    cache.to_index > 0 ? t("bodyCacheToIndex", { count: formatNumber(cache.to_index) }) : "",
    cache.reclaim?.error
      ? t("reclaimFailed", { error: cache.reclaim.error })
      : cache.reclaim?.freed_bytes != null && cache.reclaim.finished_at
        ? oneFullStop(t("reclaimDone", { size: formatSize(cache.reclaim.freed_bytes), ago: formatAgo(cache.reclaim.finished_at).toLocaleLowerCase() }))
        : "",
  ];
  const start = async () => {
    const message =
      cache.auto_vacuum === "incremental"
        ? t("confirmReclaimIncremental", { size: formatSize(cache.reclaimable_bytes) })
        : t("confirmReclaim", { size: formatSize(cache.reclaimable_bytes), needs: formatSize(cache.reclaim_needs_bytes) });
    if (!(await confirmDialog({ message: message, confirmLabel: t("reclaimSize", { size: formatSize(cache.reclaimable_bytes) }) }))) return;
    reclaim.mutate(undefined, {
      onSuccess: () => toast.success(t("reclaimStarted")),
      onError: (e) => toast.error(t("reclaimFailed", { error: e.message })),
    });
  };
  return (
    <SettingsRow id="setting-body-cache" label={t("bodyCache")} description={parts.filter(Boolean).join(" ")}>
      <Button variant="outline" size="sm" onClick={() => void start()} disabled={running || cache.reclaimable_bytes === 0}>
        <Archive className="size-4" />
        {running
          ? t("reclaiming")
          : cache.reclaimable_bytes > 0
            ? t("reclaimSize", { size: formatSize(cache.reclaimable_bytes) })
            : t("reclaimNothing")}
      </Button>
    </SettingsRow>
  );
}

/** A copy older than this (made every hour) is out of date. */
const MAIL_BACKUP_STALE_SECONDS = 3 * 3600;

/** The server's copy of this login's mailbox (rave-admin mail-backup). */
function MailBackupSection({ backup }: { backup: MailBackupStatus }) {
  const t = useTranslations("settings.status");
  const ago = (unix: number) => formatAgo(unix).toLocaleLowerCase();
  const failing = !!backup.last_error && (!backup.last_ok_at || (backup.last_error_at ?? 0) >= backup.last_ok_at);
  // Compared with the time the page was opened.
  const [opened] = useState(() => Date.now() / 1000);
  const stale = !backup.last_ok_at || opened - backup.last_ok_at > MAIL_BACKUP_STALE_SECONDS;
  const badge: { text: string; tone: Tone } = !backup.enabled
    ? { text: t("mailBackupOff"), tone: "muted" }
    : failing
      ? { text: t("mailBackupError"), tone: "error" }
      : !backup.last_ok_at
        ? { text: t("mailBackupWaiting"), tone: "warn" }
        : stale
          ? { text: t("mailBackupStale"), tone: "warn" }
          : { text: t("mailBackupOk"), tone: "ok" };
  const description = [
    backup.enabled ? t("mailBackupAbout") : t("mailBackupOffDetail"),
    backup.last_ok_at
      ? oneFullStop(t("mailBackupLast", { count: backup.messages ?? 0, ago: ago(backup.last_ok_at) }))
      : t("mailBackupNone"),
    !failing
      ? ""
      : backup.last_error_at
        ? t("mailBackupFailed", { ago: ago(backup.last_error_at), error: backup.last_error ?? "" })
        : t("mailBackupFailedNoTime", { error: backup.last_error ?? "" }),
  ]
    .filter(Boolean)
    .join(" ");
  return (
    <SettingsSection id="setting-mail-backup" title={t("mailBackup")}>
      <SettingsRow label={t("mailBackupRow")} description={description}>
        <StatusBadge tone={badge.tone}>{badge.text}</StatusBadge>
      </SettingsRow>
    </SettingsSection>
  );
}

const SIGN_IN_PROVIDER = { google: "Google", microsoft: "Microsoft" } as const;
const SIGN_IN_VARS = {
  // The client id and secret: whether a redirect URI is set says nothing (the stack always sets them).
  google: ["GOOGLE_CLIENT_ID", "GOOGLE_CLIENT_SECRET"],
  microsoft: ["MICROSOFT_CLIENT_ID", "MICROSOFT_CLIENT_SECRET"],
} as const;

/** Administrators: which Sign in with Google / Microsoft the server offers, and why not. */
function SignInSection({ setups }: { setups: SignInSetup[] }) {
  const t = useTranslations("settings.status");
  const describe = (s: SignInSetup) => {
    if (s.state === "offered") return t("signInOfferedDetail");
    if (s.state === "off") return t("signInOffDetail", { names: SIGN_IN_VARS[s.provider].join(", ") });
    const problems = [
      s.missing.length > 0 ? t("signInMissing", { names: s.missing.join(", ") }) : "",
      s.redirect_problem === "not_https"
        ? t("signInNotHttps", { name: s.redirect_var })
        : s.redirect_problem === "no_host"
          ? t("signInNoHost", { name: s.redirect_var })
          : "",
    ].filter(Boolean);
    return t("signInIncompleteDetail", { problems: problems.join("; ") });
  };
  const badge = {
    offered: { text: t("signInOffered"), tone: "ok" },
    off: { text: t("signInOff"), tone: "muted" },
    incomplete: { text: t("signInIncomplete"), tone: "warn" },
  } as const satisfies Record<SignInSetup["state"], { text: string; tone: Tone }>;
  return (
    <SettingsSection id="setting-sign-in-status" title={t("signIn")}>
      {setups.map((s) => (
        <SettingsRow key={s.provider} label={SIGN_IN_PROVIDER[s.provider]} description={describe(s)}>
          <StatusBadge tone={badge[s.state].tone}>{badge[s.state].text}</StatusBadge>
        </SettingsRow>
      ))}
    </SettingsSection>
  );
}

/** Settings → Account → Status: sync, storage and version. */
export function StatusSettings() {
  const { data: status, isLoading, isError } = useServerStatus();
  const quota = useQuota();
  const rebuild = useRebuildSearchIndex();
  const queryClient = useQueryClient();
  const [clearing, setClearing] = useState(false);
  const t = useTranslations("settings.status");
  const ago = (unix: number) => formatAgo(unix).toLocaleLowerCase();

  const startRebuild = async () => {
    if (!(await confirmDialog({ message: t("confirmRebuild"), confirmLabel: t("rebuild") }))) return;
    rebuild.mutate(undefined, {
      onSuccess: () => toast.success(t("rebuildStarted")),
      onError: (e) => toast.error(t("rebuildFailed", { error: e.message })),
    });
  };

  const clearCache = async () => {
    if (!(await confirmDialog({ message: t("confirmClear"), confirmLabel: t("clearCache") }))) return;
    setClearing(true);
    // Empty the in-memory cache first, so it is not written back on the way out.
    queryClient.clear();
    await clearLocalCache();
    window.location.reload();
  };

  if (isLoading) return <SettingsLoading label={t("loading")} />;

  const sync = status?.sync;
  const idle = sync ? IDLE_LABEL[sync.idle] : null;
  const bg = status ? backgroundText(status.background) : null;
  const rebuilding = status?.storage.rebuild_progress != null;
  const usage = quota.data?.usage_bytes;
  const limit = quota.data?.limit_bytes;

  return (
    <SettingsPage title={t("title")} description={t("description")}>
      {isError && <p className="text-sm text-destructive">{t("loadFailed")}</p>}

      {status && sync && idle && bg && (
        <SettingsSection id="setting-sync-status" title={t("sync")}>
          <SettingsRow
            label={t("liveConnection")}
            description={
              sync.idle === "connected" && sync.idle_since
                ? t("idleSince", { time: formatDateTime(sync.idle_since) })
                : sync.idle === "error"
                  ? sync.idle_error
                    ? t("lastAttemptFailedWith", { error: sync.idle_error })
                    : t("lastAttemptFailed")
                  : t("keptOpen")
            }
          >
            <StatusBadge tone={idle.tone}>{t(idle.text)}</StatusBadge>
          </SettingsRow>
          <SettingsRow
            label={t("lastSync")}
            description={
              sync.last_error && sync.last_error_at
                ? t("lastErrorAgo", { ago: ago(sync.last_error_at), error: sync.last_error })
                : sync.worker_running
                  ? t("syncRunning")
                  : t("noSync")
            }
          >
            <span className="text-sm">{sync.last_sync ? formatAgo(sync.last_sync) : t("notSinceStart")}</span>
          </SettingsRow>
          <SettingsRow label={t("backgroundWatch")} description={t(`${bg.key}Detail`)}>
            <StatusBadge tone={bg.tone}>{t(bg.key)}</StatusBadge>
          </SettingsRow>
          <SettingsRow
            label={t("push")}
            description={
              !status.push.available
                ? t("pushUnavailable")
                : status.push.last_sent
                  ? t("lastSent", { ago: ago(status.push.last_sent) })
                  : t("noneSent")
            }
          >
            <span className="text-sm">
              {t("devices", { count: status.push.devices })}
            </span>
          </SettingsRow>
        </SettingsSection>
      )}

      {status?.other_accounts && status.other_accounts.length > 0 && (
        <SettingsSection id="setting-other-accounts-status" title={t("otherAccounts")}>
          {status.other_accounts.map((a) => {
            const failing = a.last_error && (!a.last_ok_at || (a.last_error_at ?? 0) >= a.last_ok_at);
            return (
              <SettingsRow
                key={a.id}
                label={a.name}
                description={
                  !a.enabled
                    ? t("otherAccountsOff")
                    : failing
                      ? t("otherAccountsError", { ago: ago(a.last_error_at ?? 0), error: a.last_error ?? "" })
                      : a.last_ok_at
                        ? t("otherAccountsLast", { ago: ago(a.last_ok_at) })
                        : t("otherAccountsNever")
                }
              >
                <span className="text-sm">
                  {t("otherAccountsFetched", { count: a.fetched_today })}
                  {a.not_delivered > 0 && ` · ${t("otherAccountsNotDelivered", { count: a.not_delivered })}`}
                </span>
              </SettingsRow>
            );
          })}
        </SettingsSection>
      )}

      {status?.mail_backup && <MailBackupSection backup={status.mail_backup} />}

      {status?.sign_in && status.sign_in.length > 0 && <SignInSection setups={status.sign_in} />}

      <SettingsSection id="setting-storage" title={t("storage")}>
        <SettingsRow label={t("mailbox")} description={t("mailboxDescription")}>
          <span className="text-sm">
            {quota.isLoading
              ? t("checking")
              : usage == null
                ? t("unknown")
                : limit
                  ? t("usageOf", { used: formatSize(usage), limit: formatSize(limit) })
                  : formatSize(usage)}
          </span>
        </SettingsRow>
        {status && (
          <>
            <SettingsRow
              label={t("serverCache")}
              description={t("cacheDescription", {
                messages: formatNumber(status.storage.messages_cached),
                bodies: formatNumber(status.storage.bodies_cached),
              })}
            >
              <span className="text-sm">{formatSize(status.storage.database_bytes)}</span>
            </SettingsRow>
            {status.storage.body_cache && <BodyCacheRow cache={status.storage.body_cache} />}
            {status.files && (
              <SettingsRow
                id="setting-files-usage"
                label={t("files")}
                description={t("filesDescription", {
                  files: formatNumber(status.files.files),
                  versions: formatNumber(status.files.versions),
                  trash: formatSize(status.files.trash_bytes),
                })}
              >
                <span className="text-sm" data-testid="status-files">
                  {status.files.quota_bytes
                    ? t("usageOf", { used: formatSize(status.files.used_bytes), limit: formatSize(status.files.quota_bytes) })
                    : formatSize(status.files.used_bytes)}
                </span>
              </SettingsRow>
            )}
            <SettingsRow
              id="setting-rebuild-index"
              label={t("searchIndex")}
              description={
                rebuilding
                  ? t("rebuildingProgress", { count: formatNumber(status.storage.rebuild_progress ?? 0) })
                  : t("indexDescription", {
                      size: formatSize(status.storage.search_index_bytes),
                      count: formatNumber(status.storage.indexed),
                    })
              }
            >
              <Button variant="outline" size="sm" onClick={() => void startRebuild()} disabled={rebuilding || rebuild.isPending}>
                <RefreshCw className={cn("size-4", rebuilding && "animate-spin")} />
                {rebuilding ? t("rebuilding") : t("rebuild")}
              </Button>
            </SettingsRow>
            {status.search && (
              <>
                <AttachmentIndexRow search={status.search} />
                {/* sign_in is only sent to administrators (the server decides). */}
                {status.sign_in != null && tikaIsOptional(status.search) && <TikaOptionalRow />}
                <ServerSearchRow search={status.search} />
              </>
            )}
          </>
        )}
        <SettingsRow
          id="setting-clear-cache"
          label={t("thisBrowser")}
          description={t("thisBrowserDescription")}
        >
          <Button variant="outline" size="sm" onClick={() => void clearCache()} disabled={clearing}>
            <Trash2 className="size-4" />
            {t("clearCache")}
          </Button>
        </SettingsRow>
      </SettingsSection>

      <SettingsSection id="setting-version" title={t("version")}>
        <SettingsRow label={t("rave")} description={t("server")}>
          <span className="font-mono text-sm">{status?.version ?? t("unknown")}</span>
        </SettingsRow>
        <SettingsRow
          label={t("webApp")}
          description={
            process.env.NEXT_PUBLIC_BUILD_TIME
              ? t("built", { time: formatDateTime(Date.parse(process.env.NEXT_PUBLIC_BUILD_TIME) / 1000) })
              : undefined
          }
        >
          <span className="font-mono text-sm">{process.env.NEXT_PUBLIC_APP_VERSION ?? t("unknown")}</span>
        </SettingsRow>
        <SettingsRow label={t("releaseNotes")} description={t("releaseNotesDescription")}>
          <a
            href={RELEASES_URL}
            target="_blank"
            rel="noopener noreferrer"
            className="inline-flex items-center gap-1 text-sm font-medium text-primary underline-offset-4 hover:underline"
          >
            {t("openGithub")}
            <ExternalLink className="size-3.5" />
          </a>
        </SettingsRow>
      </SettingsSection>
    </SettingsPage>
  );
}

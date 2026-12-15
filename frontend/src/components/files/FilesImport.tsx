"use client";

import { useRef, useState, type ReactNode } from "react";
import { ChevronDown, ChevronRight, FolderOpen, Loader2, Upload } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/Dialog";
import { DemoLocked, DemoNote, LOCKED_CLASS, useDemo } from "@/components/shared/DemoLocked";
import { useConnectGoogle, useGoogleCalendars } from "@/hooks/useGoogleCalendars";
import {
  driveImportOf,
  FILES_IMPORT,
  importPercent,
  useFilesImports,
  useRemoveImport,
  useResumeImport,
  useStartDriveImport,
  useStopImport,
} from "@/hooks/useFilesImport";
import { errorMessage } from "@/lib/apiErrors";
import { translate, useTranslations } from "@/lib/i18n";
import { TakeoutAborted, uploadTakeout } from "@/lib/takeoutUpload";
import { cn } from "@/lib/utils";
import { useQueryClient } from "@tanstack/react-query";
import type { FilesImportView } from "@/types/files";
import { fileSize } from "./parts";

/*
 * Files import (issue #79): Google Drive (per connected Google account) and
 * Takeout archives, with each import's progress, Stop/Resume and the
 * summary that stays after it is done.
 */

/** Today as YYYY-MM-DD (the user's day). */
function today(): string {
  const d = new Date();
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
}

/** The import's folder names in the user's language. */
export function useImportFolderNames() {
  const t = useTranslations("files.import");
  return { folder: t("folderName", { date: today() }), shared_folder: t("sharedFolderName") };
}

/** A Google Cloud console page Google gave to enable an API (https, console hosts only). */
function safeConsoleUrl(url: string | null | undefined): string | null {
  if (!url) return null;
  try {
    const u = new URL(url);
    const ok = u.protocol === "https:" && !u.username && !u.password && !u.port;
    return ok && (u.hostname === "console.developers.google.com" || u.hostname === "console.cloud.google.com") ? u.href : null;
  } catch {
    return null;
  }
}

const REASONS = [
  "too_large",
  "export_too_large",
  "shortcut",
  "form",
  "site",
  "map",
  "unsupported",
  "local_changes",
  "removed_here",
  "already_imported",
  "cannot_download",
  "gone",
  "unsafe_path",
  "encrypted",
  "link",
  "failed",
] as const;
type Reason = (typeof REASONS)[number];

function isReason(r: string): r is Reason {
  return (REASONS as readonly string[]).includes(r);
}

/** The message key of a reason code (`too_large` → `reason.tooLarge`). */
function reasonKey(r: Reason) {
  return `reason.${r.replace(/_([a-z])/g, (_, c: string) => c.toUpperCase())}` as `reason.${CamelReason}`;
}

type Camel<S extends string> = S extends `${infer H}_${infer T}` ? `${H}${Capitalize<Camel<T>>}` : S;
type CamelReason = Camel<Reason>;

/** Back from Google's consent for Drive (`?google=<outcome>&google_for=files-import`, backend routes/google_calendar.rs). */
const DRIVE_OUTCOMES = {
  connected: ["connectedDrive", "success"],
  no_drive: ["noDriveGranted", "error"],
  cancelled: ["connectCancelled", "error"],
  expired: ["connectExpired", "error"],
  unavailable: ["connectUnavailable", "error"],
  failed: ["connectFailed", "error"],
} as const;

/**
 * Started in Files → Import and back from Google: the outcome and the
 * account's address ("" when none). `null`: not back from a Drive connect.
 * Only reads the URL ([`announceDriveConnectReturn`] says it and drops it).
 */
export function driveConnectReturn(): { status: string; email: string } | null {
  const q = new URLSearchParams(window.location.search);
  if (q.get("google_for") !== "files-import") return null;
  return { status: q.get("google") ?? "failed", email: q.get("account") ?? "" };
}

/** Say how a Drive connect went (naming the account), then drop the note from the URL. */
export function announceDriveConnectReturn(r: { status: string; email: string }) {
  const [key, kind] = DRIVE_OUTCOMES[r.status as keyof typeof DRIVE_OUTCOMES] ?? DRIVE_OUTCOMES.failed;
  const text = translate("files.import")(key, { email: r.email });
  if (kind === "success") toast.success(text);
  else toast.error(text);
  history.replaceState(null, "", window.location.pathname + window.location.hash);
}

/** Approve Drive access at Google for this account (an added grant). */
function ApproveButton({ email }: { email: string }) {
  const t = useTranslations("files.import");
  const connect = useConnectGoogle();
  return (
    <Button
      variant="outline"
      size="sm"
      disabled={connect.isPending}
      onClick={() => connect.mutate({ hint: email, drive: true, returnTo: "files-import" }, { onError: (e) => toast.error(errorMessage(e)) })}
    >
      {connect.isPending && <Loader2 className="size-4 animate-spin" />}
      {t("approve")}
    </Button>
  );
}

/** Why a job stopped, translated by its code. */
function JobError({ job }: { job: FilesImportView }) {
  const t = useTranslations("files.import");
  let text: ReactNode;
  switch (job.error_code) {
    case "FILES_IMPORT_NEEDS_SCOPE":
      text = t("needsScope");
      break;
    case "FILES_IMPORT_API_DISABLED": {
      const url = safeConsoleUrl(job.error_detail);
      text = url
        ? t.rich("errApiDisabled", {
            link: (chunks) => (
              <a href={url} target="_blank" rel="noopener noreferrer" className="underline">
                {chunks}
              </a>
            ),
          })
        : t("errOther", { reason: job.error ?? "" });
      break;
    }
    case "FILES_IMPORT_SIGN_IN":
      text = t("errSignIn");
      break;
    case "FILES_QUOTA_EXCEEDED":
      text = t("errQuota");
      break;
    case "FILES_IMPORT_BAD_ARCHIVE":
      text = t("errBadArchive", { reason: job.error ?? "" });
      break;
    case "FILES_IMPORT_NO_ARCHIVE":
      text = t("errNoArchive");
      break;
    case "FILES_IMPORT_NO_GOOGLE":
      text = t("driveNotSetUp");
      break;
    default:
      text = t("errOther", { reason: job.error ?? "" });
  }
  return (
    <p className="text-xs text-destructive" role="alert">
      {text}
    </p>
  );
}

/** One import: what it is, how far it got, its buttons and its summary. */
export function ImportJobCard({ job, onOpenFolder }: { job: FilesImportView; onOpenFolder?: (id: number) => void }) {
  const t = useTranslations("files.import");
  const stop = useStopImport();
  const resume = useResumeImport();
  const remove = useRemoveImport();
  const [details, setDetails] = useState(false);
  const c = job.counts;
  const percent = importPercent(job);
  const onError = { onError: (e: Error) => toast.error(errorMessage(e)) };
  const title = job.kind === "drive" ? t("kindDrive", { email: job.account_email ?? "" }) : t("kindTakeout", { name: job.archive_name ?? "" });

  let status: string;
  if (job.state === "running" && job.phase === "list") status = t("listing");
  else if (job.state === "running") status = t("progress", { done: c.done, total: c.files, size: fileSize(c.bytes) });
  else if (job.state === "stopped") status = t("stopped", { done: c.done, total: c.files });
  else if (job.state === "done") status = t("done", { done: c.done, size: fileSize(c.bytes) });
  else status = t("failedState", { done: c.done, total: c.files });
  const waitAt = job.state === "running" && job.wait_until ? new Date(job.wait_until * 1000).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" }) : null;
  const reasons = Object.entries(job.reasons).filter(([, n]) => n > 0);

  return (
    <div className="space-y-2 rounded-md border border-border p-3" data-testid={`files-import-${job.id}`}>
      <div className="flex items-start gap-2">
        <div className="min-w-0 flex-1">
          <p className="truncate text-sm font-medium">{title}</p>
          <p className="text-xs text-muted-foreground" role="status">
            {status}
            {waitAt && ` · ${job.wait_reason === "rate_limited" ? t("waitRateLimited", { time: waitAt }) : t("waitBackoff", { time: waitAt })}`}
          </p>
        </div>
        <div className="flex shrink-0 gap-1">
          {job.state === "running" && (
            <Button size="sm" variant="outline" disabled={stop.isPending} onClick={() => stop.mutate(job.id, onError)}>
              {t("stop")}
            </Button>
          )}
          {(job.state === "stopped" || job.state === "error") && (
            <Button size="sm" variant="outline" disabled={resume.isPending} onClick={() => resume.mutate(job.id, onError)}>
              {t("resume")}
            </Button>
          )}
          {job.kind === "takeout" && job.state !== "running" && (
            <Button size="sm" variant="ghost" disabled={remove.isPending} onClick={() => remove.mutate(job.id, onError)}>
              {t("remove")}
            </Button>
          )}
        </div>
      </div>
      {job.state === "running" && (
        <div role="progressbar" aria-label={title} aria-valuemin={0} aria-valuemax={100} aria-valuenow={percent} className="h-1.5 overflow-hidden rounded-full bg-muted">
          <div className="h-full rounded-full bg-primary transition-[width]" style={{ width: `${percent}%` }} />
        </div>
      )}
      {job.state === "error" && <JobError job={job} />}
      {job.state === "error" && job.error_code === "FILES_IMPORT_NEEDS_SCOPE" && job.account_email && <ApproveButton email={job.account_email} />}
      {(c.skipped > 0 || c.failed > 0 || job.shared_left_out > 0) && (
        <div className="space-y-1 text-xs text-muted-foreground">
          <p>
            {[c.skipped > 0 && t("skippedCount", { count: c.skipped }), c.failed > 0 && t("failedCount", { count: c.failed })].filter(Boolean).join(" · ")}
          </p>
          {job.shared_left_out > 0 && <p>{t("sharedLeftOut", { count: job.shared_left_out })}</p>}
          {(c.skipped > 0 || c.failed > 0) && (
            <button type="button" className="inline-flex items-center gap-1 underline underline-offset-2" aria-expanded={details} onClick={() => setDetails((d) => !d)}>
              {details ? <ChevronDown className="size-3" /> : <ChevronRight className="size-3" />}
              {t("showSkipped")}
            </button>
          )}
          {details && (
            <div className="space-y-1" data-testid="files-import-summary">
              <ul>
                {reasons.map(([r, n]) => (
                  <li key={r}>{t("reasonCount", { reason: isReason(r) ? t(reasonKey(r)) : r, count: n })}</li>
                ))}
              </ul>
              <ul className="max-h-40 overflow-y-auto rounded border border-border bg-background p-2">
                {job.not_imported.map((n, i) => (
                  <li key={`${n.name}-${i}`} className="truncate">
                    <span className="text-foreground">{n.name}</span>
                    {" — "}
                    {n.state === "failed" ? n.reason : isReason(n.reason) ? t(reasonKey(n.reason)) : n.reason}
                  </li>
                ))}
              </ul>
            </div>
          )}
        </div>
      )}
      {job.root_id !== null && onOpenFolder && (
        <button type="button" className="inline-flex items-center gap-1 text-xs underline underline-offset-2" onClick={() => onOpenFolder(job.root_id as number)}>
          <FolderOpen className="size-3.5" />
          {t("openFolder", { name: job.root_name ?? "" })}
        </button>
      )}
    </div>
  );
}

/**
 * Start (or run again) the import of one Google account's Drive: the
 * Shared with me choice, Approve access at Google when the grant lacks
 * Drive, and its job when there is one.
 */
export function DriveImportControls({
  account,
  job,
  onOpenFolder,
  showEmail = false,
  highlight = false,
}: {
  account: { id: number; email: string; drive_scope?: boolean };
  job?: FilesImportView;
  onOpenFolder?: (id: number) => void;
  /** In the Files dialog, which lists every Google account: name the account. */
  showEmail?: boolean;
  /** Just connected at Google (back from its consent): marked, and scrolled to. */
  highlight?: boolean;
}) {
  const t = useTranslations("files.import");
  const start = useStartDriveImport();
  const connect = useConnectGoogle();
  const names = useImportFolderNames();
  const [shared, setShared] = useState(job?.shared ?? false);
  const running = job?.state === "running";
  const needsScope = account.drive_scope === false;
  const go = () =>
    start.mutate(
      { account_id: account.id, shared, ...names },
      {
        onSuccess: (r) => {
          if (r.needs_scope) connect.mutate({ hint: account.email, drive: true, returnTo: "files-import" }, { onError: (e) => toast.error(errorMessage(e)) });
        },
        onError: (e) => toast.error(errorMessage(e)),
      },
    );
  return (
    <div
      className={cn("space-y-2", highlight && "rounded-md p-2 ring-2 ring-primary")}
      data-testid={`drive-import-${account.id}`}
      data-highlight={highlight || undefined}
      ref={highlight ? (el) => el?.scrollIntoView?.({ block: "nearest" }) : undefined}
    >
      {showEmail && <p className="text-sm font-medium">{account.email}</p>}
      {!running && (
        <div className="space-y-2">
          <label className="flex items-center gap-2 text-sm">
            <input type="checkbox" checked={shared} onChange={(e) => setShared(e.target.checked)} />
            {t("includeShared")}
          </label>
          {needsScope && <p className="text-xs text-muted-foreground">{t("needsScope")}</p>}
          <Button size="sm" onClick={go} disabled={start.isPending || connect.isPending}>
            {(start.isPending || connect.isPending) && <Loader2 className="size-4 animate-spin" />}
            {needsScope ? t("approve") : job?.state === "done" ? t("runAgain") : t("start", { email: account.email })}
          </Button>
          {job?.state === "done" && <p className="text-xs text-muted-foreground">{t("runAgainHint")}</p>}
        </div>
      )}
      {job && <ImportJobCard job={job} onOpenFolder={onOpenFolder} />}
    </div>
  );
}

/** Upload a Takeout archive (with its progress, cancellable). */
function TakeoutUpload({ maxBytes }: { maxBytes: number }) {
  const t = useTranslations("files.import");
  const qc = useQueryClient();
  const names = useImportFolderNames();
  const input = useRef<HTMLInputElement>(null);
  const [upload, setUpload] = useState<{ name: string; percent: number; abort: AbortController } | null>(null);
  const pick = (file: File | undefined) => {
    if (!file) return;
    if (file.size > maxBytes) {
      toast.error(t("archiveTooLarge", { max: fileSize(maxBytes) }));
      return;
    }
    const abort = new AbortController();
    setUpload({ name: file.name, percent: 0, abort });
    uploadTakeout(file, names.folder, (loaded, total) => setUpload((u) => u && { ...u, percent: total ? Math.floor((loaded / total) * 100) : 0 }), abort.signal)
      .then(() => void qc.invalidateQueries({ queryKey: FILES_IMPORT }))
      .catch((e) => {
        if (!(e instanceof TakeoutAborted)) toast.error(errorMessage(e));
      })
      .finally(() => setUpload(null));
  };
  return (
    <div className="space-y-2">
      <p className="text-xs text-muted-foreground">{t("takeoutHint", { max: fileSize(maxBytes) })}</p>
      <input
        ref={input}
        type="file"
        accept=".zip,application/zip"
        className="hidden"
        aria-label={t("chooseArchive")}
        data-testid="takeout-input"
        onChange={(e) => {
          pick(e.target.files?.[0]);
          e.target.value = "";
        }}
      />
      {upload ? (
        <div className="space-y-1">
          <p className="text-xs" role="status">
            {t("uploading", { name: upload.name, percent: upload.percent })}
          </p>
          <div className="h-1.5 overflow-hidden rounded-full bg-muted">
            <div className="h-full rounded-full bg-primary" style={{ width: `${upload.percent}%` }} />
          </div>
          <Button size="sm" variant="ghost" onClick={() => upload.abort.abort()}>
            {t("cancelUpload")}
          </Button>
        </div>
      ) : (
        <Button size="sm" variant="outline" onClick={() => input.current?.click()}>
          <Upload className="size-4" />
          {t("chooseArchive")}
        </Button>
      )}
    </div>
  );
}

/** Files → Import: Google Drive per connected Google account, a Takeout archive, and the imports so far. */
export function FilesImportDialog({
  onClose,
  onOpenFolder,
  connected,
}: {
  onClose: () => void;
  onOpenFolder?: (id: number) => void;
  /** The Google account just connected for Drive (back from Google's consent): marked in the list. */
  connected?: string;
}) {
  const t = useTranslations("files.import");
  const demo = useDemo();
  const imports = useFilesImports();
  // The demo refuses Google's calendar list (and every import): not asked.
  const google = useGoogleCalendars(!demo);
  const jobs = imports.data?.jobs ?? [];
  const accounts = google.data?.accounts ?? [];
  const configured = imports.data?.google_configured ?? google.data?.configured ?? false;
  const open = onOpenFolder
    ? (id: number) => {
        onOpenFolder(id);
        onClose();
      }
    : undefined;
  return (
    <Dialog title={t("title")} description={t("description")} onClose={onClose} size="lg" testId="files-import-dialog">
      <div className="space-y-5">
        {demo && (
          <p className="rounded-md border border-border bg-muted/50 p-3 text-sm" role="note" data-testid="files-import-demo">
            {t("demoOff")}
          </p>
        )}
        <section className="space-y-2">
          <h3 className="text-sm font-medium">{t("driveTitle")}</h3>
          <p className="text-xs text-muted-foreground">{t("driveHint")}</p>
          {demo ? (
            <DemoNote text={translate("demo")("lockedServers")} />
          ) : !configured ? (
            <p className="text-xs text-muted-foreground">{t("driveNotSetUp")}</p>
          ) : accounts.length === 0 ? (
            <p className="text-xs text-muted-foreground">{t("driveNoGoogle")}</p>
          ) : (
            <div className="space-y-4">
              {accounts.map((a) => (
                <DriveImportControls
                  key={a.id}
                  account={a}
                  job={driveImportOf(jobs, a.email)}
                  onOpenFolder={open}
                  showEmail
                  highlight={!!connected && a.email.toLowerCase() === connected.toLowerCase()}
                />
              ))}
            </div>
          )}
        </section>
        <section className="space-y-2">
          <h3 className="text-sm font-medium">{t("takeoutTitle")}</h3>
          {demo ? (
            <DemoLocked reason="lockedUploads" align="start">
              {(locked) => (
                <Button size="sm" variant="outline" className={LOCKED_CLASS} {...locked} data-testid="takeout-locked">
                  <Upload className="size-4" />
                  {t("chooseArchive")}
                </Button>
              )}
            </DemoLocked>
          ) : (
            <TakeoutUpload maxBytes={imports.data?.max_archive_bytes ?? 2 * 1024 * 1024 * 1024} />
          )}
        </section>
        {jobs.some((j) => j.kind === "takeout" || !accounts.some((a) => driveImportOf([j], a.email))) && (
          <section className={cn("space-y-2")}>
            <h3 className="text-sm font-medium">{t("imports")}</h3>
            {jobs
              .filter((j) => j.kind === "takeout" || !accounts.some((a) => driveImportOf([j], a.email)))
              .map((j) => (
                <ImportJobCard key={j.id} job={j} onOpenFolder={open} />
              ))}
          </section>
        )}
      </div>
    </Dialog>
  );
}

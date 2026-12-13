"use client";

import { useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Archive, Loader2, Play, Square } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  useImportEstimate,
  useImportStart,
  useImportStatus,
  useImportStop,
  type FetchAccount,
  type ImportJob,
} from "@/hooks/useFetchAccounts";
import { errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { formatDateTime, formatFileSize, formatNumber } from "@/lib/i18n/format";
import { SourceCleanupPanel } from "./SourceCleanupPanel";

const WAIT_KEY = {
  budget: "waitBudget",
  lockout: "waitLockout",
  backoff: "waitBackoff",
  login: "waitLogin",
  sign_in: "waitSignIn",
  indexing: "waitIndexing",
} as const;

/** How far an import is, in percent of the estimate (0–99 until done). */
export function importPercent(job: ImportJob): number {
  if (job.state === "done") return 100;
  const total = job.total_estimate ?? 0;
  if (total <= 0) return 0;
  return Math.min(99, Math.floor((job.counts.processed / total) * 100));
}

/** What the import did: imported, already here, drafts, too large, failed (and why). */
function Summary({ job }: { job: ImportJob }) {
  const t = useTranslations("settings.accounts.import");
  const c = job.counts;
  return (
    <div className="space-y-1 text-xs text-muted-foreground" data-testid="import-summary">
      <p>
        {t("summary", {
          imported: formatNumber(c.imported),
          here: formatNumber(c.already_here),
          drafts: formatNumber(c.drafts),
          tooLarge: formatNumber(c.too_large),
          failed: formatNumber(c.failed),
        })}
      </p>
      {c.deleted_here > 0 && <p>{t("deletedHere", { count: c.deleted_here })}</p>}
      {job.failures.length > 0 && (
        <div>
          <p>{t("failures")}</p>
          <ul className="list-disc pl-5">
            {job.failures.map((f, i) => (
              <li key={i}>{f.replace(/^failed: /, "")}</li>
            ))}
          </ul>
        </div>
      )}
      {job.tags_ok === false && <p>{t("tagsOff")}</p>}
    </div>
  );
}

/** Progress while it runs: how far, why it waits, today's downloads. */
function Progress({ job }: { job: ImportJob }) {
  const t = useTranslations("settings.accounts.import");
  const done = formatNumber(job.counts.processed);
  const size = formatFileSize(job.counts.bytes);
  const wait = job.wait_reason ? WAIT_KEY[job.wait_reason] : null;
  return (
    <div className="space-y-1 text-xs text-muted-foreground" data-testid="import-progress">
      <p className="text-sm text-foreground">
        {job.total_estimate ? t("progress", { done, total: formatNumber(job.total_estimate), size }) : t("progressNoTotal", { done, size })}
      </p>
      <div className="h-1.5 overflow-hidden rounded-full bg-muted" role="progressbar" aria-valuenow={importPercent(job)} aria-valuemin={0} aria-valuemax={100}>
        <div className="h-full bg-primary" style={{ width: `${importPercent(job)}%` }} />
      </div>
      {wait && job.wait_until != null && (
        <p className="text-amber-700 dark:text-amber-400">{t(wait, { time: formatDateTime(job.wait_until * 1000) })}</p>
      )}
      <p>{t("today", { used: formatFileSize(job.bytes_today), budget: formatFileSize(job.daily_bytes) })}</p>
    </div>
  );
}

/**
 * "Import the whole account" (Gmail) on the account card: the estimate
 * (messages, size, days, room here) before it starts, then progress with
 * Stop, and a summary. Stop keeps what was imported; Resume goes on where it
 * stood.
 */
export function ImportPanel({ mail, embedded = false }: { mail: FetchAccount; embedded?: boolean }) {
  const t = useTranslations("settings.accounts.import");
  const qc = useQueryClient();
  const stored = mail.import ?? null;
  const status = useImportStatus(mail.id, stored?.state === "running");
  // The polled state, unless the account list already says it stopped running.
  const polled = status.data;
  const job: ImportJob | null = polled !== undefined && !(polled?.state === "running" && stored?.state !== "running") ? polled : stored;
  const estimate = useImportEstimate();
  const start = useImportStart();
  const stop = useImportStop();
  const [open, setOpen] = useState(false);
  const offered = job?.state === "offered";
  const showEstimate = open || offered;
  const asked = useRef(false);

  // The account card is refreshed when a running import has finished.
  const live = status.data?.state;
  useEffect(() => {
    if (stored?.state === "running" && live && live !== "running") void qc.invalidateQueries({ queryKey: ["fetch-accounts"] });
  }, [live, stored?.state, qc]);

  // Offered (chosen when the account was added) or opened: look at the account once.
  useEffect(() => {
    if (showEstimate && !asked.current) {
      asked.current = true;
      estimate.mutate(mail.id);
    }
  }, [showEstimate, mail.id, estimate]);

  const go = () =>
    start.mutate(mail.id, {
      onSuccess: () => {
        toast.success(t("started"));
        setOpen(false);
      },
      onError: (e) => toast.error(errorMessage(e)),
    });
  const halt = () =>
    stop.mutate(mail.id, {
      onSuccess: () => toast.success(t("stopped")),
      onError: (e) => toast.error(errorMessage(e)),
    });

  const busy = start.isPending || stop.isPending;
  const state = job?.state;

  return (
    <div className={embedded ? "space-y-2" : "space-y-2 rounded-md border border-border bg-background p-3"} data-testid="import-panel">
      {!embedded && (
        <div className="flex items-center gap-2 text-sm font-medium">
          <Archive className="size-4 text-muted-foreground" />
          {t("title")}
        </div>
      )}

      {!job && !open && (
        <Button type="button" size="sm" variant="outline" onClick={() => setOpen(true)}>
          {t("open")}
        </Button>
      )}

      {showEstimate && (state == null || offered || state === "done") && (
        <div className="space-y-2 text-xs text-muted-foreground" data-testid="import-estimate">
          <p>{t("description")}</p>
          {estimate.isPending && (
            <p className="flex items-center gap-2">
              <Loader2 className="size-3 animate-spin" />
              {t("estimating")}
            </p>
          )}
          {estimate.isError && (
            <p className="text-destructive" role="alert">
              {errorMessage(estimate.error)}
            </p>
          )}
          {estimate.data && (
            <>
              <p className="text-sm text-foreground">
                {/* Under a day's quota "about 1 day" overstates it. */}
                {t(estimate.data.bytes <= estimate.data.daily_bytes ? "estimateUnderDay" : "estimate", {
                  messages: estimate.data.messages,
                  size: formatFileSize(estimate.data.bytes),
                  days: estimate.data.days,
                  daily: formatFileSize(estimate.data.daily_bytes),
                })}
              </p>
              {estimate.data.storage_used != null && <p>{t("storageUsed", { size: formatFileSize(estimate.data.storage_used) })}</p>}
              <p className={estimate.data.disk_warning ? "text-amber-700 dark:text-amber-400" : undefined}>
                {estimate.data.disk_warning && estimate.data.local_free != null ? t("diskWarning", { free: formatFileSize(estimate.data.local_free) }) : t("disk")}
              </p>
            </>
          )}
          <p>{t("notImported")}</p>
          <div className="flex flex-wrap gap-2">
            <Button type="button" size="sm" onClick={go} disabled={busy || !estimate.data}>
              {start.isPending ? <Loader2 className="size-4 animate-spin" /> : <Play className="size-4" />}
              {state === "done" ? t("again") : t("start")}
            </Button>
            {!offered && (
              <Button type="button" size="sm" variant="ghost" onClick={() => setOpen(false)}>
                {t("cancel")}
              </Button>
            )}
          </div>
        </div>
      )}

      {job && state === "running" && (
        <>
          <Progress job={job} />
          {job.last_error && job.wait_reason && <p className="text-xs text-destructive">{job.last_error}</p>}
          <Button type="button" size="sm" variant="outline" onClick={halt} disabled={busy}>
            {stop.isPending ? <Loader2 className="size-4 animate-spin" /> : <Square className="size-4" />}
            {t("stop")}
          </Button>
        </>
      )}

      {job && (state === "stopped" || state === "error") && (
        <>
          {state === "stopped" ? (
            <p className="text-xs text-muted-foreground">
              {t("stoppedNote", { done: formatNumber(job.counts.processed), total: formatNumber(job.total_estimate ?? job.counts.processed) })}
            </p>
          ) : (
            <p className="text-xs text-destructive" role="alert">
              {t("failedNote", { error: job.last_error ?? "" })}
            </p>
          )}
          <Summary job={job} />
          <Button type="button" size="sm" variant="outline" onClick={go} disabled={busy}>
            {start.isPending ? <Loader2 className="size-4 animate-spin" /> : <Play className="size-4" />}
            {t("resume")}
          </Button>
        </>
      )}

      {job && state === "done" && !showEstimate && (
        <>
          {job.finished_at != null && <p className="text-xs text-muted-foreground">{t("doneNote", { date: formatDateTime(job.finished_at * 1000) })}</p>}
          <Summary job={job} />
          <Button type="button" size="sm" variant="ghost" onClick={() => setOpen(true)}>
            {t("again")}
          </Button>
        </>
      )}

      {/* Once something was imported: remove the originals at the source, a confirmed batch at a time. */}
      {job && state !== "offered" && (job.counts.imported + job.counts.already_here > 0 || mail.source_cleanup) && <SourceCleanupPanel mail={mail} />}
    </div>
  );
}

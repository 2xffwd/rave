"use client";

import { useEffect, useMemo, useRef, useState } from "react";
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
  type ImportEstimate,
  type ImportJob,
  type ImportPlanFolder,
} from "@/hooks/useFetchAccounts";
import { errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { formatDateTime, formatFileSize, formatNumber } from "@/lib/i18n/format";
import { SourceCleanupPanel } from "./SourceCleanupPanel";

const WAIT_KEY = {
  budget: "waitBudget",
  lockout: "waitLockout",
  throttled: "waitThrottled",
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
      {(c.deleted_at_source ?? 0) > 0 && <p>{t("deletedAtSource", { count: c.deleted_at_source ?? 0 })}</p>}
      {job.left_out && job.left_out.length > 0 && (
        <div className="text-amber-700 dark:text-amber-400" data-testid="import-left-out">
          <p>{t("leftOut", { count: job.left_out.length })}</p>
          <ul className="list-disc pl-5">
            {job.left_out.map((f) => (
              <li key={f.display}>
                {f.reason === "here" ? t("leftOutHere", { folder: f.display }) : t("leftOutSource", { folder: f.display, answer: f.detail ?? "" })}
              </li>
            ))}
          </ul>
        </div>
      )}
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
      {job.tags_ok === false && <p>{t(job.kind === "folders" ? "tagsOffFolders" : "tagsOff")}</p>}
    </div>
  );
}

/** Progress while it runs: how far, why it waits, today's downloads. */
function Progress({ job }: { job: ImportJob }) {
  const t = useTranslations("settings.accounts.import");
  const done = formatNumber(job.counts.processed);
  const size = formatFileSize(job.counts.bytes);
  const wait = job.wait_reason ? (job.wait_reason === "budget" && job.kind === "folders" ? "waitBudgetFolders" : WAIT_KEY[job.wait_reason]) : null;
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

/** The folder here a source folder goes to, with the prefix the user typed (as the server places it). */
function placeWithPrefix(f: ImportPlanFolder, all: ImportPlanFolder[], prefix: string): string | null {
  if (!f.target_display || f.role !== "other" || !prefix) return f.target_display;
  const special = all.filter((o) => o.role !== "other" && o.role !== "inbox" && o.target_display).map((o) => `${o.target_display}/`);
  if (special.some((s) => f.target_display!.startsWith(s))) return f.target_display;
  return `${prefix.replace(/^\/+|\/+$/g, "")}/${f.target_display}`;
}

/**
 * Any IMAP server but Gmail: the account's folders, each with its messages
 * and where it goes here, ticked as they will be imported (Trash and Junk
 * not, Drafts never), and where the account's own folders go here.
 */
function FolderChoice({
  estimate,
  chosen,
  onChosen,
  prefix,
  onPrefix,
}: {
  estimate: ImportEstimate;
  chosen: Record<string, boolean>;
  onChosen: (name: string, on: boolean) => void;
  prefix: string;
  onPrefix: (p: string) => void;
}) {
  const t = useTranslations("settings.accounts.import");
  const folders = estimate.folders ?? [];
  return (
    <div className="space-y-2" data-testid="import-folders">
      <p className="text-sm text-foreground">{t("foldersTitle")}</p>
      <ul className="space-y-0.5">
        {folders.map((f) => {
          const drafts = f.role === "drafts";
          const place = placeWithPrefix(f, folders, prefix.trim());
          const count = f.messages == null ? "" : t("folderCount", { count: f.messages });
          return (
            <li key={f.name}>
              <label className="flex flex-wrap items-center gap-x-2 text-sm">
                <input
                  type="checkbox"
                  checked={!drafts && (chosen[f.name] ?? f.chosen)}
                  disabled={drafts}
                  onChange={(e) => onChosen(f.name, e.target.checked)}
                />
                <span className="text-foreground">{f.display}</span>
                <span className="text-xs text-muted-foreground">
                  {count}
                  {drafts
                    ? ` · ${t("folderDrafts")}`
                    : place
                      ? ` → ${place}${f.new_here && !(prefix.trim() && f.role === "other") ? ` ${t("folderNew")}` : ""}`
                      : ""}
                </span>
              </label>
            </li>
          );
        })}
      </ul>
      <label className="flex flex-wrap items-center gap-2 text-sm">
        {t("prefix")}
        <input
          value={prefix}
          onChange={(e) => onPrefix(e.target.value)}
          placeholder={t("prefixPlaceholder")}
          className="w-44 rounded-md border border-border bg-background px-2 py-0.5 text-sm"
        />
      </label>
      <p className="text-xs text-muted-foreground">{t("prefixHint")}</p>
    </div>
  );
}

/**
 * "Import the whole account" on the account card: the estimate (messages,
 * size, days, room here; for servers other than Gmail the folders to choose)
 * before it starts, then progress with Stop, and a summary. Stop keeps what
 * was imported; Resume goes on where it stood.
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

  // Folders (any IMAP server but Gmail): what the user ticked, and where they go.
  const plan = estimate.data?.kind === "folders" ? estimate.data : null;
  const [chosen, setChosen] = useState<Record<string, boolean>>({});
  const [prefix, setPrefix] = useState<string | null>(null);
  const shown = useMemo(() => {
    const data = estimate.data;
    if (!data || !plan) return data;
    const messages = (plan.folders ?? [])
      .filter((f) => f.role !== "drafts" && (chosen[f.name] ?? f.chosen))
      .reduce((n, f) => n + (f.messages ?? 0), 0);
    const bytes = (plan.average_bytes ?? 0) * messages;
    const days = Math.max(1, Math.ceil(bytes / Math.max(1, data.daily_bytes)));
    const disk_warning = data.local_free != null && bytes * 2 > data.local_free;
    return { ...data, messages, bytes, days, disk_warning };
  }, [estimate.data, plan, chosen]);
  const typedPrefix = prefix ?? plan?.prefix ?? "";

  const go = () =>
    start.mutate(
      plan
        ? {
            id: mail.id,
            folders: (plan.folders ?? []).map((f) => ({ name: f.name, chosen: f.role !== "drafts" && (chosen[f.name] ?? f.chosen) })),
            prefix: typedPrefix.trim(),
          }
        : mail.id,
      {
        onSuccess: () => {
          toast.success(t("started"));
          setOpen(false);
        },
        onError: (e) => toast.error(errorMessage(e)),
      },
    );
  const resume = () =>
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
          <p>{t(plan ? "descriptionFolders" : "description")}</p>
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
          {plan && (
            <FolderChoice
              estimate={plan}
              chosen={chosen}
              onChosen={(name, on) => setChosen((c) => ({ ...c, [name]: on }))}
              prefix={typedPrefix}
              onPrefix={setPrefix}
            />
          )}
          {shown && (
            <>
              <p className="text-sm text-foreground">
                {/* Under a day's quota "about 1 day" overstates it. */}
                {t(shown.bytes <= shown.daily_bytes ? (plan ? "estimateUnderDayFolders" : "estimateUnderDay") : "estimate", {
                  messages: shown.messages,
                  size: formatFileSize(shown.bytes),
                  days: shown.days,
                  daily: formatFileSize(shown.daily_bytes),
                })}
              </p>
              {shown.storage_used != null && <p>{t("storageUsed", { size: formatFileSize(shown.storage_used) })}</p>}
              <p className={shown.disk_warning ? "text-amber-700 dark:text-amber-400" : undefined}>
                {shown.disk_warning && shown.local_free != null ? t("diskWarning", { free: formatFileSize(shown.local_free) }) : t("disk")}
              </p>
            </>
          )}
          <p>{t(plan ? "notImportedFolders" : "notImported")}</p>
          <div className="flex flex-wrap gap-2">
            <Button type="button" size="sm" onClick={go} disabled={busy || !estimate.data || (plan != null && !(plan.folders ?? []).some((f) => f.role !== "drafts" && (chosen[f.name] ?? f.chosen)))}>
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
          <Button type="button" size="sm" variant="outline" onClick={resume} disabled={busy}>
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

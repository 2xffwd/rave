"use client";

import { useEffect, useRef } from "react";
import { toast } from "sonner";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useCancelTagJob, useDismissTagJob, useResumeTagJob, useTagJobs, type TagJob } from "@/hooks/useTagJobs";
import { bulkJobAction, isBulkJob, jobsStartedHere, useUndoBulkJob } from "@/hooks/useBulkJobs";
import { errorMessage } from "@/lib/apiErrors";
import { translate, useTranslations } from "@/lib/i18n";
import { formatNumber } from "@/lib/i18n/format";
import { decodeImapUtf7 } from "@/lib/imapUtf7";
import { rememberUndo } from "@/lib/shortcuts/handlers";

/** The label of each bulk action (`bulk.job*`). */
const ACTION_KEYS = {
  read: "jobRead",
  unread: "jobUnread",
  star: "jobStar",
  unstar: "jobUnstar",
  archive: "jobArchive",
  move: "jobMove",
  trash: "jobTrash",
  spam: "jobSpam",
  delete: "jobDelete",
  tag: "jobTag",
  untag: "jobUntag",
  filter: "jobFilter",
  undo: "jobUndo",
} as const;
type ActionKey = (typeof ACTION_KEYS)[keyof typeof ACTION_KEYS];

/** How long an ended job's Undo stays on offer in its notice. */
const UNDO_MS = 10_000;

function jobLabel(job: TagJob): string {
  const key: ActionKey = (ACTION_KEYS as Record<string, ActionKey>)[bulkJobAction(job)] ?? "jobMove";
  return translate("bulk")(key, { title: decodeImapUtf7(job.title) });
}

/**
 * The bulk actions of "Select all N matching" while they run: a card above
 * the list with the progress (pushed over the WebSocket) and Stop. A job that
 * stopped on an error stays with Resume and Dismiss. When one ends, a notice
 * says how far it got, with Undo for a move (back where the messages were).
 */
export function BulkJobProgress() {
  const t = useTranslations("bulk");
  const ts = useTranslations("settings.tags");
  const tc = useTranslations("common");
  const { data } = useTagJobs();
  const cancel = useCancelTagJob();
  const resume = useResumeTagJob();
  const dismiss = useDismissTagJob();
  const undo = useUndoBulkJob();
  const jobs = (data?.jobs ?? []).filter(isBulkJob);
  const shown = jobs.filter((j) => j.state === "running" || j.state === "failed");

  // Jobs seen running (or started) on this page: when one ends, say so (once).
  const seenRunning = useRef(new Set<string>());
  const dismissJob = dismiss.mutate;
  const undoJob = undo.mutate;
  useEffect(() => {
    for (const job of jobs) {
      if (job.state === "running") {
        seenRunning.current.add(job.id);
        continue;
      }
      if (!(seenRunning.current.has(job.id) || jobsStartedHere.has(job.id)) || job.state === "failed") continue;
      seenRunning.current.delete(job.id);
      jobsStartedHere.delete(job.id);
      const values = { action: jobLabel(job), done: formatNumber(job.done), total: formatNumber(job.total) };
      const message = job.state === "done" ? t("jobDone", values) : t("jobStopped", values);
      const notes: string[] = [];
      if (job.failed > 0) notes.push(ts("failedCount", { count: job.failed }));
      // A move whose new places the server did not (all) report: Undo takes back only those it did.
      if (job.undoable && job.undo_count < job.moved) {
        notes.push(t("partlyUndoable", { count: formatNumber(job.undo_count), total: formatNumber(job.moved) }));
      } else if (!job.undoable && job.moved > 0 && job.undo_count === 0 && bulkJobAction(job) !== "undo") {
        notes.push(t("notUndoable"));
      }
      const description = notes.length > 0 ? notes.join(" · ") : undefined;
      if (job.undoable) {
        const run = () =>
          undoJob(job.id, { onError: (e) => toast.error(translate("mailList")("undoFailed", { error: errorMessage(e) })) });
        rememberUndo(run, UNDO_MS);
        toast(message, { description, duration: UNDO_MS, action: { label: tc("undo"), onClick: run } });
      } else {
        toast(message, { description });
        // Nothing left to offer: it need not stay in the list.
        dismissJob(job.id);
      }
    }
  }, [jobs, t, ts, tc, dismissJob, undoJob]);

  if (shown.length === 0) return null;
  return (
    <div className="pointer-events-none fixed inset-x-0 bottom-[calc(env(safe-area-inset-bottom)+72px)] z-40 flex flex-col items-center gap-2 px-3 lg:bottom-4">
      {shown.map((job) => {
        const pct = job.total > 0 ? Math.min(100, Math.round(((job.done + job.failed) / job.total) * 100)) : 0;
        const running = job.state === "running";
        return (
          <div
            key={job.id}
            data-testid="bulk-job"
            role="status"
            className="pointer-events-auto w-full max-w-sm space-y-2 rounded-lg border border-border bg-popover p-3 text-sm shadow-lg"
          >
            <div className="flex items-center gap-2">
              {running && <Loader2 className="size-4 shrink-0 animate-spin text-muted-foreground" />}
              <span className="min-w-0 flex-1 truncate font-medium">{jobLabel(job)}</span>
              {running ? (
                <Button size="sm" variant="outline" disabled={job.cancel_requested || cancel.isPending} onClick={() => cancel.mutate(job.id)}>
                  {job.cancel_requested ? t("jobStopping") : t("jobStop")}
                </Button>
              ) : (
                <>
                  <Button size="sm" disabled={resume.isPending} onClick={() => resume.mutate(job.id, { onError: (e) => toast.error(errorMessage(e)) })}>
                    {ts("resumeJob")}
                  </Button>
                  <Button size="sm" variant="outline" disabled={dismiss.isPending} onClick={() => dismiss.mutate(job.id)}>
                    {ts("dismissJob")}
                  </Button>
                </>
              )}
            </div>
            <div className="h-1.5 overflow-hidden rounded-full bg-muted" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}>
              <div className="h-full bg-primary transition-[width]" style={{ width: `${pct}%` }} />
            </div>
            <p className="text-xs text-muted-foreground">
              {ts("progress", { done: formatNumber(job.done), total: formatNumber(job.total) })}
              {job.failed > 0 && ` · ${ts("failedCount", { count: job.failed })}`}
            </p>
            {!running && job.error && <p className="text-xs text-destructive">{job.error}</p>}
          </div>
        );
      })}
    </div>
  );
}

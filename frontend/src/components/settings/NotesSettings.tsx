"use client";

import { useRef, useState } from "react";
import { toast } from "sonner";
import { Download, Loader2, Upload, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { fileDate, fileSize } from "@/components/files/parts";
import { exportNotes, invalidateNotebook, uploadTriliumZip, useForgetImport, useNotebookImports } from "@/hooks/useNotebook";
import { errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { useUiStore } from "@/stores/useUiStore";
import { useQueryClient } from "@tanstack/react-query";
import type { NotebookImportView } from "@/types/generated/NotebookImportView";
import { SettingsPage, SettingsSection } from "./SettingsUi";

/** A bar of `done` out of `total` (indeterminate while the total is not known). */
function Progress({ done, total, label }: { done: number; total: number; label: string }) {
  const pct = total > 0 ? Math.min(100, Math.round((done / total) * 100)) : null;
  return (
    <div
      role="progressbar"
      aria-label={label}
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={pct ?? undefined}
      className="h-1.5 w-full overflow-hidden rounded-full bg-muted"
      data-testid="notes-import-progress"
    >
      <div className={pct === null ? "h-full w-1/3 animate-pulse bg-primary" : "h-full bg-primary transition-[width]"} style={pct === null ? undefined : { width: `${pct}%` }} />
    </div>
  );
}

/** One import: its progress while it runs, then what it brought (or why it failed). */
function ImportJob({ job, onForget }: { job: NotebookImportView; onForget: () => void }) {
  const t = useTranslations("notes.import");
  const s = job.summary;
  const root = job.root_id;
  return (
    <li className="flex flex-col gap-1.5 px-4 py-3 text-sm" data-testid="notes-import-job">
      <div className="flex items-center gap-2">
        <span className="min-w-0 flex-1 truncate font-medium">{job.archive_name}</span>
        <span className="shrink-0 text-xs text-muted-foreground">{fileSize(job.archive_size)} · {fileDate(job.created_at)}</span>
        {job.state !== "running" && (
          <Button size="icon-xs" variant="ghost" aria-label={t("forget", { name: job.archive_name })} onClick={onForget}>
            <X />
          </Button>
        )}
      </div>
      {job.state === "running" ? (
        <>
          <Progress done={job.done} total={job.total} label={t("importing", { name: job.archive_name })} />
          <span className="text-xs text-muted-foreground" data-testid="notes-import-status">
            {job.total > 0 ? t("progress", { done: job.done, total: job.total }) : t("starting")}
          </span>
        </>
      ) : job.state === "error" ? (
        <span className="text-xs text-destructive" data-testid="notes-import-status">{t("failed", { error: job.error ?? "" })}</span>
      ) : (
        <span className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground" data-testid="notes-import-status">
          <span>{t("done", { notes: s.notes, attachments: s.attachments })}</span>
          {s.clones > 0 && <span>{t("clones", { count: s.clones })}</span>}
          {s.day_notes > 0 && <span>{t("dayNotes", { count: s.day_notes })}</span>}
          {s.lossy > 0 && <span>{t("lossy", { count: s.lossy })}</span>}
          {s.unsupported > 0 && <span>{t("unsupported", { count: s.unsupported })}</span>}
          {s.broken_links > 0 && <span>{t("brokenLinks", { count: s.broken_links })}</span>}
          {root && (
            <button type="button" className="text-primary hover:underline" onClick={() => useUiStore.getState().setNotesPlace(root, true)}>
              {t("open")}
            </button>
          )}
        </span>
      )}
    </li>
  );
}

/** Settings → Notes: bring notes in from Trilium, take them all out as Markdown. */
export function NotesSettings() {
  const t = useTranslations("notes.import");
  const ts = useTranslations("settings.notes");
  const qc = useQueryClient();
  const { data } = useNotebookImports();
  const forget = useForgetImport();
  const input = useRef<HTMLInputElement>(null);
  const [upload, setUpload] = useState<{ name: string; loaded: number; total: number } | null>(null);
  const jobs = data?.jobs ?? [];
  const running = jobs.some((j) => j.state === "running");

  const start = async (file: File) => {
    if (data && file.size > data.max_archive_bytes) {
      toast.error(t("tooLarge", { max: fileSize(data.max_archive_bytes) }));
      return;
    }
    setUpload({ name: file.name, loaded: 0, total: file.size });
    try {
      await uploadTriliumZip(file, null, (loaded, total) => setUpload({ name: file.name, loaded, total }));
    } catch (e) {
      toast.error(errorMessage(e));
    } finally {
      setUpload(null);
      invalidateNotebook(qc);
    }
  };

  return (
    <SettingsPage title={ts("title")} description={ts("description")}>
      <SettingsSection id="setting-notes-import" title={t("title")} description={t("description")} card={false}>
        <div className="rounded-lg border border-border">
          <div className="flex flex-wrap items-center gap-2 px-4 py-3">
            <input
              ref={input}
              type="file"
              accept=".zip,application/zip"
              className="hidden"
              aria-label={t("choose")}
              onChange={(e) => {
                const f = e.target.files?.[0];
                e.target.value = "";
                if (f) void start(f);
              }}
              data-testid="notes-import-file"
            />
            <Button size="sm" onClick={() => input.current?.click()} disabled={!!upload || running} data-testid="notes-import-start">
              {upload ? <Loader2 className="size-4 animate-spin" /> : <Upload className="size-4" />}
              {t("choose")}
            </Button>
            {data && <span className="text-xs text-muted-foreground">{t("limit", { max: fileSize(data.max_archive_bytes) })}</span>}
          </div>
          {upload && (
            <div className="flex flex-col gap-1.5 border-t border-border px-4 py-3 text-sm">
              <Progress done={upload.loaded} total={upload.total} label={t("uploading", { name: upload.name })} />
              <span className="text-xs text-muted-foreground">{t("uploading", { name: upload.name })}</span>
            </div>
          )}
          {jobs.length > 0 && (
            <ul className="m-0 list-none divide-y divide-border border-t border-border p-0">
              {jobs.map((j) => (
                <ImportJob key={j.id} job={j} onForget={() => forget.mutate(j.id)} />
              ))}
            </ul>
          )}
        </div>
      </SettingsSection>
      <SettingsSection id="setting-notes-export" title={ts("exportTitle")} description={ts("exportDescription")} card={false}>
        <Button size="sm" variant="outline" onClick={() => exportNotes(null, "Notes.zip")} data-testid="notes-export">
          <Download className="size-4" />
          {ts("exportAll")}
        </Button>
      </SettingsSection>
    </SettingsPage>
  );
}

"use client";

import { useRef, useState } from "react";
import { Loader2 } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { AlertDialog } from "@/components/ui/AlertDialog";
import { DemoLocked, LOCKED_CLASS, useDemo } from "@/components/shared/DemoLocked";
import { useAutoEmpty, useAutoEmptyPreview, useUpdateAutoEmpty } from "@/hooks/useAutoEmpty";
import { ApiRequestError, errorMessage } from "@/lib/apiErrors";
import { decodeImapUtf7 } from "@/lib/imapUtf7";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { AUTO_EMPTY_DAYS, type AutoEmptyKind, type AutoEmptyPreviewFolder, type AutoEmptyRun } from "@/types/autoEmpty";
import { fieldLabelClass, selectClass } from "../SettingsUi";
import { formatAgo } from "../format";

type Days = number | null;

/** Turned on or shortened: messages may go sooner, so the change needs a preview. */
export function tightened(old: Days, next: Days): boolean {
  return next != null && (old == null || next < old);
}

/**
 * Empty Trash and Junk automatically, in the mailbox card: a period for
 * each folder (off unless chosen). Turning one on or shortening it first
 * shows how many messages would be deleted for good right away, per folder
 * (zero too), and saving asks first when any would (Save and delete, Cancel
 * where focus starts, as nothing comes back once it is done). Turning one
 * off or lengthening it saves without asking. The last run's outcome per
 * folder is shown below.
 */
export function AutoEmpty() {
  const t = useTranslations("settings.autoEmpty");
  const tc = useTranslations("common");
  const tt = useTranslations("time");
  const demo = useDemo();
  const settings = useAutoEmpty();
  const update = useUpdateAutoEmpty();
  // Choices not saved yet (null: none).
  const [draft, setDraft] = useState<{ trash: Days; junk: Days } | null>(null);
  // The counts the "Save and delete" question shows (null: not asking).
  const [asking, setAsking] = useState<AutoEmptyPreviewFolder[] | null>(null);
  // Save goes away with the answer: focus then goes back to the first period.
  const firstSelect = useRef<HTMLSelectElement>(null);

  const saved = { trash: settings.data?.trash_days ?? null, junk: settings.data?.junk_days ?? null };
  const chosen = draft ?? saved;
  const affected = {
    trash: tightened(saved.trash, chosen.trash) ? (chosen.trash ?? undefined) : undefined,
    junk: tightened(saved.junk, chosen.junk) ? (chosen.junk ?? undefined) : undefined,
  };
  const needsPreview = affected.trash !== undefined || affected.junk !== undefined;
  const preview = useAutoEmptyPreview(affected, needsPreview && !demo);
  const dirty = chosen.trash !== saved.trash || chosen.junk !== saved.junk;

  if (!settings.data) return null;

  const kindLabel = (kind: AutoEmptyKind) => t(kind);
  const folderLabel = (f: { kind: AutoEmptyKind; folder: string | null }) => (f.folder ? decodeImapUtf7(f.folder) : kindLabel(f.kind));
  const previewLine = (f: AutoEmptyPreviewFolder) => {
    switch (f.status) {
      case "missing":
        return t("previewMissing", { kind: kindLabel(f.kind) });
      case "ambiguous":
        return t("previewAmbiguous", { kind: kindLabel(f.kind) });
      case "failed":
        return t("previewFailed", { kind: kindLabel(f.kind), error: f.error ?? "" });
      default:
        return t("previewCount", { folder: folderLabel(f), count: f.count });
    }
  };

  const store = () => {
    const previewed: { trash?: string; junk?: string } = {};
    for (const f of preview.data ?? []) previewed[f.kind] = f.cutoff;
    const next = {
      trash_days: chosen.trash,
      junk_days: chosen.junk,
      was: { trash_days: saved.trash, junk_days: saved.junk },
      previewed: needsPreview ? previewed : {},
    };
    update.mutate(next, {
      onSuccess: () => {
        setAsking(null);
        setDraft(null);
        toast.success(tc("saved"));
      },
      onError: (e) => {
        setAsking(null);
        // Changed in another window: start over from what is stored now.
        if (e instanceof ApiRequestError && e.code === "AUTO_EMPTY_CHANGED") setDraft(null);
        toast.error(errorMessage(e));
      },
    });
  };

  const save = () => {
    if (needsPreview) {
      const folders = preview.data;
      if (!folders) return;
      // Anything that would go now, or a folder that could not be counted: ask first.
      if (folders.some((f) => (f.status === "ok" && f.count > 0) || f.status === "failed")) {
        setAsking(folders);
        return;
      }
    }
    store();
  };

  const select = (kind: AutoEmptyKind) => (
    <div>
      <label className={fieldLabelClass} htmlFor={`auto-empty-${kind}`}>
        {kindLabel(kind)}
      </label>
      <select
        id={`auto-empty-${kind}`}
        ref={kind === "trash" ? firstSelect : undefined}
        value={chosen[kind] ?? ""}
        onChange={(e) => {
          const value = e.target.value === "" ? null : Number(e.target.value);
          setDraft({ ...chosen, [kind]: value });
        }}
        className={selectClass}
      >
        <option value="">{tc("off")}</option>
        {AUTO_EMPTY_DAYS.map((d) => (
          <option key={d} value={d}>
            {tt("days", { count: d })}
          </option>
        ))}
      </select>
    </div>
  );

  const byDate = (preview.data ?? []).filter((f) => f.status === "ok" && f.by === "date");
  const waiting = needsPreview && !demo && !preview.data && !preview.isError;

  return (
    <div id="setting-auto-empty" className="scroll-mt-6 space-y-3 p-4" data-testid="auto-empty">
      <div>
        <div className="text-sm font-medium">{t("title")}</div>
        <p className="mt-0.5 text-xs text-muted-foreground">{t("description")}</p>
      </div>
      <div className="flex flex-wrap items-end gap-3">
        {select("trash")}
        {select("junk")}
        {dirty &&
          (demo ? (
            <DemoLocked reason="lockedJobs" align="start">
              {(props) => (
                <Button type="button" size="sm" className={LOCKED_CLASS} {...props}>
                  {tc("save")}
                </Button>
              )}
            </DemoLocked>
          ) : (
            <>
              <Button type="button" size="sm" onClick={save} disabled={update.isPending || waiting}>
                {(update.isPending || waiting) && <Loader2 className="size-4 animate-spin" />}
                {tc("save")}
              </Button>
              <Button type="button" size="sm" variant="ghost" onClick={() => setDraft(null)} disabled={update.isPending}>
                {tc("cancel")}
              </Button>
            </>
          ))}
      </div>
      {needsPreview && !demo && (
        <div className="space-y-1 text-xs" data-testid="auto-empty-preview" role="status">
          {waiting && <p className="text-muted-foreground">{t("counting")}</p>}
          {preview.isError && <p className="text-amber-700 dark:text-amber-400">{t("previewError", { error: errorMessage(preview.error) })}</p>}
          {preview.data?.map((f) => (
            <p key={f.kind} className={cn(f.status === "ok" && f.count === 0 ? "text-muted-foreground" : "text-amber-700 dark:text-amber-400")}>
              {previewLine(f)}
            </p>
          ))}
          {byDate.map((f) => (
            <p key={`by-${f.kind}`} className="text-muted-foreground">
              {t("byDate", { folder: folderLabel(f) })}
            </p>
          ))}
        </div>
      )}
      <AlertDialog
        open={asking !== null}
        onCancel={() => {
          // Cancelled: the settings stay as they were.
          setAsking(null);
          setDraft(null);
        }}
        title={t("confirmTitle")}
        description={t("confirmMessage")}
        confirmLabel={t("confirmButton")}
        onConfirm={store}
        destructive
        initialFocus="cancel"
        pending={update.isPending}
        testId="auto-empty-confirm"
        fallbackFocus={firstSelect}
      >
        <ul className="space-y-1 text-sm">
          {(asking ?? []).map((f) => (
            <li key={f.kind}>{previewLine(f)}</li>
          ))}
        </ul>
      </AlertDialog>
      <LastRun runs={settings.data.last_result} at={settings.data.last_run_at} enabled={saved.trash != null || saved.junk != null} />
    </div>
  );
}

function LastRun({ runs, at, enabled }: { runs: AutoEmptyRun[]; at: number | null; enabled: boolean }) {
  const t = useTranslations("settings.autoEmpty");
  if (!enabled || at == null || runs.length === 0) return null;
  const line = (r: AutoEmptyRun) => {
    const kind = t(r.kind);
    switch (r.status) {
      case "missing":
        return t("runMissing", { kind });
      case "ambiguous":
        return t("runAmbiguous", { kind });
      case "unsafe":
        return t("runUnsafe", { kind });
      case "failed":
        return t("runFailed", { kind });
      default:
        return t("runRemoved", { folder: r.folder ? decodeImapUtf7(r.folder) : kind, count: r.removed });
    }
  };
  const trouble = runs.some((r) => r.status !== "ok");
  return (
    <p className={cn("text-xs", trouble ? "text-amber-700 dark:text-amber-400" : "text-muted-foreground")} data-testid="auto-empty-last-run">
      {t("lastRun", { ago: formatAgo(at).toLocaleLowerCase(), summary: runs.map(line).join("; ") })}
    </p>
  );
}

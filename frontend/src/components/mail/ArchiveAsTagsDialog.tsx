"use client";

import { useEffect, useMemo, useState } from "react";
import { AlertTriangle, Loader2 } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/Dialog";
import { CheckRow, SegmentedControl } from "@/components/settings/SettingsUi";
import { useTags } from "@/hooks/useTags";
import { useArchivePreview, useStartArchive, type ArchivePreview } from "@/hooks/useTagJobs";
import { useArchiveTagsStore } from "@/stores/useArchiveTagsStore";
import { decodeImapUtf7 } from "@/lib/imapUtf7";
import { formatNumber } from "@/lib/i18n/format";
import { parseTagList, planIssues, tagsForPath, type ArchiveMode, type PlanRow } from "@/lib/tagTree";
import { cn } from "@/lib/utils";
import { useTranslations } from "@/lib/i18n";

/** More new tags than this: they start hidden in the sidebar. */
const HIDE_ABOVE = 5;

/**
 * "Archive a folder as tags": the folder's and its subfolders' messages get
 * tags (by the chosen mode, editable per folder), move to the archive folder,
 * and the emptied folders are deleted. Runs on the server in the background;
 * progress shows in Settings → Tags and the sidebar.
 */
export function ArchiveAsTagsDialog() {
  const folder = useArchiveTagsStore((s) => s.folder);
  const close = useArchiveTagsStore((s) => s.close);
  const t = useTranslations("archiveTags");
  const { data: preview, isLoading, error } = useArchivePreview(folder);

  return (
    <Dialog
      open={folder !== null}
      onClose={close}
      title={t("title", { folder: folder ? decodeImapUtf7(folder) : "" })}
      size="lg"
      // The plan scrolls in itself and keeps its buttons in view.
      bodyClassName="flex flex-col overflow-hidden p-0"
    >
      {isLoading && (
        <div className="flex items-center gap-2 p-5 text-sm text-muted-foreground">
          <Loader2 className="size-4 animate-spin" />
          {t("loading")}
        </div>
      )}
      {error && <p className="p-5 text-sm text-destructive">{error.message}</p>}
      {preview && <ArchivePlan key={preview.folder} preview={preview} onDone={close} />}
    </Dialog>
  );
}

function initialRows(preview: ArchivePreview, mode: ArchiveMode): PlanRow[] {
  return preview.folders.map((f) => ({ folder: f.name, tags: tagsForPath(f.path, mode) }));
}

export function ArchivePlan({ preview, onDone }: { preview: ArchivePreview; onDone: () => void }) {
  const t = useTranslations("archiveTags");
  const tc = useTranslations("common");
  const { data: tagData } = useTags();
  const start = useStartArchive();
  const [mode, setMode] = useState<ArchiveMode>("flat");
  const [rows, setRows] = useState<PlanRow[]>(() => initialRows(preview, "flat"));
  // Typed text per folder while a row is edited (the tags follow it).
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [hideChoice, setHideChoice] = useState<boolean | null>(null);
  const [rewrite, setRewrite] = useState(true);
  const [createArchive, setCreateArchive] = useState(false);

  useEffect(() => {
    setRows(initialRows(preview, mode)); // eslint-disable-line react-hooks/set-state-in-effect -- a new mode recomputes every row
    setDrafts({});
  }, [mode, preview]);

  const tags = useMemo(() => tagData?.tags ?? [], [tagData]);
  const rootTag = rows[0]?.tags[rows[0].tags.length - 1];
  const issues = useMemo(() => planIssues(rows, tags, rootTag), [rows, tags, rootTag]);
  const hide = hideChoice ?? issues.created.length > HIDE_ABOVE;
  const messages = preview.folders.reduce((n, f) => n + f.messages, 0);
  const rewritable = preview.filters.filter((f) => f.rewritable);
  const emptyRow = rows.some((r) => r.tags.length === 0);
  const canStart = !preview.refused && !emptyRow && (preview.archive !== null || createArchive) && !start.isPending;
  const sample = preview.folders.find((f) => f.path.length > 1)?.path ?? [preview.folders[0]?.path[0] ?? "", "…"];

  if (preview.refused) {
    return (
      <div className="space-y-4 p-5">
        <p className="text-sm">{t("refused")}</p>
        <div className="flex justify-end">
          <Button variant="outline" size="sm" onClick={onDone}>
            {tc("close")}
          </Button>
        </div>
      </div>
    );
  }

  const submit = () => {
    start.mutate(
      {
        folderId: preview.folders[0].id,
        entries: rows.map((r) => ({ folderId: preview.folders.find((f) => f.name === r.folder)!.id, tags: r.tags })),
        hideNewTags: hide,
        rewriteFilters: rewrite && rewritable.length > 0,
        createArchive,
      },
      {
        onSuccess: (res) => {
          toast.success(t("started", { count: res.tags_created, filters: res.filters_rewritten }));
          onDone();
        },
        onError: (e) => toast.error(e.message),
      },
    );
  };

  return (
    <>
      <div className="min-h-0 flex-1 space-y-5 overflow-y-auto px-5 py-4">
        <p className="text-sm text-muted-foreground">
          {t("intro", { messages: formatNumber(messages), folders: preview.folders.length, archive: decodeImapUtf7(preview.archive ?? "Archive") })}
        </p>

        <div className="space-y-2">
          <SegmentedControl<ArchiveMode>
            ariaLabel={t("mode")}
            value={mode}
            onChange={setMode}
            options={[
              { value: "parent", label: t("modeParent") },
              { value: "flat", label: t("modeFlat") },
              { value: "hierarchy", label: t("modeHierarchy") },
            ]}
          />
          <p className="text-xs text-muted-foreground" data-testid="mode-example">
            {t("modeExample", { folder: sample.join("/"), tags: tagsForPath(sample, mode).join(" + ") })}
          </p>
        </div>

        <table className="w-full text-sm">
          <thead>
            <tr className="border-b border-border text-left text-xs text-muted-foreground">
              <th className="py-1.5 pr-2 font-medium">{t("colFolder")}</th>
              <th className="py-1.5 pr-2 text-right font-medium">{t("colMessages")}</th>
              <th className="py-1.5 font-medium">{t("colTags")}</th>
            </tr>
          </thead>
          <tbody>
            {preview.folders.map((f, i) => {
              const row = rows[i] ?? { folder: f.name, tags: [] };
              return (
                <tr key={f.name} className="border-b border-border/60 align-top" data-testid="plan-row">
                  <td className="py-2 pr-2" style={{ paddingLeft: `${(f.path.length - 1) * 0.875}rem` }}>
                    {f.path[f.path.length - 1]}
                  </td>
                  <td className="py-2 pr-2 text-right tabular-nums text-muted-foreground">{formatNumber(f.messages)}</td>
                  <td className="py-1.5">
                    <input
                      aria-label={t("tagsFor", { folder: f.path.join("/") })}
                      value={drafts[f.name] ?? row.tags.join(", ")}
                      onChange={(e) => {
                        const text = e.target.value;
                        setDrafts((d) => ({ ...d, [f.name]: text }));
                        setRows((rs) => rs.map((r) => (r.folder === f.name ? { ...r, tags: parseTagList(text) } : r)));
                      }}
                      className={cn(
                        "w-full rounded border bg-background px-2 py-1 text-sm outline-none focus:ring-1 focus:ring-ring/50",
                        row.tags.length === 0 ? "border-destructive" : "border-input",
                      )}
                    />
                    <div className="mt-1 flex flex-wrap gap-1">
                      {row.tags.map((tag) => {
                        const k = tag.toLowerCase();
                        const count = issues.existing.get(k);
                        const shared = issues.shared.has(k) && tag === row.tags[row.tags.length - 1];
                        return (
                          <span
                            key={tag}
                            data-testid="plan-tag"
                            data-issue={shared ? "shared" : count !== undefined ? "exists" : "new"}
                            title={shared ? t("sharedHint") : count !== undefined ? t("existsHint") : undefined}
                            className={cn(
                              "rounded-full px-2 py-0.5 text-xs",
                              shared
                                ? "bg-destructive/10 text-destructive"
                                : count !== undefined
                                  ? "bg-amber-500/10 text-amber-700 dark:text-amber-400"
                                  : "bg-muted text-muted-foreground",
                            )}
                          >
                            {tag}
                            {shared ? ` · ${t("shared")}` : count !== undefined ? ` · ${t("exists", { count })}` : ""}
                          </span>
                        );
                      })}
                    </div>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>

        {preview.skipped.length > 0 && (
          <p className="text-xs text-muted-foreground">{t("skipped", { folders: preview.skipped.map(decodeImapUtf7).join(", ") })}</p>
        )}

        <CheckRow checked={hide} onChange={() => setHideChoice(!hide)}>
          {t("hideNew", { count: issues.created.length })}
        </CheckRow>

        {preview.archive === null && (
          <div className="rounded-md border border-amber-500/40 bg-amber-500/5 p-3">
            <p className="text-sm">{t("noArchive")}</p>
            <CheckRow checked={createArchive} onChange={() => setCreateArchive((v) => !v)}>
              {t("createArchive")}
            </CheckRow>
          </div>
        )}

        {(preview.filters.length > 0 || preview.filters_unavailable) && (
          <div className="space-y-2 rounded-md border border-amber-500/40 bg-amber-500/5 p-3" data-testid="filters-warning">
            <p className="flex items-center gap-2 text-sm font-medium">
              <AlertTriangle className="size-4 text-amber-600" />
              {preview.filters_unavailable ? t("filtersUnavailable") : t("filtersTitle", { count: preview.filters.length })}
            </p>
            <ul className="list-disc space-y-0.5 pl-5 text-xs">
              {preview.filters.map((f) => (
                <li key={f.id}>
                  {t("filterInto", { name: f.name, folders: f.folders.map(decodeImapUtf7).join(", ") })}
                  {!f.rewritable && ` (${t("filterRaw")})`}
                </li>
              ))}
            </ul>
            {rewritable.length > 0 && (
              <SegmentedControl<"rewrite" | "leave">
                ariaLabel={t("filtersTitle", { count: preview.filters.length })}
                value={rewrite ? "rewrite" : "leave"}
                onChange={(v) => setRewrite(v === "rewrite")}
                options={[
                  { value: "rewrite", label: t("filtersRewrite") },
                  { value: "leave", label: t("filtersLeave") },
                ]}
              />
            )}
          </div>
        )}

        {preview.fetch_accounts.length > 0 && (
          <div className="space-y-1 rounded-md border border-amber-500/40 bg-amber-500/5 p-3" data-testid="fetch-warning">
            <p className="flex items-center gap-2 text-sm font-medium">
              <AlertTriangle className="size-4 text-amber-600" />
              {t("fetchTitle")}
            </p>
            <ul className="list-disc pl-5 text-xs">
              {preview.fetch_accounts.map((a) => (
                <li key={a.id}>{t("fetchInto", { name: a.name, folder: decodeImapUtf7(a.folder) })}</li>
              ))}
            </ul>
          </div>
        )}
      </div>
      <div className="flex flex-wrap items-center justify-end gap-2 border-t border-border px-5 py-3">
        {emptyRow && <span className="mr-auto text-xs text-destructive">{t("emptyRow")}</span>}
        <Button variant="outline" size="sm" onClick={onDone} disabled={start.isPending}>
          {tc("cancel")}
        </Button>
        <Button size="sm" onClick={submit} disabled={!canStart}>
          {start.isPending && <Loader2 className="size-3.5 animate-spin" />}
          {t("start")}
        </Button>
      </div>
    </>
  );
}

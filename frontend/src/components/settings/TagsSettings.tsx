"use client";

import { useCallback, useMemo, useRef, useState } from "react";
import { ArrowDownWideNarrow, ChevronRight, FolderInput, Loader2, MoreHorizontal } from "lucide-react";
import { toast } from "sonner";
import { DemoLocked, DemoLockedMenuItem, LOCKED_CLASS } from "@/components/shared/DemoLocked";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { ArchiveAsTagsDialog } from "@/components/mail/ArchiveAsTagsDialog";
import { useTags, useUpdateTag, useDeleteTag, useSetTagsInSidebar } from "@/hooks/useTags";
import {
  useCancelTagJob,
  useDismissTagJob,
  useMergeTag,
  useRestoreTag,
  useResumeTagJob,
  useTagJobs,
  type TagJob,
} from "@/hooks/useTagJobs";
import { isBulkJob } from "@/hooks/useBulkJobs";
import { useFolders } from "@/hooks/useFolders";
import { useServerCapability } from "@/hooks/usePgp";
import { useClickOutside } from "@/hooks/useClickOutside";
import { useArchiveTagsStore } from "@/stores/useArchiveTagsStore";
import { buildTagTree, branchCount, flattenTagTree, tagsBelow, TAG_COLORS, type TagNode, type TagSort } from "@/lib/tagTree";
import { findSpecialFolder } from "@/lib/swipe";
import { decodeImapUtf7 } from "@/lib/imapUtf7";
import { formatNumber } from "@/lib/i18n/format";
import { cn } from "@/lib/utils";
import { useTranslations } from "@/lib/i18n";
import type { Tag } from "@/types/tag";
import { SettingsCard, SettingsLoading, SettingsPage, SettingsSection, SegmentedControl, StatusBadge, selectClass } from "./SettingsUi";
import { choose, confirmDialog } from "@/components/shared/ConfirmDialog";

/** Folders that cannot be archived as tags (the server refuses them too). */
const STANDARD = new Set(["inbox", "sent", "drafts", "trash", "junk", "spam", "archive", "archives", "outbox", "snoozed"]);

const JOB_KEYS: Record<string, "jobArchiveFolder" | "jobMerge" | "jobRestore"> = {
  archive_folder: "jobArchiveFolder",
  merge: "jobMerge",
  restore: "jobRestore",
};

const STATE_KEYS: Record<string, "stateRunning" | "stateDone" | "stateFailed" | "stateCancelled"> = {
  running: "stateRunning",
  done: "stateDone",
  failed: "stateFailed",
  cancelled: "stateCancelled",
};

type RowAction = { kind: "rename" | "color" | "merge"; id: string } | null;

/**
 * Settings → Tags: every tag with its colour, message count and whether the
 * sidebar lists it, as a tree for names with "/"; rename (only the name
 * shown: the keyword on the server stays), recolour, merge, restore as a
 * folder, delete; archive a folder as tags; and the background jobs. The
 * public demo (capability `demo`) refuses the jobs over many messages (merge,
 * restore as a folder, archive as tags, resume): they are shown disabled with
 * why (a failed job cannot exist there, so Resume is simply left out).
 */
export function TagsSettings() {
  const t = useTranslations("settings.tags");
  const { data, isLoading } = useTags();
  const { data: jobData } = useTagJobs();
  const [sort, setSort] = useState<TagSort>("name");
  const [collapsed, setCollapsed] = useState<Set<string>>(new Set());
  const [action, setAction] = useState<RowAction>(null);
  const tags = useMemo(() => data?.tags ?? [], [data]);
  const rows = useMemo(() => flattenTagTree(buildTagTree(tags, sort), collapsed), [tags, sort, collapsed]);
  // The bulk actions of "Select all N matching" show by the message list (BulkJobProgress).
  const jobs = (jobData?.jobs ?? []).filter((j) => !isBulkJob(j));
  const demo = useServerCapability("demo", false);

  const toggle = (path: string) =>
    setCollapsed((prev) => {
      const next = new Set(prev);
      const key = path.toLowerCase();
      if (next.has(key)) next.delete(key);
      else next.add(key);
      return next;
    });

  return (
    <SettingsPage title={t("title")} description={t("description")}>
      {jobs.length > 0 && (
        <SettingsSection id="setting-tag-jobs" title={t("jobsTitle")}>
          {jobs.map((job) => (
            <JobRow key={job.id} job={job} demo={demo} />
          ))}
        </SettingsSection>
      )}

      <SettingsSection
        id="setting-tags"
        title={t("listTitle", { count: tags.length })}
        actions={
          <SegmentedControl<TagSort>
            ariaLabel={t("sortBy")}
            value={sort}
            onChange={setSort}
            options={[
              { value: "name", label: t("sortName") },
              { value: "count", label: t("sortCount"), icon: <ArrowDownWideNarrow className="size-3.5" /> },
            ]}
          />
        }
        card={false}
      >
        {isLoading ? (
          <SettingsLoading label={t("loading")} />
        ) : tags.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("empty")}</p>
        ) : (
          <SettingsCard>
            <div role="table" aria-label={t("title")} className="text-sm">
              <div role="row" className="flex items-center gap-3 px-4 py-2 text-xs font-medium text-muted-foreground">
                <span role="columnheader" className="min-w-0 flex-1">{t("colName")}</span>
                <span role="columnheader" className="w-16 text-right">{t("colMessages")}</span>
                <span role="columnheader" className="w-16 text-center">{t("colSidebar")}</span>
                <span className="w-8" />
              </div>
              {rows.map((node) => (
                <TagRow
                  key={node.tag?.id ?? `branch:${node.path}`}
                  node={node}
                  tags={tags}
                  open={!collapsed.has(node.path.toLowerCase())}
                  onToggle={() => toggle(node.path)}
                  action={node.tag && action?.id === node.tag.id ? action : null}
                  setAction={setAction}
                  demo={demo}
                />
              ))}
            </div>
          </SettingsCard>
        )}
      </SettingsSection>

      <ArchiveFolderSection demo={demo} />
      {!demo && <ArchiveAsTagsDialog />}
    </SettingsPage>
  );
}

// ---------------------------------------------------------------------------
// A tag row
// ---------------------------------------------------------------------------

function TagRow({
  node,
  tags,
  open,
  onToggle,
  action,
  setAction,
  demo,
}: {
  node: TagNode<Tag>;
  tags: Tag[];
  open: boolean;
  onToggle: () => void;
  action: RowAction;
  setAction: (a: RowAction) => void;
  demo: boolean;
}) {
  const t = useTranslations("settings.tags");
  const tc = useTranslations("common");
  const tag = node.tag;
  const setSidebar = useSetTagsInSidebar();
  const [menuOpen, setMenuOpen] = useState(false);
  const menuRef = useRef<HTMLSpanElement>(null);
  const closeMenu = useCallback(() => setMenuOpen(false), []);
  useClickOutside(menuRef, closeMenu, menuOpen);
  const indent = { paddingLeft: `${node.depth * 1.25}rem` };
  const chevron =
    node.children.length > 0 ? (
      <button
        type="button"
        onClick={onToggle}
        aria-label={open ? t("collapse", { name: node.path }) : t("expand", { name: node.path })}
        aria-expanded={open}
        className="rounded p-0.5 text-muted-foreground hover:text-foreground"
      >
        <ChevronRight className={cn("size-3.5 transition-transform", open && "rotate-90")} />
      </button>
    ) : (
      <span className="w-[1.125rem]" />
    );

  if (!tag) {
    return (
      <div role="row" className="flex items-center gap-3 border-t border-border px-4 py-2 text-muted-foreground" data-testid="tag-row">
        <span role="cell" className="flex min-w-0 flex-1 items-center gap-2" style={indent}>
          {chevron}
          <span className="truncate">{node.label}</span>
        </span>
        <span role="cell" className="w-16 text-right tabular-nums">{formatNumber(branchCount(node))}</span>
        <span className="w-16" />
        <span className="w-8" />
      </div>
    );
  }

  return (
    <div className="border-t border-border" data-testid="tag-row">
      <div role="row" className="flex items-center gap-3 px-4 py-2">
        <span role="cell" className="flex min-w-0 flex-1 items-center gap-2" style={indent}>
          {chevron}
          <button
            type="button"
            aria-label={t("recolor", { name: tag.name })}
            onClick={() => setAction(action?.kind === "color" ? null : { kind: "color", id: tag.id })}
            className="size-3.5 shrink-0 rounded-full ring-offset-2 hover:ring-2 hover:ring-ring"
            style={{ backgroundColor: tag.color }}
          />
          <span className="truncate" title={t("keyword", { keyword: tag.keyword })}>
            {node.label}
          </span>
        </span>
        <span role="cell" className="w-16 text-right tabular-nums text-muted-foreground">{formatNumber(tag.message_count)}</span>
        <span role="cell" className="flex w-16 justify-center">
          <Switch
            checked={tag.show_in_sidebar}
            onChange={(show) => setSidebar.mutate({ ids: [tag.id], show })}
            aria-label={t("showInSidebar", { name: tag.name })}
          />
        </span>
        <span ref={menuRef} className="relative w-8">
          <button
            type="button"
            aria-label={tc("moreActions")}
            aria-haspopup="menu"
            onClick={() => setMenuOpen((v) => !v)}
            className="flex size-8 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
          >
            <MoreHorizontal className="size-4" />
          </button>
          {menuOpen && <RowMenu tag={tag} tags={tags} onClose={closeMenu} setAction={setAction} demo={demo} />}
        </span>
      </div>
      {action?.kind === "rename" && <RenameForm tag={tag} tags={tags} onDone={() => setAction(null)} />}
      {action?.kind === "color" && <ColorForm tag={tag} onDone={() => setAction(null)} />}
      {action?.kind === "merge" && !demo && <MergeForm tag={tag} tags={tags} onDone={() => setAction(null)} />}
    </div>
  );
}

function RowMenu({
  tag,
  tags,
  onClose,
  setAction,
  demo,
}: {
  tag: Tag;
  tags: Tag[];
  onClose: () => void;
  setAction: (a: RowAction) => void;
  demo: boolean;
}) {
  const t = useTranslations("settings.tags");
  const tc = useTranslations("common");
  const setSidebar = useSetTagsInSidebar();
  const deleteTag = useDeleteTag();
  const restore = useRestoreTag();
  const below = tagsBelow(tags, tag.name);
  const item = "flex w-full items-center px-3 py-1.5 text-left text-sm hover:bg-accent";
  const run = (f: () => void | Promise<void>) => () => {
    onClose();
    void f();
  };
  return (
    <div role="menu" className="absolute right-0 top-9 z-20 min-w-48 rounded-md border border-border bg-popover py-1 shadow-md">
      <button role="menuitem" className={item} onClick={run(() => setAction({ kind: "rename", id: tag.id }))}>
        {tc("rename")}
      </button>
      <button role="menuitem" className={item} onClick={run(() => setAction({ kind: "color", id: tag.id }))}>
        {t("changeColor")}
      </button>
      {demo ? (
        <DemoLockedMenuItem role="menuitem" reason="lockedJobs">{t("mergeInto")}</DemoLockedMenuItem>
      ) : (
        <button role="menuitem" className={item} disabled={tags.length < 2} onClick={run(() => setAction({ kind: "merge", id: tag.id }))}>
          {t("mergeInto")}
        </button>
      )}
      <button
        role="menuitem"
        className={item}
        onClick={run(() => setSidebar.mutate({ ids: [tag.id, ...below.map((b) => b.id)], show: !tag.show_in_sidebar }))}
      >
        {tag.show_in_sidebar
          ? below.length > 0
            ? t("hideBranch", { count: below.length })
            : t("hideInSidebar")
          : below.length > 0
            ? t("showBranch", { count: below.length })
            : t("showInSidebarItem")}
      </button>
      {demo ? (
        <DemoLockedMenuItem role="menuitem" reason="lockedJobs">{t("restoreAsFolder")}</DemoLockedMenuItem>
      ) : (
        <button
          role="menuitem"
          className={item}
          onClick={run(async () => {
            if (!(await confirmDialog({ message: t("confirmRestore", { name: tag.name }), confirmLabel: tc("restore") }))) return;
            restore.mutate(tag.id, {
              onSuccess: () => toast.success(t("restoreStarted", { name: tag.name })),
              onError: (e) => toast.error(e.message),
            });
          })}
        >
          {t("restoreAsFolder")}
        </button>
      )}
      <button
        role="menuitem"
        className={cn(item, "text-destructive")}
        onClick={run(async () => {
          if (!(await confirmDialog({ message: t("confirmDelete", { name: tag.name, count: tag.message_count }), confirmLabel: tc("delete"), destructive: true }))) return;
          deleteTag.mutate(tag.id, {
            onSuccess: (res) => {
              if (res?.status === "removing") toast.info(t("deletedInBackground", { name: tag.name }));
            },
            onError: (e) => toast.error(e.message),
          });
        })}
      >
        {tc("delete")}
      </button>
    </div>
  );
}

function RenameForm({ tag, tags, onDone }: { tag: Tag; tags: Tag[]; onDone: () => void }) {
  const t = useTranslations("settings.tags");
  const tc = useTranslations("common");
  const update = useUpdateTag();
  const [name, setName] = useState(tag.name);
  const below = tagsBelow(tags, tag.name);
  const save = async () => {
    const next = name.trim();
    if (!next || next === tag.name) return onDone();
    // Renaming a parent offers to take its branch along: two answers that
    // both rename, and Cancel, which leaves the form open to change the name.
    const branch =
      below.length > 0
        ? await choose({
            message: t("renameBranch", { count: below.length, from: tag.name, to: next }),
            choices: [
              { value: false, label: t("renameOnlyThis") },
              { value: true, label: t("renameWithBranch", { count: below.length }) },
            ],
          })
        : false;
    if (branch === null) return;
    update.mutate(
      { id: tag.id, name: next, color: tag.color, branch },
      { onSuccess: onDone, onError: (e) => toast.error(e.message) },
    );
  };
  return (
    <form
      className="flex flex-wrap items-center gap-2 px-4 pb-3"
      onSubmit={(e) => {
        e.preventDefault();
        void save();
      }}
    >
      <input
        autoFocus
        aria-label={t("newName")}
        value={name}
        onChange={(e) => setName(e.target.value)}
        onKeyDown={(e) => e.key === "Escape" && onDone()}
        className="min-w-0 flex-1 rounded-md border border-input bg-background px-2 py-1 text-sm outline-none focus:ring-1 focus:ring-ring/50"
      />
      <Button type="submit" size="sm" disabled={update.isPending}>
        {update.isPending && <Loader2 className="size-3.5 animate-spin" />}
        {tc("save")}
      </Button>
      <Button type="button" size="sm" variant="outline" onClick={onDone}>
        {tc("cancel")}
      </Button>
      <p className="w-full text-xs text-muted-foreground">{t("renameHint")}</p>
    </form>
  );
}

function ColorForm({ tag, onDone }: { tag: Tag; onDone: () => void }) {
  const t = useTranslations("settings.tags");
  const update = useUpdateTag();
  return (
    <div className="flex flex-wrap gap-1.5 px-4 pb-3" role="group" aria-label={t("changeColor")}>
      {TAG_COLORS.map((color) => (
        <button
          key={color}
          type="button"
          aria-label={color}
          aria-pressed={tag.color === color}
          onClick={() => update.mutate({ id: tag.id, name: tag.name, color }, { onSuccess: onDone, onError: (e) => toast.error(e.message) })}
          className={cn(
            "size-5 rounded-full border-2 transition-transform",
            tag.color === color ? "scale-110 border-foreground" : "border-transparent hover:scale-110",
          )}
          style={{ backgroundColor: color }}
        />
      ))}
    </div>
  );
}

function MergeForm({ tag, tags, onDone }: { tag: Tag; tags: Tag[]; onDone: () => void }) {
  const t = useTranslations("settings.tags");
  const tc = useTranslations("common");
  const merge = useMergeTag();
  const others = tags.filter((o) => o.id !== tag.id);
  const [into, setInto] = useState(others[0]?.id ?? "");
  const target = others.find((o) => o.id === into);
  return (
    <div className="flex flex-wrap items-center gap-2 px-4 pb-3">
      <label className="text-sm" htmlFor={`merge-${tag.id}`}>
        {t("mergeLabel", { name: tag.name })}
      </label>
      <select id={`merge-${tag.id}`} value={into} onChange={(e) => setInto(e.target.value)} className={selectClass}>
        {others.map((o) => (
          <option key={o.id} value={o.id}>
            {o.name}
          </option>
        ))}
      </select>
      <Button
        size="sm"
        disabled={!target || merge.isPending}
        onClick={async () => {
          if (!target || !(await confirmDialog({ message: t("confirmMerge", { from: tag.name, to: target.name, count: tag.message_count }), confirmLabel: t("merge") }))) return;
          merge.mutate(
            { id: tag.id, into: target.id },
            {
              onSuccess: () => {
                toast.success(t("mergeStarted", { from: tag.name, to: target.name }));
                onDone();
              },
              onError: (e) => toast.error(e.message),
            },
          );
        }}
      >
        {t("merge")}
      </Button>
      <Button size="sm" variant="outline" onClick={onDone}>
        {tc("cancel")}
      </Button>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Jobs
// ---------------------------------------------------------------------------

function JobRow({ job, demo }: { job: TagJob; demo: boolean }) {
  const t = useTranslations("settings.tags");
  const cancel = useCancelTagJob();
  const resume = useResumeTagJob();
  const dismiss = useDismissTagJob();
  const [showFailures, setShowFailures] = useState(false);
  const pct = job.total > 0 ? Math.min(100, Math.round(((job.done + job.failed) / job.total) * 100)) : job.state === "running" ? 0 : 100;
  const tone = job.state === "done" ? (job.failed > 0 ? "warn" : "ok") : job.state === "failed" ? "error" : "muted";
  return (
    <div className="space-y-2 p-4" data-testid="tag-job">
      <div className="flex flex-wrap items-center gap-2">
        <span className="min-w-0 flex-1 text-sm font-medium">
          {t(JOB_KEYS[job.kind] ?? "jobMerge", { title: job.title })}
        </span>
        <StatusBadge tone={tone}>{t(STATE_KEYS[job.state] ?? "stateRunning")}</StatusBadge>
      </div>
      <div className="h-1.5 overflow-hidden rounded-full bg-muted" role="progressbar" aria-valuenow={pct} aria-valuemin={0} aria-valuemax={100}>
        <div className="h-full bg-primary transition-[width]" style={{ width: `${pct}%` }} />
      </div>
      <p className="text-xs text-muted-foreground">
        {t("progress", { done: formatNumber(job.done), total: formatNumber(job.total) })}
        {job.current && job.state === "running" && ` · ${decodeImapUtf7(job.current)}`}
        {job.failed > 0 && ` · ${t("failedCount", { count: job.failed })}`}
      </p>
      {job.error && <p className="text-xs text-destructive">{job.error}</p>}
      {job.failures.length > 0 && (
        <div>
          <button type="button" className="text-xs underline-offset-4 hover:underline" onClick={() => setShowFailures((v) => !v)}>
            {showFailures ? t("hideFailures") : t("showFailures")}
          </button>
          {showFailures && (
            <ul className="mt-1 max-h-40 space-y-0.5 overflow-y-auto text-xs text-muted-foreground">
              {job.failures.map((f, i) => (
                <li key={i}>
                  {decodeImapUtf7(f.folder)}
                  {f.uid != null && ` #${f.uid}`}: {f.error}
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
      <div className="flex flex-wrap gap-2">
        {job.state === "running" && (
          <Button size="sm" variant="outline" disabled={job.cancel_requested || cancel.isPending} onClick={() => cancel.mutate(job.id)}>
            {job.cancel_requested ? t("cancelling") : t("cancelJob")}
          </Button>
        )}
        {job.state === "failed" && !demo && (
          <Button size="sm" onClick={() => resume.mutate(job.id, { onError: (e) => toast.error(e.message) })} disabled={resume.isPending}>
            {t("resumeJob")}
          </Button>
        )}
        {job.state !== "running" && (
          <Button size="sm" variant="outline" onClick={() => dismiss.mutate(job.id)} disabled={dismiss.isPending}>
            {t("dismissJob")}
          </Button>
        )}
      </div>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Archive a folder as tags
// ---------------------------------------------------------------------------

function ArchiveFolderSection({ demo }: { demo: boolean }) {
  const t = useTranslations("settings.tags");
  const { data } = useFolders();
  const open = useArchiveTagsStore((s) => s.open);
  const folders = useMemo(() => {
    const list = data?.folders ?? [];
    const archive = findSpecialFolder(list, "archive");
    return list
      .filter((f) => f.name !== archive && !STANDARD.has(f.name.toLowerCase()) && !f.name.toLowerCase().startsWith("[gmail]"))
      .filter((f) => !f.attributes.some((a) => /^\\(sent|drafts|trash|junk|archive|all|flagged|noselect)$/i.test(a)));
  }, [data]);
  const [folder, setFolder] = useState("");
  const chosen = folder || folders[0]?.name || "";
  return (
    <SettingsSection id="setting-archive-as-tags" title={t("archiveTitle")} description={t("archiveDescription")}>
      <div className="flex flex-wrap items-center gap-2 p-4">
        {folders.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("archiveNoFolders")}</p>
        ) : (
          <>
            <select aria-label={t("archiveFolder")} value={chosen} onChange={(e) => setFolder(e.target.value)} className={selectClass}>
              {folders.map((f) => (
                <option key={f.name} value={f.name}>
                  {decodeImapUtf7(f.name)}
                </option>
              ))}
            </select>
            {demo ? (
              <DemoLocked reason="lockedJobs" align="start">
                {(locked) => (
                  <Button size="sm" className={LOCKED_CLASS} {...locked}>
                    <FolderInput className="size-3.5" />
                    {t("archiveButton")}
                  </Button>
                )}
              </DemoLocked>
            ) : (
              <Button size="sm" onClick={() => chosen && open(chosen)}>
                <FolderInput className="size-3.5" />
                {t("archiveButton")}
              </Button>
            )}
          </>
        )}
      </div>
    </SettingsSection>
  );
}

"use client";

import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import {
  Archive,
  ArchiveRestore,
  ChevronDown,
  ChevronLeft,
  Circle,
  CircleCheck,
  CircleDot,
  CircleSlash,
  CornerLeftUp,
  Ellipsis,
  FolderInput,
  Link as LinkIcon,
  ListTree,
  Pencil,
  Trash2,
  X,
} from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { DateTimeField } from "@/components/calendar/DateTimeField";
import { confirmDialog } from "@/components/shared/ConfirmDialog";
import { useSeeCard } from "@/hooks/useBoardSeen";
import { rememberTaskList, useArchiveCard, useBoard, useCreateTask, useDeleteTask, useMoveCard, useUpdateTask, stillAsSaved } from "@/hooks/useTasks";
import { useTranslations } from "@/lib/i18n";
import { isTypingTarget } from "@/lib/shortcuts/engine";
import { cn } from "@/lib/utils";
import { useUiStore } from "@/stores/useUiStore";
import type { BoardColumn, Task, TaskList, TaskPatch } from "@/types/task";
import { ME, useAssignable } from "./Assignees";
import { useColumnName } from "./BoardView";
import { cardsByColumn, spotAt } from "./boardUtils";
import { CardComments, CommentComposer } from "./CardComments";
import { MoveToListDialog, ParentDialog } from "./CardDialogs";
import { BlockedMark, useBlockedGuard } from "./CardLinks";
import { canManageMarks, CardRefLinks } from "./CardMarks";
import { CardProperties, duePatch } from "./CardProperties";
import { NotesEditor } from "./NotesEditor";
import { CardSaveProvider, MenuPopover, type CardSave, type MenuItem, type PropertyKey } from "./Pickers";
import { PRIORITY_VALUES } from "./taskUtils";

/** How long "Saved" shows after a change. */
const SAVED_MS = 2000;

/** The issue a card was imported from: a `GitHub: [#12](https://github.com/…)` line in its notes. */
export function githubLink(notes: string): { number: number; url: string } | null {
  const m = /^\s*GitHub:\s*\[#(\d+)\]\((https:\/\/github\.com\/[^\s)]+)\)/im.exec(notes);
  return m ? { number: Number(m[1]), url: m[2] } : null;
}

function GitHubMark({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 24 24" className={className} fill="currentColor" aria-hidden>
      <path d="M12 .3a12 12 0 0 0-3.8 23.38c.6.12.82-.26.82-.57v-2.04c-3.34.73-4.04-1.61-4.04-1.61-.55-1.39-1.34-1.76-1.34-1.76-1.09-.74.08-.73.08-.73 1.2.09 1.84 1.24 1.84 1.24 1.07 1.83 2.8 1.3 3.49 1 .11-.78.42-1.3.76-1.6-2.67-.3-5.47-1.34-5.47-5.93 0-1.31.47-2.38 1.24-3.22-.14-.3-.54-1.52.1-3.18 0 0 1-.32 3.3 1.23a11.5 11.5 0 0 1 6 0c2.28-1.55 3.29-1.23 3.29-1.23.64 1.66.24 2.88.12 3.18a4.65 4.65 0 0 1 1.23 3.22c0 4.61-2.8 5.63-5.48 5.92.42.36.81 1.1.81 2.22v3.29c0 .32.21.7.82.58A12 12 0 0 0 12 .3" />
    </svg>
  );
}

function statusIcon(column: BoardColumn | undefined, done: boolean): ReactNode {
  const cls = "size-3.5 shrink-0";
  if (column?.role === "cancelled") return <CircleSlash className={cn(cls, "text-muted-foreground")} aria-hidden />;
  if (column?.role === "done" || (!column && done)) return <CircleCheck className={cn(cls, "text-green-600 dark:text-green-400")} aria-hidden />;
  if (column?.role === "in_progress") return <CircleDot className={cn(cls, "text-amber-600 dark:text-amber-400")} aria-hidden />;
  return <Circle className={cn(cls, "text-muted-foreground")} aria-hidden />;
}

/** The title, shown large; a click edits it in place (Enter or leaving the field saves, Escape cancels). */
function TitleField({ task, readOnly, onSave }: { task: Task; readOnly: boolean; onSave: (title: string) => void }) {
  const t = useTranslations("tasks");
  const tp = useTranslations("tasks.panel");
  const [editing, setEditing] = useState(false);
  const [text, setText] = useState(task.title);
  const done = useRef(false);
  const shown = task.title || t("untitled");
  const titleClass = "text-lg font-semibold leading-snug break-words";
  if (readOnly) {
    return (
      <h2 className={titleClass} data-testid="task-title">
        {shown}
      </h2>
    );
  }
  if (!editing) {
    return (
      <h2 className={titleClass}>
        <button
          type="button"
          className="-mx-1 w-[calc(100%+0.5rem)] cursor-text rounded px-1 text-left hover:bg-accent/60 focus-visible:outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50"
          title={tp("editTitle")}
          onClick={() => {
            done.current = false;
            setText(task.title);
            setEditing(true);
          }}
          data-testid="task-title"
        >
          {shown}
        </button>
      </h2>
    );
  }
  const finish = (keep: boolean) => {
    if (done.current) return;
    done.current = true;
    setEditing(false);
    const next = text.trim();
    if (keep && next && next !== task.title) onSave(next);
  };
  return (
    <textarea
      aria-label={t("title")}
      autoFocus
      rows={1}
      value={text}
      maxLength={1000}
      onFocus={(e) => e.currentTarget.select()}
      onChange={(e) => setText(e.target.value.replace(/\n/g, " "))}
      onKeyDown={(e) => {
        if (e.key === "Enter") {
          e.preventDefault();
          finish(true);
        } else if (e.key === "Escape") {
          e.preventDefault();
          e.stopPropagation();
          finish(false);
        }
      }}
      onBlur={() => finish(true)}
      className={cn(
        titleClass,
        "field-sizing-content -mx-1 block w-[calc(100%+0.5rem)] resize-none rounded border border-input bg-background px-1 outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 dark:bg-input/30",
      )}
      data-testid="task-title-input"
    />
  );
}

/**
 * A task's panel. An existing task opens to read: its title and notes shown,
 * its properties as chips; each change is saved at once ("Saved", with Undo
 * for most). The notes open in their editor with Edit (or a double-click, or
 * `e`) and are saved with Done. Comments and history below, the comment box
 * at the bottom. A new task opens in NewTaskDetail.
 */
export function TaskDetail({
  task,
  list,
  lists,
  siblings,
  onClose,
  isMobile,
  onOpenTask,
  onMoved,
}: {
  task: Task;
  list: TaskList | undefined;
  lists: TaskList[];
  /** The other tasks of the list (a parent to pick). */
  siblings: Task[];
  onClose: () => void;
  isMobile: boolean;
  /** Open another task of the list (a card reference, #12, in the notes). */
  onOpenTask?: (id: string) => void;
  /** The task went to another list (Move to another list…). */
  onMoved?: (listId: number, id: string) => void;
}) {
  const t = useTranslations("tasks");
  const tc = useTranslations("common");
  const tp = useTranslations("tasks.panel");
  const tb = useTranslations("tasks.board");
  const update = useUpdateTask();
  const remove = useDeleteTask();
  const blockedGuard = useBlockedGuard();
  const columnName = useColumnName();
  const preset = useUiStore((s) => s.shortcutPreset);
  const { data: board } = useBoard(list?.id ?? null);
  const move = useMoveCard(list?.id ?? 0);
  const archive = useArchiveCard(list?.id ?? 0);
  const assignable = useAssignable(list);
  const readOnly = !task.can_write || list?.can_write === false;

  const rootRef = useRef<HTMLDivElement>(null);
  const footerRef = useRef<HTMLDivElement>(null);
  const [open, setOpen] = useState<PropertyKey | null>(null);
  const [menu, setMenu] = useState<"status" | "more" | null>(null);
  const [dialog, setDialog] = useState<"move" | "parent" | null>(null);
  const [editingNotes, setEditingNotes] = useState(false);
  const [notes, setNotes] = useState(task.notes);
  const [saved, setSaved] = useState(false);
  const savedTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(savedTimer.current), []);

  const flashSaved = useCallback(() => {
    setSaved(true);
    clearTimeout(savedTimer.current);
    savedTimer.current = setTimeout(() => setSaved(false), SAVED_MS);
  }, []);

  const id = task.id;
  // Opening a card someone else changed: its changes are seen (on every device).
  const { mutate: seeCard } = useSeeCard();
  const changed = !!task.change;
  const listId = task.list_id;
  useEffect(() => {
    if (changed) seeCard({ id, list_id: listId });
  }, [id, listId, changed, seeCard]);
  // The card as it is when Undo is clicked (someone may have changed it since).
  const latest = useRef({ task, board });
  useEffect(() => {
    latest.current = { task, board };
  });
  const offerUndo = useCallback(
    (undo: TaskPatch | (() => void), saved?: TaskPatch) => {
      toast(tp("saved"), {
        id: `task-undo-${id}`,
        action: {
          label: tp("undo"),
          onClick: () => {
            // Changed again since (by someone else): undoing would put back an old value.
            if (saved && !stillAsSaved(latest.current.task, saved)) {
              toast(tp("undoStale"));
              return;
            }
            if (typeof undo === "function") undo();
            else update.mutate({ id, patch: undo }, { onSuccess: flashSaved });
          },
        },
      });
    },
    [id, tp, update, flashSaved],
  );
  const save = useCallback(
    (patch: TaskPatch, undo?: TaskPatch) => {
      if (readOnly) return;
      update.mutate(
        { id, patch },
        {
          onSuccess: () => {
            flashSaved();
            if (undo) offerUndo(undo, patch);
          },
        },
      );
    },
    [readOnly, update, id, flashSaved, offerUndo],
  );
  const cardSave: CardSave = useMemo(() => ({ save, offerUndo }), [save, offerUndo]);

  // Status: the card's column on a board, else open or done.
  const card = board?.cards.find((c) => c.id === task.id);
  const asBoard = list?.view === "board" && !!board && !!card;
  const column = asBoard ? board.columns.find((c) => c.id === card.column) : undefined;
  const statusText = column ? columnName(column) : task.completed ? t("completed") : tp("open");

  const moveTo = async (to: BoardColumn) => {
    if (!board || !card || to.id === card.column) return;
    if (to.role === "done" && !task.completed && !(await blockedGuard(task, columnName(to)))) return;
    const from = card.column;
    move.mutate(
      { id, column: to.id, ...spotAt(cardsByColumn(board).get(to.id) ?? [], id, 0) },
      {
        onSuccess: (next) => {
          flashSaved();
          offerUndo(() => {
            // Moved again since: it stays where it is now.
            const now = latest.current.board?.cards.find((c) => c.id === id);
            if (now && now.column !== to.id) {
              toast(tp("undoStale"));
              return;
            }
            move.mutate({ id, column: from, ...spotAt(cardsByColumn(latest.current.board ?? next).get(from) ?? [], id, 0) }, { onSuccess: flashSaved });
          });
        },
      },
    );
  };
  const setDone = async (done: boolean) => {
    if (done === task.completed) return;
    if (done && !(await blockedGuard(task))) return;
    save({ completed: done }, { completed: !done });
  };
  const statusItems: MenuItem[] = asBoard
    ? board.columns.map((c) => ({ key: c.id, label: columnName(c), icon: statusIcon(c, false), checked: c.id === card.column, onSelect: () => void moveTo(c) }))
    : [
        { key: "open", label: tp("open"), icon: statusIcon(undefined, false), checked: !task.completed, onSelect: () => void setDone(false) },
        { key: "done", label: t("completed"), icon: statusIcon(undefined, true), checked: task.completed, onSelect: () => void setDone(true) },
      ];

  const startEditing = () => {
    if (readOnly) return;
    setNotes(task.notes);
    setEditingNotes(true);
  };
  const finishNotes = (keep: boolean) => {
    setEditingNotes(false);
    if (keep && notes !== task.notes) save({ notes }, { notes: task.notes });
  };

  const github = githubLink(task.notes);
  const parent = task.parent_id ? siblings.find((s) => s.id === task.parent_id) : undefined;
  const canArchive = asBoard && board.can_write && !readOnly;
  const writableElsewhere = lists.some((l) => l.can_write && l.id !== task.list_id);
  const hasLabels = !!board && ((board.labels ?? []).length > 0 || canManageMarks(list));
  const hasMilestones = (board?.milestones ?? []).length > 0;

  const copyLink = async () => {
    const url = `${window.location.origin}${window.location.pathname}${window.location.search}#/tasks/${task.list_id}/${encodeURIComponent(task.id)}`;
    try {
      await navigator.clipboard.writeText(url);
      toast.success(tp("linkCopied"));
    } catch {
      toast.error(tp("copyFailed"));
    }
  };
  const del = async () => {
    const yes = await confirmDialog({
      title: t("delete"),
      message: tp("confirmDelete", { title: task.title || t("untitled") }),
      confirmLabel: tc("delete"),
      destructive: true,
    });
    if (yes) remove.mutate(task.id, { onSuccess: onClose });
  };

  const moreItems: MenuItem[] = [
    ...(!readOnly && writableElsewhere ? [{ key: "move", testId: "task-menu-move", label: tp("moveToList"), icon: <FolderInput className="size-4" aria-hidden />, onSelect: () => setDialog("move") }] : []),
    ...(!readOnly ? [{ key: "parent", testId: "task-menu-parent", label: tp("makeSubtask"), icon: <ListTree className="size-4" aria-hidden />, onSelect: () => setDialog("parent") }] : []),
    { key: "copy", testId: "task-menu-copy", label: tp("copyLink"), icon: <LinkIcon className="size-4" aria-hidden />, onSelect: () => void copyLink() },
    ...(canArchive
      ? [
          card.archived
            ? {
                key: "restore",
                testId: "task-menu-restore",
                label: tb("restore"),
                icon: <ArchiveRestore className="size-4" aria-hidden />,
                onSelect: () => archive.mutate({ id, archived: false }, { onSuccess: flashSaved }),
              }
            : {
                key: "archive",
                testId: "task-menu-archive",
                label: tb("archive"),
                icon: <Archive className="size-4" aria-hidden />,
                onSelect: () =>
                  archive.mutate(
                    { id, archived: true },
                    {
                      onSuccess: () => {
                        flashSaved();
                        offerUndo(() => archive.mutate({ id, archived: false }));
                      },
                    },
                  ),
              },
        ]
      : []),
    ...(!readOnly ? [{ key: "delete", testId: "task-menu-delete", label: tc("delete"), icon: <Trash2 className="size-4" aria-hidden />, destructive: true, onSelect: () => void del() }] : []),
  ];

  // The panel's keys, while the focus is in it and not in a field (the shortcut set "Off" turns them off).
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>) => {
    if (preset === "off" || e.defaultPrevented || e.altKey || e.ctrlKey || e.metaKey) return;
    // Keys typed in a popover or dialog (a portal, still a React child) are theirs.
    if (!rootRef.current?.contains(e.target as Node) || isTypingTarget(e.target as Element)) return;
    let handled = true;
    switch (e.key) {
      case "Escape":
        onClose();
        break;
      case "e":
        if (readOnly || editingNotes) handled = false;
        else startEditing();
        break;
      case "c": {
        const box = footerRef.current?.querySelector<HTMLElement>("textarea, [contenteditable=true]");
        if (box) box.focus();
        else handled = false;
        break;
      }
      case "a":
        if (readOnly) handled = false;
        else if (assignable.shared) setOpen("assignees");
        else if (task.assigned_to_me) save({ assignees: [] }, { assignees: [ME] });
        else save({ assignees: [ME] }, { assignees: [] });
        break;
      case "l":
        if (readOnly || !hasLabels) handled = false;
        else setOpen("labels");
        break;
      case "m":
        if (readOnly || !hasMilestones) handled = false;
        else setOpen("milestone");
        break;
      case "d":
        if (readOnly) handled = false;
        else setOpen("due");
        break;
      default:
        handled = false;
    }
    if (handled) {
      e.preventDefault();
      e.stopPropagation();
    }
  };

  return (
    <CardSaveProvider value={cardSave}>
      <div
        ref={rootRef}
        tabIndex={-1}
        className="flex h-full min-h-0 flex-col outline-none"
        onKeyDown={onKeyDown}
        role="region"
        aria-label={task.title || t("untitled")}
        data-testid="task-detail"
      >
        <div className="flex items-center gap-1.5 border-b border-border px-3 py-2">
          {isMobile && (
            <Button variant="ghost" size="icon" aria-label={tc("back")} onClick={onClose}>
              <ChevronLeft className="size-5" />
            </Button>
          )}
          {task.number ? (
            <span className="pl-1 text-sm tabular-nums text-muted-foreground" data-testid="task-number">
              #{task.number}
            </span>
          ) : null}
          {readOnly ? (
            <span className="inline-flex items-center gap-1 rounded-md px-2 py-1 text-xs" data-testid="task-status">
              {statusIcon(column, task.completed)}
              {statusText}
            </span>
          ) : (
            <MenuPopover
              open={menu === "status"}
              onOpenChange={(o) => setMenu(o ? "status" : null)}
              label={tp("status")}
              items={statusItems}
              trigger={
                <button
                  type="button"
                  className="inline-flex items-center gap-1 rounded-md border border-border px-2 py-1 text-xs font-medium transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50"
                  aria-label={tp("statusIs", { status: statusText })}
                  data-testid="task-status"
                >
                  {statusIcon(column, task.completed)}
                  {statusText}
                  <ChevronDown className="size-3.5 text-muted-foreground" aria-hidden />
                </button>
              }
            />
          )}
          {!task.completed && <BlockedMark card={task} />}
          <span className="flex-1" />
          <span role="status" aria-live="polite" className={cn("text-xs text-muted-foreground transition-opacity", saved ? "opacity-100" : "opacity-0")} data-testid="task-saved">
            {saved ? tp("saved") : ""}
          </span>
          {github && (
            <a
              href={github.url}
              target="_blank"
              rel="noopener noreferrer"
              className="inline-flex size-8 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
              aria-label={tp("openGithub", { number: github.number })}
              title={tp("openGithub", { number: github.number })}
              data-testid="task-github"
            >
              <GitHubMark className="size-4" />
            </a>
          )}
          <MenuPopover
            open={menu === "more"}
            onOpenChange={(o) => setMenu(o ? "more" : null)}
            label={tp("more")}
            align="end"
            items={moreItems}
            trigger={
              <Button variant="ghost" size="icon" aria-label={tp("more")} data-testid="task-menu">
                <Ellipsis className="size-4" />
              </Button>
            }
          />
          {!isMobile && (
            <Button variant="ghost" size="icon" aria-label={tc("close")} onClick={onClose}>
              <X className="size-4" />
            </Button>
          )}
        </div>
        <div className="min-h-0 flex-1 space-y-4 overflow-y-auto px-4 py-3">
          <div className="space-y-2">
            {readOnly && <p className="text-xs text-muted-foreground">{t("readOnly")}</p>}
            {parent && (
              <button
                type="button"
                className="inline-flex max-w-full items-center gap-1 text-xs text-muted-foreground hover:text-foreground"
                onClick={() => onOpenTask?.(parent.id)}
                data-testid="task-parent"
              >
                <CornerLeftUp className="size-3.5 shrink-0" aria-hidden />
                <span className="truncate">{tp("subtaskOf", { title: parent.title || t("untitled") })}</span>
              </button>
            )}
            <TitleField task={task} readOnly={readOnly} onSave={(title) => save({ title }, { title: task.title })} />
            <CardProperties task={task} list={list} board={board} siblings={siblings} readOnly={readOnly} open={open} setOpen={setOpen} onOpenTask={onOpenTask} />
          </div>
          <section aria-labelledby="task-notes-label" className="space-y-1.5">
            <div className="flex min-h-7 items-center gap-2">
              <h3 id="task-notes-label" className="flex-1 text-xs font-semibold uppercase tracking-wide text-muted-foreground">
                {t("notes")}
              </h3>
              {!readOnly && !editingNotes && (
                <Button variant="ghost" size="sm" className="h-7 px-2" onClick={startEditing} data-testid="task-notes-edit">
                  <Pencil className="size-3.5" />
                  {tp("edit")}
                </Button>
              )}
            </div>
            {editingNotes ? (
              <div key="edit" className="space-y-2">
                <NotesEditor id="task-notes" labelId="task-notes-label" value={notes} readOnly={false} onChange={setNotes} autoFocus />
                <div className="flex justify-end gap-2">
                  <Button variant="ghost" size="sm" onClick={() => finishNotes(false)}>
                    {tc("cancel")}
                  </Button>
                  <Button size="sm" onClick={() => finishNotes(true)} data-testid="task-notes-done">
                    {tp("done")}
                  </Button>
                </div>
              </div>
            ) : task.notes.trim() ? (
              <div key="view" onDoubleClick={startEditing} data-testid="task-notes-view">
                <NotesEditor
                  id="task-notes"
                  labelId="task-notes-label"
                  value={task.notes}
                  readOnly
                  plain
                  tickable={!readOnly}
                  onChange={() => {}}
                  onTick={(text) => save({ notes: text })}
                />
              </div>
            ) : readOnly ? (
              <p className="text-sm text-muted-foreground">{tp("noNotes")}</p>
            ) : (
              <button type="button" className="-mx-2 w-[calc(100%+1rem)] rounded-md px-2 py-1.5 text-left text-sm text-muted-foreground hover:bg-accent/60" onClick={startEditing}>
                {tp("addNotes")}
              </button>
            )}
            <CardRefLinks notes={editingNotes ? notes : task.notes} tasks={siblings} self={task.id} onOpen={onOpenTask} />
          </section>
          <CardComments task={task} list={list} tasks={siblings} onOpenTask={onOpenTask} composer={false} />
        </div>
        <div ref={footerRef} className="shrink-0 border-t border-border bg-background px-3 py-2 [&_[data-testid=card-composer]]:border-t-0" data-testid="task-composer">
          <CommentComposer task={task} list={list} />
        </div>
        {dialog === "move" && (
          <MoveToListDialog
            task={task}
            lists={lists}
            onClose={() => setDialog(null)}
            onPick={(l) => {
              rememberTaskList(l.id);
              update.mutate({ id, patch: { list_id: l.id, ...(task.parent_id ? { parent_id: null } : {}) } }, { onSuccess: () => onMoved?.(l.id, id) });
            }}
          />
        )}
        {dialog === "parent" && <ParentDialog task={task} siblings={siblings} onClose={() => setDialog(null)} onPick={(p) => save({ parent_id: p }, { parent_id: task.parent_id })} />}
      </div>
    </CardSaveProvider>
  );
}

/** A new task in its panel: a form, sent with Create (then it opens as any task). */
export function NewTaskDetail({
  list,
  title: initialTitle,
  onClose,
  onCreated,
  isMobile,
  column = null,
}: {
  list: TaskList;
  title: string;
  onClose: () => void;
  onCreated: (task: Task) => void;
  isMobile: boolean;
  /** A board: the column chosen first ("＋ Add card" of a column); null: the board's first. */
  column?: string | null;
}) {
  const t = useTranslations("tasks");
  const tc = useTranslations("common");
  const tp = useTranslations("tasks.panel");
  const create = useCreateTask();
  const [title, setTitle] = useState(initialTitle);
  const [notes, setNotes] = useState("");
  const [date, setDate] = useState("");
  const [time, setTime] = useState("");
  const [priority, setPriority] = useState("");
  const features = list.features;
  // On a board the new card goes to the bottom of the column chosen.
  const { data: board } = useBoard(list.view === "board" ? list.id : null);
  const columnName = useColumnName();
  const move = useMoveCard(list.id);
  const [columnId, setColumnId] = useState<string | null>(column);
  const chosenColumn = board ? (board.columns.find((c) => c.id === columnId) ?? board.columns[0] ?? null) : null;
  const submit = () => {
    if (!title.trim() || create.isPending) return;
    rememberTaskList(list.id);
    create.mutate(
      {
        list_id: list.id,
        title: title.trim(),
        ...(notes ? { notes } : {}),
        ...(date ? duePatch({ due_zone: null, due_all_day: true }, date, features.due_time ? time : "") : {}),
        ...(priority ? { priority: PRIORITY_VALUES[priority as keyof typeof PRIORITY_VALUES] } : {}),
      },
      {
        onSuccess: (created) => {
          if (board && chosenColumn) {
            const last = (cardsByColumn(board).get(chosenColumn.id) ?? []).at(-1)?.id ?? null;
            move.mutate({ id: created.id, column: chosenColumn.id, after: last, before: null });
          }
          onCreated(created);
        },
      },
    );
  };
  const fieldClass =
    "h-9 w-full rounded-md border border-input bg-background px-2 text-sm text-foreground outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 dark:bg-input/30";
  return (
    <div
      className="flex h-full min-h-0 flex-col"
      data-testid="task-new"
      onKeyDown={(e) => {
        if (e.key === "Escape" && !isTypingTarget(e.target as Element)) onClose();
      }}
    >
      <div className="flex items-center gap-2 border-b border-border px-3 py-2">
        {isMobile && (
          <Button variant="ghost" size="icon" aria-label={tc("back")} onClick={onClose}>
            <ChevronLeft className="size-5" />
          </Button>
        )}
        <h2 className="min-w-0 flex-1 truncate pl-1 text-sm font-semibold">{tp("newTitle", { list: list.name })}</h2>
        {!isMobile && (
          <Button variant="ghost" size="icon" aria-label={tc("close")} onClick={onClose}>
            <X className="size-4" />
          </Button>
        )}
      </div>
      <form
        className="min-h-0 flex-1 space-y-3 overflow-y-auto p-4"
        onSubmit={(e) => {
          e.preventDefault();
          submit();
        }}
      >
        <div className="space-y-1">
          <label htmlFor="task-new-title" className="text-sm font-medium">
            {t("title")}
          </label>
          <Input id="task-new-title" autoFocus value={title} maxLength={1000} onChange={(e) => setTitle(e.target.value)} />
        </div>
        <div className="space-y-1">
          <span id="task-new-notes-label" className="text-sm font-medium">
            {t("notes")}
          </span>
          <NotesEditor id="task-new-notes" labelId="task-new-notes-label" value={notes} readOnly={false} onChange={setNotes} />
        </div>
        <div className="flex flex-wrap gap-2">
          <div className="min-w-36 flex-1 space-y-1">
            <label htmlFor="task-new-date" className="text-sm font-medium">
              {t("due")}
            </label>
            <DateTimeField id="task-new-date" dateOnly value={date} onChange={setDate} />
          </div>
          {features.due_time && (
            <div className="w-32 space-y-1">
              <label htmlFor="task-new-time" className="text-sm font-medium">
                {t("time")}
              </label>
              <DateTimeField id="task-new-time" timeOnly value={time} disabled={!date} onChange={setTime} />
            </div>
          )}
        </div>
        {features.priority && (
          <div className="space-y-1">
            <label htmlFor="task-new-priority" className="text-sm font-medium">
              {t("priority")}
            </label>
            <select id="task-new-priority" className={fieldClass} value={priority} onChange={(e) => setPriority(e.target.value)}>
              <option value="">{t("priorities.none")}</option>
              <option value="high">{t("priorities.high")}</option>
              <option value="medium">{t("priorities.medium")}</option>
              <option value="low">{t("priorities.low")}</option>
            </select>
          </div>
        )}
        {board && chosenColumn && (
          <div className="space-y-1">
            <label htmlFor="task-new-column" className="text-sm font-medium">
              {tp("column")}
            </label>
            <select id="task-new-column" className={fieldClass} value={chosenColumn.id} onChange={(e) => setColumnId(e.target.value)}>
              {board.columns.map((c) => (
                <option key={c.id} value={c.id}>
                  {columnName(c)}
                </option>
              ))}
            </select>
          </div>
        )}
        <p className="text-xs text-muted-foreground">{tp("newHint")}</p>
        <div className="flex justify-end gap-2">
          <Button type="button" variant="ghost" size="sm" onClick={onClose}>
            {tc("cancel")}
          </Button>
          <Button type="submit" size="sm" disabled={!title.trim() || create.isPending} data-testid="task-create">
            {tc("create")}
          </Button>
        </div>
      </form>
    </div>
  );
}

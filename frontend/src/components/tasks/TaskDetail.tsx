"use client";

import { useMemo, useState } from "react";
import { ChevronLeft, Mail, Trash2, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { DateTimeField } from "@/components/calendar/DateTimeField";
import { Label } from "@/components/ui/label";
import { openTaskMail, useDeleteTask, useUpdateTask } from "@/hooks/useTasks";
import { useTranslations } from "@/lib/i18n";
import type { Task, TaskList, TaskPatch } from "@/types/task";
import { AssigneeField } from "./Assignees";
import { CardComments } from "./CardComments";
import { CardLinksField, useBlockedGuard } from "./CardLinks";
import { CardMarksField, CardRefLinks } from "./CardMarks";
import { NotesEditor } from "./NotesEditor";
import { ALL_DAY_REMINDERS, PRIORITY_VALUES, TIMED_REMINDERS, dueTime, priorityLevel } from "./taskUtils";

const fieldClass =
  "h-9 w-full rounded-md border border-input bg-background px-2 text-sm text-foreground outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 disabled:opacity-60 dark:bg-input/30";

function browserZone(): string | null {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || null;
  } catch {
    return null;
  }
}

interface Form {
  title: string;
  notes: string;
  date: string;
  time: string;
  priority: string;
  reminder: string;
  listId: number;
  parentId: string;
}

function formOf(task: Task): Form {
  const level = priorityLevel(task.priority);
  return {
    title: task.title,
    notes: task.notes,
    date: task.due ? task.due.slice(0, 10) : "",
    time: dueTime(task) ?? "",
    priority: level ?? "",
    reminder: task.reminder_minutes === null ? "" : String(task.reminder_minutes),
    listId: task.list_id,
    parentId: task.parent_id ?? "",
  };
}

/**
 * Only what the user changed, as the server wants it (the server merges these
 * fields alone into a copy changed elsewhere meanwhile).
 */
export function taskPatch(task: Task, before: Form, after: Form): TaskPatch {
  const patch: TaskPatch = {};
  if (after.title !== before.title) patch.title = after.title.trim();
  if (after.notes !== before.notes) patch.notes = after.notes;
  if (after.date !== before.date || after.time !== before.time) {
    if (!after.date) {
      patch.due = null;
    } else if (after.time) {
      patch.due = `${after.date}T${after.time}:00`;
      patch.due_all_day = false;
      patch.due_zone = task.due_zone && !task.due_all_day ? task.due_zone : browserZone();
    } else {
      patch.due = after.date;
      patch.due_all_day = true;
    }
  }
  if (after.priority !== before.priority) {
    patch.priority = after.priority ? PRIORITY_VALUES[after.priority as keyof typeof PRIORITY_VALUES] : 0;
  }
  if (after.reminder !== before.reminder) patch.reminder_minutes = after.reminder === "" ? null : Number(after.reminder);
  if (after.listId !== before.listId) patch.list_id = after.listId;
  if (after.parentId !== before.parentId) patch.parent_id = after.parentId || null;
  return patch;
}

/** A task's details, edited in place (Save sends only what changed). */
export function TaskDetail({
  task,
  list,
  lists,
  siblings,
  onClose,
  isMobile,
  onOpenTask,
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
}) {
  const t = useTranslations("tasks");
  const tc = useTranslations("common");
  const update = useUpdateTask();
  const remove = useDeleteTask();
  const blockedGuard = useBlockedGuard();
  const start = useMemo(() => formOf(task), [task]);
  const [form, setForm] = useState<Form>(start);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const readOnly = !task.can_write || list?.can_write === false;
  const features = list?.features ?? { priority: true, due_time: true, reminders: true };
  const patch = taskPatch(task, start, form);
  const dirty = Object.keys(patch).length > 0;
  const set = <K extends keyof Form>(k: K, v: Form[K]) => setForm((f) => ({ ...f, [k]: v }));
  const reminderChoices = form.time ? TIMED_REMINDERS : ALL_DAY_REMINDERS;
  const parents = siblings.filter((s) => s.id !== task.id && s.parent_id !== task.id && !s.completed);
  const writableLists = lists.filter((l) => l.can_write);

  const reminderLabel = (m: number) => {
    if (!form.time) return m === -540 ? t("reminders.onDay") : t("reminders.dayBefore");
    if (m === 0) return t("reminders.atDue");
    if (m === 1440) return t("reminders.dayBeforeTime");
    return t("reminders.minutes", { count: m });
  };

  const save = () => {
    if (!dirty || !form.title.trim()) return;
    update.mutate({ id: task.id, patch });
  };

  // A ticked checklist box is saved at once, with whatever else was changed (a save reloads the form).
  const tick = (notes: string) => {
    const next = { ...form, notes };
    setForm(next);
    const changes = taskPatch(task, start, next);
    if (Object.keys(changes).length > 0 && next.title.trim()) update.mutate({ id: task.id, patch: changes });
  };

  return (
    <div className="flex h-full min-h-0 flex-col" data-testid="task-detail">
      <div className="flex items-center gap-2 border-b border-border px-4 py-3">
        {isMobile && (
          <Button variant="ghost" size="icon" aria-label={tc("back")} onClick={onClose}>
            <ChevronLeft className="size-5" />
          </Button>
        )}
        <h2 className="min-w-0 flex-1 truncate text-sm font-semibold">
          {task.number ? <span className="mr-1.5 font-normal tabular-nums text-muted-foreground" data-testid="task-number">#{task.number}</span> : null}
          {t("details")}
        </h2>
        {!isMobile && (
          <Button variant="ghost" size="icon" aria-label={tc("close")} onClick={onClose}>
            <X className="size-4" />
          </Button>
        )}
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto p-4">
      <form
        className="space-y-3"
        onSubmit={(e) => {
          e.preventDefault();
          save();
        }}
      >
        {readOnly && <p className="text-xs text-muted-foreground">{t("readOnly")}</p>}
        <label className="flex items-center gap-2 text-sm">
          <input
            type="checkbox"
            checked={task.completed}
            disabled={readOnly}
            onChange={async (e) => {
              const done = e.target.checked;
              // A card blocked by one that is not done: asked first.
              if (done && !(await blockedGuard(task))) return;
              update.mutate({ id: task.id, patch: { completed: done } });
            }}
          />
          {task.completed ? t("completed") : t("markDoneShort")}
        </label>
        <div className="space-y-1">
          <Label htmlFor="task-title">{t("title")}</Label>
          <Input id="task-title" value={form.title} maxLength={1000} disabled={readOnly} onChange={(e) => set("title", e.target.value)} />
        </div>
        <div className="space-y-1">
          <Label id="task-notes-label" htmlFor="task-notes">{t("notes")}</Label>
          <NotesEditor
            id="task-notes"
            labelId="task-notes-label"
            value={form.notes}
            readOnly={readOnly}
            onChange={(v) => set("notes", v)}
            onTick={tick}
          />
          <CardRefLinks notes={form.notes} tasks={siblings} self={task.id} onOpen={onOpenTask} />
        </div>
        <div className="flex flex-wrap gap-2">
          <div className="min-w-36 flex-1 space-y-1">
            <Label htmlFor="task-date">{t("due")}</Label>
            <DateTimeField id="task-date" dateOnly value={form.date} disabled={readOnly} onChange={(v) => set("date", v)} />
          </div>
          {features.due_time && (
            <div className="w-32 space-y-1">
              <Label htmlFor="task-time">{t("time")}</Label>
              <DateTimeField
                id="task-time"
                timeOnly
                value={form.time}
                disabled={readOnly || !form.date}
                onChange={(v) => set("time", v)}
              />
            </div>
          )}
        </div>
        {!features.due_time && <p className="text-xs text-muted-foreground">{t("dateOnly")}</p>}
        {features.priority && (
          <div className="space-y-1">
            <Label htmlFor="task-priority">{t("priority")}</Label>
            <select id="task-priority" className={fieldClass} value={form.priority} disabled={readOnly} onChange={(e) => set("priority", e.target.value)}>
              <option value="">{t("priorities.none")}</option>
              <option value="high">{t("priorities.high")}</option>
              <option value="medium">{t("priorities.medium")}</option>
              <option value="low">{t("priorities.low")}</option>
            </select>
          </div>
        )}
        <AssigneeField task={task} list={list} readOnly={readOnly} />
        <CardMarksField task={task} list={list} readOnly={readOnly} />
        <CardLinksField task={task} siblings={siblings} readOnly={readOnly} onOpen={onOpenTask} />
        {features.reminders && form.date && (
          <div className="space-y-1">
            <Label htmlFor="task-reminder">{t("reminder")}</Label>
            <select id="task-reminder" className={fieldClass} value={form.reminder} disabled={readOnly} onChange={(e) => set("reminder", e.target.value)}>
              <option value="">{t("reminders.none")}</option>
              {form.reminder !== "" && !(reminderChoices as readonly number[]).includes(Number(form.reminder)) && (
                <option value={form.reminder}>{t("reminders.custom")}</option>
              )}
              {reminderChoices.map((m) => (
                <option key={m} value={String(m)}>
                  {reminderLabel(m)}
                </option>
              ))}
            </select>
          </div>
        )}
        <div className="space-y-1">
          <Label htmlFor="task-list">{t("list")}</Label>
          <select
            id="task-list"
            className={fieldClass}
            value={String(form.listId)}
            disabled={readOnly}
            onChange={(e) => setForm((f) => ({ ...f, listId: Number(e.target.value), parentId: "" }))}
          >
            {(writableLists.some((l) => l.id === task.list_id) ? writableLists : [...(list ? [list] : []), ...writableLists]).map((l) => (
              <option key={l.id} value={String(l.id)}>
                {l.account ? `${l.name} · ${l.account}` : l.name}
              </option>
            ))}
          </select>
        </div>
        {form.listId === task.list_id && (
          <div className="space-y-1">
            <Label htmlFor="task-parent">{t("parent")}</Label>
            <select id="task-parent" className={fieldClass} value={form.parentId} disabled={readOnly} onChange={(e) => set("parentId", e.target.value)}>
              <option value="">{t("noParent")}</option>
              {parents.map((p) => (
                <option key={p.id} value={p.id}>
                  {p.title || t("untitled")}
                </option>
              ))}
            </select>
          </div>
        )}
        {task.mail && (
          <Button type="button" variant="outline" size="sm" onClick={() => void openTaskMail(task.id)} data-testid="task-open-email">
            <Mail className="size-4" />
            {t("openEmail")}
          </Button>
        )}
        <div className="flex flex-wrap items-center gap-2 pt-2">
          {!readOnly && (
            <Button type="submit" size="sm" disabled={!dirty || !form.title.trim() || update.isPending}>
              {tc("save")}
            </Button>
          )}
          {dirty && (
            <Button type="button" variant="ghost" size="sm" onClick={() => setForm(start)}>
              {tc("cancel")}
            </Button>
          )}
          <span className="flex-1" />
          {!readOnly &&
            (confirmDelete ? (
              <>
                <span className="text-xs">{t("confirmDelete")}</span>
                <Button
                  type="button"
                  variant="destructive"
                  size="sm"
                  onClick={() => remove.mutate(task.id, { onSuccess: onClose })}
                  disabled={remove.isPending}
                >
                  {tc("delete")}
                </Button>
                <Button type="button" variant="ghost" size="sm" onClick={() => setConfirmDelete(false)}>
                  {tc("cancel")}
                </Button>
              </>
            ) : (
              <Button type="button" variant="ghost" size="icon" aria-label={t("delete")} onClick={() => setConfirmDelete(true)}>
                <Trash2 className="size-4" />
              </Button>
            ))}
        </div>
      </form>
      <div className="pt-4">
        <CardComments task={task} list={list} tasks={siblings} onOpenTask={onOpenTask} />
      </div>
      </div>
    </div>
  );
}

"use client";

import { useState } from "react";
import { Bell, CalendarClock, Flag, Link2, Mail, Milestone, Plus, Tag, UserPlus, X } from "lucide-react";
import { DateTimeField } from "@/components/calendar/DateTimeField";
import { openTaskMail } from "@/hooks/useTasks";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { Board, Task, TaskList, TaskPatch } from "@/types/task";
import { AssigneeProperty, ME, useAssignable } from "./Assignees";
import { LinksProperty } from "./CardLinks";
import { canManageMarks, LabelsProperty, MilestoneProperty } from "./CardMarks";
import { CHIP_BUTTON, CHIP_CLASS, MenuPopover, PanelPopover, useCardSave, useUndoWhenClosed, type MenuItem, type PropertyKey } from "./Pickers";
import { ALL_DAY_REMINDERS, PRIORITY_VALUES, TIMED_REMINDERS, dueTime, isOverdue, priorityLevel, type PriorityLevel } from "./taskUtils";

/** The open card's properties as a row of chips (docs/tasks.md "The task panel"). */

const fieldClass =
  "h-9 w-full rounded-md border border-input bg-background px-2 text-sm text-foreground outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 disabled:opacity-60 dark:bg-input/30";

const DEFAULT_FEATURES = { priority: true, due_time: true, reminders: true };

function browserZone(): string | null {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || null;
  } catch {
    return null;
  }
}

/** A due date as the server takes it: a day, or a day and a time (in the zone it was set in, else the browser's). */
export function duePatch(task: Pick<Task, "due_zone" | "due_all_day">, date: string, time: string): TaskPatch {
  if (!date) return { due: null };
  if (time) return { due: `${date}T${time}:00`, due_all_day: false, due_zone: task.due_zone && !task.due_all_day ? task.due_zone : browserZone() };
  return { due: date, due_all_day: true };
}

type DueState = Pick<Task, "due" | "due_all_day" | "due_zone" | "reminder_minutes">;
const sameDue = (a: DueState, b: DueState) => a.due === b.due && a.due_all_day === b.due_all_day && a.due_zone === b.due_zone && a.reminder_minutes === b.reminder_minutes;

const PRIORITY_COLOR: Record<Exclude<PriorityLevel, null>, string> = {
  high: "text-red-600 dark:text-red-400",
  medium: "text-amber-600 dark:text-amber-400",
  low: "text-sky-600 dark:text-sky-400",
};

function PriorityProperty({ task, readOnly, open, onOpenChange }: { task: Task; readOnly: boolean; open: boolean; onOpenChange: (open: boolean) => void }) {
  const t = useTranslations("tasks");
  const tp = useTranslations("tasks.panel");
  const { save } = useCardSave();
  const level = priorityLevel(task.priority);
  if (!level && !open) return null;
  const inner = (
    <>
      <Flag className={cn("size-3.5 shrink-0", level ? PRIORITY_COLOR[level] : "text-muted-foreground")} aria-hidden />
      {level ? t(`priorities.${level}`) : t("priority")}
    </>
  );
  if (readOnly) return <span className={CHIP_CLASS} data-testid="task-priority">{inner}</span>;
  const set = (next: PriorityLevel) => {
    if (next === level) return;
    save({ priority: next ? PRIORITY_VALUES[next] : 0 }, { priority: task.priority });
  };
  const items: MenuItem[] = (["high", "medium", "low", null] as PriorityLevel[]).map((l) => ({
    key: l ?? "none",
    label: l ? t(`priorities.${l}`) : t("priorities.none"),
    icon: <Flag className={cn("size-3.5", l ? PRIORITY_COLOR[l] : "text-muted-foreground")} aria-hidden />,
    checked: l === level,
    onSelect: () => set(l),
  }));
  return (
    <MenuPopover
      open={open}
      onOpenChange={onOpenChange}
      label={t("priority")}
      items={items}
      trigger={
        <button type="button" className={CHIP_BUTTON} aria-label={level ? tp("priorityIs", { level: t(`priorities.${level}`) }) : t("priority")} data-testid="task-priority">
          {inner}
        </button>
      }
    />
  );
}

/** "12 Dec", "12 Dec 09:30" (with the year when it is not this one). */
function dueLabel(task: Task): string {
  if (!task.due) return "";
  const day = new Date(`${task.due.slice(0, 10)}T00:00:00`);
  const time = dueTime(task);
  const date = day.toLocaleDateString(undefined, { day: "numeric", month: "short", year: day.getFullYear() === new Date().getFullYear() ? undefined : "numeric" });
  return time ? `${date} ${time}` : date;
}

function DueProperty({
  task,
  list,
  readOnly,
  open,
  onOpenChange,
}: {
  task: Task;
  list: TaskList | undefined;
  readOnly: boolean;
  open: boolean;
  onOpenChange: (open: boolean) => void;
}) {
  const t = useTranslations("tasks");
  const tp = useTranslations("tasks.panel");
  const { save } = useCardSave();
  const features = list?.features ?? DEFAULT_FEATURES;
  const state: DueState = { due: task.due, due_all_day: task.due_all_day, due_zone: task.due_zone, reminder_minutes: task.reminder_minutes };
  useUndoWhenClosed(open, state, sameDue, (b) => (b.due ? { due: b.due, due_all_day: b.due_all_day, due_zone: b.due_zone, reminder_minutes: b.reminder_minutes } : { due: null, reminder_minutes: b.reminder_minutes }));
  if (!task.due && !open) return null;
  const overdue = isOverdue(task);
  const inner = (
    <>
      <CalendarClock className="size-3.5 shrink-0" aria-hidden />
      {task.due ? dueLabel(task) : t("due")}
      {task.due && task.reminder_minutes !== null && <Bell className="size-3 shrink-0" aria-label={t("reminder")} />}
    </>
  );
  const cls = cn(overdue && "border-destructive/40 bg-destructive/10 text-destructive");
  if (readOnly) {
    return (
      <span className={cn(CHIP_CLASS, cls)} title={overdue ? t("overdue") : t("due")} data-testid="task-due-chip">
        {inner}
      </span>
    );
  }
  const date = task.due ? task.due.slice(0, 10) : "";
  const time = dueTime(task) ?? "";
  const reminder = task.reminder_minutes === null ? "" : String(task.reminder_minutes);
  const choices: readonly number[] = time ? TIMED_REMINDERS : ALL_DAY_REMINDERS;
  const reminderLabel = (m: number) => {
    if (!time) return m === -540 ? t("reminders.onDay") : t("reminders.dayBefore");
    if (m === 0) return t("reminders.atDue");
    if (m === 1440) return t("reminders.dayBeforeTime");
    return t("reminders.minutes", { count: m });
  };
  return (
    <PanelPopover
      open={open}
      onOpenChange={onOpenChange}
      label={t("due")}
      trigger={
        <button type="button" className={cn(CHIP_BUTTON, cls)} aria-label={task.due ? tp("dueIs", { date: dueLabel(task) }) : t("due")} title={overdue ? t("overdue") : undefined} data-testid="task-due-chip">
          {inner}
        </button>
      }
    >
      <div className="space-y-3 p-2" data-testid="task-due-editor">
        <div className="flex flex-wrap gap-2">
          <div className="min-w-36 flex-1 space-y-1">
            <label htmlFor="task-date" className="text-xs font-medium">
              {t("due")}
            </label>
            <DateTimeField id="task-date" dateOnly value={date} onChange={(v) => save(duePatch(task, v, v ? time : ""))} />
          </div>
          {features.due_time && (
            <div className="w-28 space-y-1">
              <label htmlFor="task-time" className="text-xs font-medium">
                {t("time")}
              </label>
              <DateTimeField id="task-time" timeOnly value={time} disabled={!date} onChange={(v) => save(duePatch(task, date, v))} />
            </div>
          )}
        </div>
        {!features.due_time && <p className="text-xs text-muted-foreground">{t("dateOnly")}</p>}
        {features.reminders && date && (
          <div className="space-y-1">
            <label htmlFor="task-reminder" className="text-xs font-medium">
              {t("reminder")}
            </label>
            <select
              id="task-reminder"
              className={fieldClass}
              value={reminder}
              onChange={(e) => save({ reminder_minutes: e.target.value === "" ? null : Number(e.target.value) })}
            >
              <option value="">{t("reminders.none")}</option>
              {reminder !== "" && !choices.includes(Number(reminder)) && <option value={reminder}>{t("reminders.custom")}</option>}
              {choices.map((m) => (
                <option key={m} value={String(m)}>
                  {reminderLabel(m)}
                </option>
              ))}
            </select>
          </div>
        )}
        <div className="flex justify-between gap-2">
          {date ? (
            <button
              type="button"
              className="inline-flex items-center gap-1 rounded px-2 py-1 text-xs text-muted-foreground hover:bg-accent hover:text-foreground"
              onClick={() => {
                save({ due: null });
                onOpenChange(false);
              }}
            >
              <X className="size-3.5" aria-hidden />
              {tp("removeDue")}
            </button>
          ) : (
            <span />
          )}
          <button type="button" className="rounded bg-primary px-3 py-1 text-xs font-medium text-primary-foreground hover:bg-primary/90" onClick={() => onOpenChange(false)}>
            {tp("done")}
          </button>
        </div>
      </div>
    </PanelPopover>
  );
}

/** What + Add offers: the properties a card can have and does not have yet. */
export function emptyProperties(task: Task, list: TaskList | undefined, board: Board | undefined, shared: boolean): PropertyKey[] {
  const features = list?.features ?? DEFAULT_FEATURES;
  const out: PropertyKey[] = [];
  if (shared ? task.assignees.length === 0 : !task.assigned_to_me) out.push("assignees");
  if (!task.due) out.push("due");
  if (features.priority && !priorityLevel(task.priority)) out.push("priority");
  if (board && (task.labels ?? []).length === 0 && ((board.labels ?? []).length > 0 || canManageMarks(list))) out.push("labels");
  if (board && !task.milestone && (board.milestones ?? []).length > 0) out.push("milestone");
  if (task.number && (task.links ?? []).length === 0) out.push("links");
  return out;
}

/**
 * The open card's properties, a chip each: assignees, labels, priority,
 * due date, milestone, links and the email it was made from. A property the
 * card does not have is not shown; + Add lists them. `open` is the chip
 * whose picker is open (also opened by the panel's keys).
 */
export function CardProperties({
  task,
  list,
  board,
  siblings,
  readOnly,
  open,
  setOpen,
  onOpenTask,
}: {
  task: Task;
  list: TaskList | undefined;
  board: Board | undefined;
  siblings: Task[];
  readOnly: boolean;
  open: PropertyKey | null;
  setOpen: (key: PropertyKey | null) => void;
  onOpenTask?: (id: string) => void;
}) {
  const t = useTranslations("tasks");
  const tp = useTranslations("tasks.panel");
  const ta = useTranslations("tasks.assign");
  const tm = useTranslations("tasks.marks");
  const tl = useTranslations("tasks.links");
  const { save } = useCardSave();
  const assignable = useAssignable(list);
  const [adding, setAdding] = useState(false);
  const features = list?.features ?? DEFAULT_FEATURES;
  const props = (key: PropertyKey) => ({ open: open === key, onOpenChange: (o: boolean) => setOpen(o ? key : open === key ? null : open) });
  const empty = readOnly ? [] : emptyProperties(task, list, board, assignable.shared);

  const addItems: MenuItem[] = empty.map((key) => {
    switch (key) {
      case "assignees":
        return assignable.shared
          ? { key, label: ta("label"), icon: <UserPlus className="size-4" aria-hidden />, onSelect: () => setOpen("assignees") }
          : { key, label: ta("assignMe"), icon: <UserPlus className="size-4" aria-hidden />, onSelect: () => save({ assignees: [ME] }, { assignees: [] }) };
      case "due":
        return { key, label: tp("dueDate"), icon: <CalendarClock className="size-4" aria-hidden />, onSelect: () => setOpen("due") };
      case "priority":
        return { key, label: t("priority"), icon: <Flag className="size-4" aria-hidden />, onSelect: () => setOpen("priority") };
      case "labels":
        return { key, label: tm("labels"), icon: <Tag className="size-4" aria-hidden />, onSelect: () => setOpen("labels") };
      case "milestone":
        return { key, label: tm("milestone"), icon: <Milestone className="size-4" aria-hidden />, onSelect: () => setOpen("milestone") };
      case "links":
        return { key, label: tl("title"), icon: <Link2 className="size-4" aria-hidden />, onSelect: () => setOpen("links") };
    }
  }).map((i) => ({ ...i, testId: `task-add-${i.key}` }));

  return (
    <div className="flex flex-wrap items-center gap-1.5" role="group" aria-label={tp("properties")} data-testid="task-properties">
      <AssigneeProperty task={task} list={list} readOnly={readOnly} {...props("assignees")} />
      <LabelsProperty task={task} list={list} board={board} readOnly={readOnly} {...props("labels")} />
      {features.priority && <PriorityProperty task={task} readOnly={readOnly} {...props("priority")} />}
      <DueProperty task={task} list={list} readOnly={readOnly} {...props("due")} />
      <MilestoneProperty task={task} board={board} readOnly={readOnly} {...props("milestone")} />
      <LinksProperty task={task} siblings={siblings} readOnly={readOnly} onOpen={onOpenTask} {...props("links")} />
      {task.mail && (
        <button type="button" className={CHIP_BUTTON} onClick={() => void openTaskMail(task.id)} title={t("fromEmail")} data-testid="task-open-email">
          <Mail className="size-3.5" aria-hidden />
          {t("openEmail")}
        </button>
      )}
      {addItems.length > 0 && (
        <MenuPopover
          open={adding}
          onOpenChange={setAdding}
          label={tp("add")}
          items={addItems}
          trigger={
            <button
              type="button"
              className="inline-flex min-h-7 items-center gap-1 rounded-full border border-dashed border-muted-foreground/40 px-2 py-0.5 text-xs text-muted-foreground transition-colors hover:border-primary hover:text-primary focus-visible:outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50"
              data-testid="task-add-property"
            >
              <Plus className="size-3.5" aria-hidden />
              {tp("add")}
            </button>
          }
        />
      )}
    </div>
  );
}

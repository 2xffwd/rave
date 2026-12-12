"use client";

import { useMemo } from "react";
import { Plus, User } from "lucide-react";
import { useBoardMembers } from "@/hooks/useBoards";
import { avatarColor, avatarInitial } from "@/lib/avatar";
import { useTranslations } from "@/lib/i18n";
import type { Task, TaskList } from "@/types/task";
import { CHIP_BUTTON, CHIP_CLASS, PanelPopover, SearchPicker, sameIds, useCardSave, useUndoWhenClosed } from "./Pickers";

/** The user as the assignee of a task in a list that is not shared. */
export const ME = "me";

/** A shared board's people by Matrix ID (none for other lists), and the user's ID there. */
export interface Assignable {
  /** Members (joined and invited) in the order the server gives them. */
  people: { id: string; name: string }[];
  names: Map<string, string>;
  /** The user's Matrix ID on a shared board; "me" on any other list. */
  me: string;
  shared: boolean;
}

export function useAssignable(list: TaskList | undefined): Assignable {
  const shared = list?.kind === "matrix";
  const { data } = useBoardMembers(list?.id ?? 0, shared);
  return useMemo(() => {
    const people = (data?.members ?? []).map((m) => ({ id: m.user_id, name: m.name?.trim() || m.user_id }));
    return { people, names: new Map(people.map((p) => [p.id, p.name])), me: shared ? (list?.shared?.user_id ?? "") : ME, shared };
  }, [data, shared, list?.shared?.user_id]);
}

/** A Matrix user ID as a card's assignee (`@local:server`), as the server checks it. */
export function isUserId(s: string): boolean {
  return s.length > 3 && s.length <= 255 && s.startsWith("@") && s.slice(1).includes(":") && !/[\s\p{Cc}]/u.test(s);
}

/** A person's name: from the board's members, else their Matrix ID. */
function nameOf(id: string, a: Assignable): string {
  return a.names.get(id) ?? id;
}

/** Who a card is assigned to: a small circle each (at most three, then +n). */
export function AssigneeFaces({ ids, assignable }: { ids: string[]; assignable: Assignable }) {
  const t = useTranslations("tasks.assign");
  if (ids.length === 0) return null;
  const names = ids.map((id) => nameOf(id, assignable));
  const label =
    ids.length === 1 && ids[0] === ME
      ? t("toMe")
      : t("assignedTo", { names: names.map((n, i) => (ids[i] === assignable.me ? t("you", { name: n }) : n)).join(", ") });
  const shown = ids.slice(0, 3);
  return (
    <span className="ml-auto inline-flex items-center -space-x-1" title={label} aria-label={label} role="img" data-testid="card-assignees">
      {shown.map((id, i) =>
        id === ME ? (
          <span key={id} className="flex size-5 items-center justify-center rounded-full bg-primary text-primary-foreground ring-2 ring-card" aria-hidden>
            <User className="size-3" />
          </span>
        ) : (
          <span
            key={id}
            className="flex size-5 items-center justify-center rounded-full text-[10px] font-semibold text-white ring-2 ring-card"
            style={{ backgroundColor: avatarColor(id) }}
            aria-hidden
          >
            {avatarInitial(names[i], id.replace(/^@/, ""))}
          </span>
        ),
      )}
      {ids.length > shown.length && (
        <span className="flex size-5 items-center justify-center rounded-full bg-muted text-[10px] text-muted-foreground ring-2 ring-card" aria-hidden>
          +{ids.length - shown.length}
        </span>
      )}
    </span>
  );
}

/** One person's circle (the user's own on a list that is not shared). */
function Face({ id, name }: { id: string; name: string }) {
  if (id === ME) {
    return (
      <span className="flex size-5 shrink-0 items-center justify-center rounded-full bg-primary text-primary-foreground" aria-hidden>
        <User className="size-3" />
      </span>
    );
  }
  return (
    <span className="flex size-5 shrink-0 items-center justify-center rounded-full text-[10px] font-semibold text-white" style={{ backgroundColor: avatarColor(id) }} aria-hidden>
      {avatarInitial(name, id.replace(/^@/, ""))}
    </span>
  );
}

/**
 * Who the task is assigned to, as a chip in the task's panel. On a shared
 * board: the people's circles, opening a picker of the board's members to
 * search (saved at each pick). On any other list only the user: a chip
 * "Assigned to me" that takes it off again (+ Add assigns).
 */
export function AssigneeProperty({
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
  const t = useTranslations("tasks.assign");
  const { save } = useCardSave();
  const assignable = useAssignable(list);
  // A shared card sends its whole list again: anything that is not a Matrix
  // ID (written by another app) is left out, so the change is not refused.
  const clean = (ids: string[]) => (assignable.shared ? ids.filter(isUserId) : ids);
  const set = (ids: string[], undo?: boolean) => save({ assignees: clean(ids) }, undo ? { assignees: clean(task.assignees) } : undefined);
  useUndoWhenClosed(open, task.assignees, sameIds, (before) => ({ assignees: clean(before) }));

  if (!assignable.shared) {
    if (!task.assigned_to_me) return null;
    const inner = (
      <>
        <Face id={ME} name="" />
        {t("toMe")}
      </>
    );
    if (readOnly) return <span className={CHIP_CLASS} data-testid="task-assignees">{inner}</span>;
    return (
      <button type="button" className={CHIP_BUTTON} aria-pressed title={t("unassignMe")} onClick={() => set([], true)} data-testid="task-assignees">
        {inner}
      </button>
    );
  }

  const ids = task.assignees.filter(isUserId);
  if (ids.length === 0 && !open) return null;
  // Members (the user first), and anyone assigned who is no longer one.
  const members = [...assignable.people].sort((a, b) => Number(b.id === assignable.me) - Number(a.id === assignable.me));
  const people = [...members, ...ids.filter((id) => !assignable.names.has(id)).map((id) => ({ id, name: id }))];
  const label = (p: { id: string; name: string }) => (p.id === assignable.me ? t("you", { name: p.name }) : p.name);
  const names = ids.map((id) => label({ id, name: nameOf(id, assignable) }));
  const chipLabel = ids.length > 0 ? t("assignedTo", { names: names.join(", ") }) : t("label");
  const faces = (
    <>
      <span className="flex -space-x-1">
        {ids.slice(0, 5).map((id) => (
          <Face key={id} id={id} name={nameOf(id, assignable)} />
        ))}
      </span>
      {ids.length > 5 && <span className="text-muted-foreground">+{ids.length - 5}</span>}
      {ids.length === 1 && <span className="truncate">{names[0]}</span>}
      {ids.length === 0 && <span className="text-muted-foreground">{t("label")}</span>}
    </>
  );
  if (readOnly) {
    return (
      <span className={CHIP_CLASS} title={chipLabel} aria-label={chipLabel} role="img" data-testid="task-assignees-chip">
        {faces}
      </span>
    );
  }
  return (
    <PanelPopover
      open={open}
      onOpenChange={onOpenChange}
      label={t("label")}
      trigger={
        <button type="button" className={CHIP_BUTTON} title={chipLabel} aria-label={t("change", { label: chipLabel })} data-testid="task-assignees-chip">
          {faces}
          <Plus className="size-3 text-muted-foreground" aria-hidden />
        </button>
      }
    >
      <SearchPicker
        label={t("search")}
        items={people.map((p) => ({ id: p.id, label: label(p), hint: p.name !== p.id ? p.id : undefined, leading: <Face id={p.id} name={p.name} /> }))}
        selected={new Set(ids)}
        multiple
        onToggle={(id) => set(ids.includes(id) ? ids.filter((x) => x !== id) : [...ids, id])}
        empty={t("nobody")}
        testId="task-assignees"
      />
    </PanelPopover>
  );
}

"use client";

import { useTranslations } from "@/lib/i18n";
import type { BoardColumn, TaskChange } from "@/types/task";
import type { Assignable } from "./Assignees";

/** Why a card is marked as changed, in words: New, Assigned to you, Moved from Next, 2 new comments, Edited. */
export function useChangeReasons(columns: BoardColumn[], columnName: (c: BoardColumn) => string): (c: TaskChange) => string[] {
  const t = useTranslations("tasks.changes");
  return (c) => {
    const out: string[] = [];
    if (c.new) out.push(t("new"));
    if (c.assigned) out.push(t("assigned"));
    if (c.moved_from && !c.new) {
      const from = columns.find((col) => col.id === c.moved_from);
      out.push(from ? t("moved", { column: columnName(from) }) : t("movedAway"));
    }
    if (c.comments > 0) out.push(t("comments", { count: c.comments }));
    if (c.edited && !c.new) out.push(t("edited"));
    return out;
  };
}

/**
 * A card someone else changed since the user last looked: a dot and the
 * reason; who did it in its title. Opening the card takes it away.
 */
export function CardChangeMark({ reasons, change, assignable }: { reasons: string[]; change: TaskChange; assignable: Assignable }) {
  const t = useTranslations("tasks.changes");
  if (reasons.length === 0) return null;
  const text = reasons.join(" · ");
  const name = assignable.names.get(change.by) ?? change.by;
  const title = change.agent ? t("byAgent", { reasons: text }) : name ? t("by", { reasons: text, name }) : text;
  return (
    <span className="inline-flex min-w-0 items-center gap-1 self-start text-[11px] font-medium text-primary" title={title} data-testid="card-change">
      <span aria-hidden className="size-1.5 shrink-0 rounded-full bg-primary" />
      <span className="sr-only">{title}</span>
      <span aria-hidden className="truncate">
        {text}
      </span>
    </span>
  );
}

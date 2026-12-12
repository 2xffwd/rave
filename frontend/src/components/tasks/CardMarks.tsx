"use client";

import { Fragment, useState } from "react";
import { ArchiveRestore, ChevronDown, ChevronRight, Milestone, Tag } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useBoard, useUpdateTask } from "@/hooks/useTasks";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { Board, BoardCard, BoardMilestone, Task, TaskList } from "@/types/task";
import { BlockedMark } from "./CardLinks";
import { archivedGroups, cardRefParts, cardRefs, chipClass, labelsOf, MAX_CARD_LABELS, milestoneOf, sortedMilestones, type MarksFilter } from "./marks";

/** Labels, milestones and card numbers on cards (backend tasks::marks; docs/tasks.md "Labels, milestones and numbers"). */

const fieldClass =
  "h-8 rounded-md border border-input bg-background px-2 text-xs text-foreground outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 dark:bg-input/30";

/** A milestone's date as shown ("12 Dec"). */
export function shortDate(day: string | null | undefined): string {
  if (!day) return "";
  const d = new Date(`${day}T00:00:00`);
  return Number.isNaN(d.getTime()) ? "" : d.toLocaleDateString(undefined, { day: "numeric", month: "short", year: d.getFullYear() === new Date().getFullYear() ? undefined : "numeric" });
}

/** A card's number, a blocked mark, its labels and its milestone, as a row of small chips (nothing when it has none). */
export function CardMarks({ card, board }: { card: Task; board: Board }) {
  const t = useTranslations("tasks.marks");
  const labels = labelsOf(card, board.labels);
  const milestone = milestoneOf(card, board.milestones);
  if (!card.number && labels.length === 0 && !milestone && !card.blocked) return null;
  return (
    <span className="flex flex-wrap items-center gap-1" data-testid="card-marks">
      {card.number ? (
        <span className="text-[11px] tabular-nums text-muted-foreground" title={t("number", { number: card.number })} data-testid="card-number">
          #{card.number}
        </span>
      ) : null}
      <BlockedMark card={card} />
      {labels.map((l) => (
        <span key={l.id} className={cn("max-w-32 truncate rounded px-1.5 py-0.5 text-[10px] font-medium", chipClass(l.color))} title={t("labelNamed", { name: l.name })} data-testid="card-label">
          {l.name}
        </span>
      ))}
      {milestone && (
        <span className="inline-flex max-w-32 items-center gap-0.5 rounded border border-border px-1 py-0.5 text-[10px] text-muted-foreground" title={t("milestoneNamed", { name: milestone.name })} data-testid="card-milestone">
          <Milestone className="size-3 shrink-0" aria-hidden />
          <span className="truncate">{milestone.name}</span>
        </span>
      )}
    </span>
  );
}

/**
 * Text with its card references (#12) as links that open the card, when
 * the board has a card of that number (`resolve`); others stay text. For
 * notes, and for any other text shown in a board's context.
 */
export function CardRefText({ text, resolve, onOpen }: { text: string; resolve: (n: number) => Task | undefined; onOpen: (task: Task) => void }) {
  const t = useTranslations("tasks.marks");
  return (
    <>
      {cardRefParts(text).map((p, i) => {
        const target = p.number !== undefined ? resolve(p.number) : undefined;
        if (!target) return <Fragment key={i}>{p.text}</Fragment>;
        return (
          <button
            key={i}
            type="button"
            className="text-primary underline underline-offset-2 hover:opacity-80"
            title={t("openCard", { number: p.number ?? 0, title: target.title })}
            draggable={false}
            onClick={(e) => {
              e.stopPropagation();
              onOpen(target);
            }}
            onPointerDown={(e) => e.stopPropagation()}
            onKeyDown={(e) => e.stopPropagation()}
          >
            {p.text}
          </button>
        );
      })}
    </>
  );
}

/** The cards a task's notes refer to (#12), each to open. */
export function CardRefLinks({ notes, tasks, self, onOpen }: { notes: string; tasks: Task[]; self: string; onOpen?: (id: string) => void }) {
  const t = useTranslations("tasks.marks");
  if (!onOpen) return null;
  const found = cardRefs(notes)
    .map((n) => tasks.find((x) => x.number === n && x.id !== self))
    .filter((x): x is Task => !!x);
  if (found.length === 0) return null;
  return (
    <p className="flex flex-wrap items-center gap-1.5 text-xs text-muted-foreground" data-testid="task-refs">
      {t("refersTo")}
      {found.map((x) => (
        <button key={x.id} type="button" className="max-w-48 truncate text-primary underline underline-offset-2 hover:opacity-80" onClick={() => onOpen(x.id)}>
          #{x.number} {x.title || ""}
        </button>
      ))}
    </p>
  );
}

/**
 * A task's labels and milestone in its panel, saved at once: the board's
 * labels to tick and its milestones to pick. Nothing when the list's board
 * has neither.
 */
export function CardMarksField({ task, list, readOnly }: { task: Task; list: TaskList | undefined; readOnly: boolean }) {
  const t = useTranslations("tasks.marks");
  const { data: board } = useBoard(list?.id ?? null);
  const update = useUpdateTask();
  const milestoneLabel = useMilestoneLabel();
  const labels = board?.labels ?? [];
  const milestones = sortedMilestones(board?.milestones);
  if (labels.length === 0 && milestones.length === 0) return null;
  const mine = new Set(task.labels ?? []);
  const toggle = (id: string) => {
    // In the board's order.
    const next = labels.filter((l) => (l.id === id ? !mine.has(id) : mine.has(l.id))).map((l) => l.id);
    update.mutate({ id: task.id, patch: { labels: next } });
  };
  return (
    <div className="space-y-2" data-testid="task-marks">
      {labels.length > 0 && (
        <fieldset className="space-y-1">
          <legend className="text-sm font-medium">{t("labels")}</legend>
          <div className="flex flex-wrap gap-1.5">
            {labels.map((l) => {
              const on = mine.has(l.id);
              return (
                <button
                  key={l.id}
                  type="button"
                  role="checkbox"
                  aria-checked={on}
                  disabled={readOnly || (!on && mine.size >= MAX_CARD_LABELS)}
                  onClick={() => toggle(l.id)}
                  className={cn(
                    "max-w-40 truncate rounded px-2 py-0.5 text-xs font-medium disabled:opacity-60",
                    on ? chipClass(l.color) : "border border-dashed border-border text-muted-foreground hover:bg-accent",
                  )}
                >
                  {l.name}
                </button>
              );
            })}
          </div>
        </fieldset>
      )}
      {milestones.length > 0 && (
        <div className="space-y-1">
          <label htmlFor="task-milestone" className="text-sm font-medium">
            {t("milestone")}
          </label>
          <select
            id="task-milestone"
            className={cn(fieldClass, "h-9 w-full text-sm")}
            value={task.milestone && milestones.some((m) => m.id === task.milestone) ? task.milestone : ""}
            disabled={readOnly}
            onChange={(e) => update.mutate({ id: task.id, patch: { milestone: e.target.value || null } })}
          >
            <option value="">{t("noMilestone")}</option>
            {milestones.map((m) => (
              <option key={m.id} value={m.id}>
                {milestoneLabel(m)}
              </option>
            ))}
          </select>
        </div>
      )}
    </div>
  );
}

/** A milestone as a menu names it: "0.14 (released 12 Dec)", "0.15 (15 Jan)". */
function useMilestoneLabel(): (m: BoardMilestone) => string {
  const t = useTranslations("tasks.marks");
  return (m) => {
    const date = shortDate(m.date);
    if (m.state === "released") return date ? t("releasedOn", { name: m.name, date }) : t("released", { name: m.name });
    return date ? t("plannedFor", { name: m.name, date }) : m.name;
  };
}

/** The board's filter by label and by milestone. */
export function MarksFilterBar({ board, filter, onChange }: { board: Board; filter: MarksFilter; onChange: (f: MarksFilter) => void }) {
  const t = useTranslations("tasks.marks");
  const milestoneLabel = useMilestoneLabel();
  const labels = board.labels ?? [];
  const milestones = sortedMilestones(board.milestones);
  if (labels.length === 0 && milestones.length === 0) return null;
  return (
    <span className="flex flex-wrap items-center gap-1.5">
      {labels.length > 0 && (
        <span className="inline-flex items-center gap-1">
          <Tag className="size-4 text-muted-foreground" aria-hidden />
          <select
            aria-label={t("filterLabel")}
            className={fieldClass}
            value={filter.labels[0] ?? ""}
            onChange={(e) => onChange({ ...filter, labels: e.target.value ? [e.target.value] : [] })}
            data-testid="board-filter-label"
          >
            <option value="">{t("anyLabel")}</option>
            {labels.map((l) => (
              <option key={l.id} value={l.id}>
                {l.name}
              </option>
            ))}
          </select>
        </span>
      )}
      {milestones.length > 0 && (
        <span className="inline-flex items-center gap-1">
          <Milestone className="size-4 text-muted-foreground" aria-hidden />
          <select
            aria-label={t("filterMilestone")}
            className={fieldClass}
            value={filter.milestone ?? ""}
            onChange={(e) => onChange({ ...filter, milestone: e.target.value || null })}
            data-testid="board-filter-milestone"
          >
            <option value="">{t("anyMilestone")}</option>
            <option value="open">{t("openMilestones")}</option>
            <option value="none">{t("noMilestone")}</option>
            {milestones.map((m) => (
              <option key={m.id} value={m.id}>
                {milestoneLabel(m)}
              </option>
            ))}
          </select>
        </span>
      )}
    </span>
  );
}

/** Archived cards by milestone: "0.14 (12 Dec, 14 cards)", each group opening to its cards. */
export function ArchivedByMilestone({ board, cards, onRestore, onOpen }: { board: Board; cards: BoardCard[]; onRestore: (c: BoardCard) => void; onOpen: (c: BoardCard) => void }) {
  const t = useTranslations("tasks");
  const tb = useTranslations("tasks.board");
  const tm = useTranslations("tasks.marks");
  const groups = archivedGroups(cards, board.milestones);
  const [open, setOpen] = useState<Set<string>>(() => new Set(groups.length === 1 ? [groups[0].milestone?.id ?? ""] : []));
  if (cards.length === 0) return <p className="px-3 py-2 text-xs text-muted-foreground">{tb("noArchived")}</p>;
  const flip = (key: string) =>
    setOpen((s) => {
      const n = new Set(s);
      if (n.has(key)) n.delete(key);
      else n.add(key);
      return n;
    });
  return (
    <div className="max-h-64 overflow-y-auto border-b border-border" data-testid="archived-cards">
      {groups.map((g) => {
        const key = g.milestone?.id ?? "";
        const shown = open.has(key);
        const date = shortDate(g.milestone?.date);
        const heading = g.milestone
          ? date
            ? tm("groupDated", { name: g.milestone.name, date, count: g.cards.length })
            : tm("group", { name: g.milestone.name, count: g.cards.length })
          : tm("groupNone", { count: g.cards.length });
        return (
          <section key={key || "none"} data-testid="archived-group">
            <button
              type="button"
              aria-expanded={shown}
              onClick={() => flip(key)}
              className="flex w-full items-center gap-1 px-3 py-1.5 text-left text-xs font-medium text-muted-foreground hover:text-foreground"
            >
              {shown ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
              {g.milestone && <Milestone className="size-3.5" aria-hidden />}
              {heading}
            </button>
            {shown && (
              <ul className="divide-y divide-border border-t border-border">
                {g.cards.map((c) => (
                  <li key={c.id} className="flex items-center gap-2 px-3 py-1.5 text-sm">
                    {c.number ? <span className="text-xs tabular-nums text-muted-foreground">#{c.number}</span> : null}
                    <button type="button" className="min-w-0 flex-1 truncate text-left text-muted-foreground hover:text-foreground" onClick={() => onOpen(c)}>
                      {c.title || t("untitled")}
                    </button>
                    <Button variant="ghost" size="sm" onClick={() => onRestore(c)}>
                      <ArchiveRestore className="size-4" />
                      {tb("restore")}
                    </Button>
                  </li>
                ))}
              </ul>
            )}
          </section>
        );
      })}
    </div>
  );
}

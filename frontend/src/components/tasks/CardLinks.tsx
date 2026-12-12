"use client";

import { useState } from "react";
import { Ban, Plus, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { confirmDialog } from "@/components/shared/ConfirmDialog";
import { useUpdateTask } from "@/hooks/useTasks";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { Task, TaskLink, TaskLinkType } from "@/types/task";

/** Links between cards (backend tasks::links; docs/tasks.md "Links between cards"). */

/** The link types, in the order the panel shows them. */
export const LINK_TYPES: TaskLinkType[] = ["blocked_by", "blocks", "related"];
/** Links one card can be given (the server's MAX_CARD_LINKS). */
export const MAX_CARD_LINKS = 50;

const fieldClass =
  "h-8 rounded-md border border-input bg-background px-2 text-xs text-foreground outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 disabled:opacity-60 dark:bg-input/30";

/** The cards a task waits for that are not done. */
export function openBlockers(task: Pick<Task, "links">): TaskLink[] {
  return (task.links ?? []).filter((l) => l.type === "blocked_by" && !l.done);
}

/** A card number as typed: "12" or "#12"; null when it is not one. */
export function parseCardNumber(v: string): number | null {
  const m = /^#?\s*(\d{1,10})$/.exec(v.trim());
  if (!m) return null;
  const n = Number(m[1]);
  return n >= 1 && n <= 1_000_000_000 ? n : null;
}

/** A task's links with one added or one removed, as the server takes them (all of them). */
export function linksWith(task: Pick<Task, "links">, change: { add?: { type: TaskLinkType; card: number }; remove?: TaskLink }): { type: TaskLinkType; card: number }[] {
  const all = (task.links ?? []).map((l) => ({ type: l.type, card: l.card }));
  const kept = change.remove ? all.filter((l) => !(l.type === change.remove?.type && l.card === change.remove?.card)) : all;
  if (change.add && !kept.some((l) => l.type === change.add?.type && l.card === change.add?.card)) kept.push(change.add);
  return kept;
}

/**
 * Asks before a blocked card is marked done or moved to Done (`column`: the
 * column's name, for a move). True: go on.
 */
export function useBlockedGuard(): (task: Pick<Task, "links" | "blocked">, column?: string) => Promise<boolean> {
  const t = useTranslations("tasks.links");
  return async (task, column) => {
    const open = openBlockers(task);
    if (!task.blocked || open.length === 0) return true;
    const cards = open.map((l) => `#${l.card} ${l.title}`.trim()).join(", ");
    return confirmDialog({
      title: t("guardTitle"),
      message: column ? t("guardMove", { count: open.length, cards, column }) : t("guardDone", { count: open.length, cards }),
      confirmLabel: column ? t("moveAnyway") : t("doneAnyway"),
    });
  };
}

/** The mark on a blocked card: what blocks it in its tooltip. */
export function BlockedMark({ card }: { card: Pick<Task, "links" | "blocked"> }) {
  const t = useTranslations("tasks.links");
  const open = openBlockers(card);
  if (!card.blocked || open.length === 0) return null;
  const label = t("blockedBy", { cards: open.map((l) => `#${l.card}`).join(", ") });
  return (
    <span
      className="inline-flex items-center gap-0.5 rounded bg-destructive/10 px-1.5 py-0.5 text-[10px] font-medium text-destructive"
      title={label}
      aria-label={label}
      role="img"
      data-testid="card-blocked"
    >
      <Ban className="size-3" aria-hidden />
      {t("blocked")}
    </span>
  );
}

/**
 * A task's links in its panel: grouped by type, each opening its card and
 * removable; a type and a card number to add one. Saved at once.
 */
export function CardLinksField({ task, siblings, readOnly, onOpen }: { task: Task; siblings: Task[]; readOnly: boolean; onOpen?: (id: string) => void }) {
  const t = useTranslations("tasks.links");
  const tt = useTranslations("tasks");
  const update = useUpdateTask();
  const [type, setType] = useState<TaskLinkType>("blocked_by");
  const [card, setCard] = useState("");
  const [error, setError] = useState("");
  const links = task.links ?? [];
  // A card no one numbered yet cannot be named by another.
  if (!task.number && links.length === 0) return null;
  const typeLabel = (k: TaskLinkType) => (k === "blocked_by" ? t("blockedByType") : k === "blocks" ? t("blocksType") : t("relatedType"));
  const save = (next: { type: TaskLinkType; card: number }[]) => update.mutate({ id: task.id, patch: { links: next } });
  const add = () => {
    const n = parseCardNumber(card);
    if (n === null) return setError(t("notANumber"));
    if (n === task.number) return setError(t("self"));
    if (!siblings.some((s) => s.number === n && s.id !== task.id)) return setError(t("noSuchCard", { number: n }));
    setError("");
    setCard("");
    save(linksWith(task, { add: { type, card: n } }));
  };
  const others = siblings.filter((s) => s.id !== task.id && s.number);
  return (
    <div className="space-y-1.5" data-testid="task-links">
      <p className="text-sm font-medium">{t("title")}</p>
      {LINK_TYPES.map((k) => {
        const of = links.filter((l) => l.type === k);
        if (of.length === 0) return null;
        return (
          <div key={k} className="space-y-0.5" data-testid={`task-links-${k}`}>
            <p className="text-xs text-muted-foreground">{typeLabel(k)}</p>
            <ul className="space-y-0.5">
              {of.map((l) => (
                <li key={`${l.type}-${l.card}`} className="flex items-center gap-1.5 text-sm">
                  <button
                    type="button"
                    className={cn("min-w-0 flex-1 truncate text-left hover:underline", l.done && "text-muted-foreground line-through")}
                    title={l.done ? t("cardDone", { number: l.card }) : t("openCard", { number: l.card })}
                    disabled={!onOpen}
                    onClick={() => onOpen?.(l.id)}
                  >
                    <span className="mr-1 tabular-nums text-muted-foreground">#{l.card}</span>
                    {l.title || tt("untitled")}
                  </button>
                  {!readOnly && (
                    <Button type="button" variant="ghost" size="icon" className="size-6" aria-label={t("remove", { number: l.card })} onClick={() => save(linksWith(task, { remove: l }))}>
                      <X className="size-3.5" />
                    </Button>
                  )}
                </li>
              ))}
            </ul>
          </div>
        );
      })}
      {!readOnly && links.length < MAX_CARD_LINKS && (
        <div className="flex flex-wrap items-center gap-1.5">
          <select aria-label={t("type")} className={fieldClass} value={type} onChange={(e) => setType(e.target.value as TaskLinkType)}>
            {LINK_TYPES.map((k) => (
              <option key={k} value={k}>
                {typeLabel(k)}
              </option>
            ))}
          </select>
          <input
            aria-label={t("card")}
            className={cn(fieldClass, "w-24")}
            placeholder="#12"
            list={`task-link-cards-${task.id}`}
            value={card}
            onChange={(e) => {
              setCard(e.target.value);
              setError("");
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                // Not the panel's form: this field saves on its own.
                e.preventDefault();
                add();
              }
            }}
          />
          <datalist id={`task-link-cards-${task.id}`}>
            {others.slice(0, 200).map((s) => (
              <option key={s.id} value={`#${s.number}`}>
                {s.title}
              </option>
            ))}
          </datalist>
          <Button type="button" variant="outline" size="sm" onClick={add} disabled={!card.trim() || update.isPending}>
            <Plus className="size-4" />
            {t("add")}
          </Button>
        </div>
      )}
      {error && (
        <p className="text-xs text-destructive" role="alert">
          {error}
        </p>
      )}
    </div>
  );
}

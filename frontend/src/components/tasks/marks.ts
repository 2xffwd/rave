import type { Board, BoardCard, BoardLabel, BoardMilestone, LabelColor, Task } from "@/types/task";

/** Labels, milestones and card numbers on boards (backend tasks::marks; docs/tasks.md "Labels, milestones and numbers"). */

export const LABEL_COLORS: LabelColor[] = ["gray", "blue", "red", "green", "yellow", "purple", "pink", "orange", "teal"];
/** As the server allows (tasks::marks). */
export const MAX_LABELS = 50;
export const MAX_MILESTONES = 50;
export const MAX_NAME_CHARS = 60;
export const MAX_CARD_LABELS = 20;

/** A label chip's colours: fixed classes per palette name (never a colour from the board itself). */
const CHIP: Record<LabelColor, string> = {
  gray: "bg-zinc-200 text-zinc-800 dark:bg-zinc-700 dark:text-zinc-100",
  blue: "bg-blue-100 text-blue-800 dark:bg-blue-900/60 dark:text-blue-100",
  red: "bg-red-100 text-red-800 dark:bg-red-900/60 dark:text-red-100",
  green: "bg-green-100 text-green-800 dark:bg-green-900/60 dark:text-green-100",
  yellow: "bg-yellow-100 text-yellow-900 dark:bg-yellow-900/60 dark:text-yellow-100",
  purple: "bg-purple-100 text-purple-800 dark:bg-purple-900/60 dark:text-purple-100",
  pink: "bg-pink-100 text-pink-800 dark:bg-pink-900/60 dark:text-pink-100",
  orange: "bg-orange-100 text-orange-900 dark:bg-orange-900/60 dark:text-orange-100",
  teal: "bg-teal-100 text-teal-800 dark:bg-teal-900/60 dark:text-teal-100",
};

/** A swatch's colour (the editor's colour picker). */
const SWATCH: Record<LabelColor, string> = {
  gray: "bg-zinc-400",
  blue: "bg-blue-500",
  red: "bg-red-500",
  green: "bg-green-500",
  yellow: "bg-yellow-500",
  purple: "bg-purple-500",
  pink: "bg-pink-500",
  orange: "bg-orange-500",
  teal: "bg-teal-500",
};

/**
 * The cards *Archive done as release…* takes (as the server does, tasks::marks::release): in the Done column, not
 * archived, with the milestone released (`milestoneId`; undefined: a new one) or none (a milestone the board no longer
 * has counts as none). `others`: the Done cards of another milestone, which stay.
 */
export function releasedCards(board: Pick<Board, "columns" | "cards" | "milestones">, milestoneId: string | undefined): { cards: BoardCard[]; others: number } {
  const done = new Set(board.columns.filter((c) => c.role === "done").map((c) => c.id));
  const known = new Set((board.milestones ?? []).map((m) => m.id));
  const inDone = board.cards.filter((c) => !c.archived && done.has(c.column));
  const cards = inDone.filter((c) => !c.milestone || c.milestone === milestoneId || !known.has(c.milestone));
  return { cards, others: inDone.length - cards.length };
}

export function chipClass(color: string): string {
  return CHIP[(LABEL_COLORS as string[]).includes(color) ? (color as LabelColor) : "gray"];
}

export function swatchClass(color: string): string {
  return SWATCH[(LABEL_COLORS as string[]).includes(color) ? (color as LabelColor) : "gray"];
}

/** The labels of a card the board defines, in the board's order. */
export function labelsOf(task: Pick<Task, "labels">, labels: BoardLabel[] | undefined): BoardLabel[] {
  const ids = new Set(task.labels ?? []);
  return (labels ?? []).filter((l) => ids.has(l.id));
}

export function milestoneOf(task: Pick<Task, "milestone">, milestones: BoardMilestone[] | undefined): BoardMilestone | undefined {
  return task.milestone ? milestones?.find((m) => m.id === task.milestone) : undefined;
}

/** What the board's filter shows: cards with every label of `labels`, and of `milestone` ("none": without one, "open": of any open one). */
export interface MarksFilter {
  labels: string[];
  milestone: string | null;
}

export const NO_FILTER: MarksFilter = { labels: [], milestone: null };

export function matchesFilter(card: Pick<Task, "labels" | "milestone">, f: MarksFilter, milestones: BoardMilestone[] | undefined): boolean {
  const has = new Set(card.labels ?? []);
  if (!f.labels.every((l) => has.has(l))) return false;
  if (!f.milestone) return true;
  const m = milestoneOf(card, milestones);
  if (f.milestone === "none") return !m;
  if (f.milestone === "open") return m?.state === "open";
  return m?.id === f.milestone;
}

/** Milestones newest first: open ones by date (undated last), then released ones, latest first. */
export function sortedMilestones(milestones: BoardMilestone[] | undefined): BoardMilestone[] {
  const byDate = (a: BoardMilestone, b: BoardMilestone, desc: boolean) => {
    if (!a.date && !b.date) return 0;
    if (!a.date) return 1;
    if (!b.date) return -1;
    return desc ? b.date.localeCompare(a.date) : a.date.localeCompare(b.date);
  };
  const open = (milestones ?? []).filter((m) => m.state === "open").sort((a, b) => byDate(a, b, false));
  const out = (milestones ?? []).filter((m) => m.state !== "open").sort((a, b) => byDate(a, b, true));
  return [...open, ...out];
}

/** Archived cards grouped by milestone: released and open ones newest first, then those without one. */
export function archivedGroups(cards: BoardCard[], milestones: BoardMilestone[] | undefined): { milestone: BoardMilestone | null; cards: BoardCard[] }[] {
  const groups = new Map<string, BoardCard[]>();
  const loose: BoardCard[] = [];
  for (const c of cards) {
    const m = milestoneOf(c, milestones);
    if (m) groups.set(m.id, [...(groups.get(m.id) ?? []), c]);
    else loose.push(c);
  }
  const ordered = [...sortedMilestones(milestones).filter((m) => m.state !== "open"), ...sortedMilestones(milestones).filter((m) => m.state === "open")];
  const out: { milestone: BoardMilestone | null; cards: BoardCard[] }[] = ordered.filter((m) => groups.has(m.id)).map((m) => ({ milestone: m, cards: groups.get(m.id) ?? [] }));
  if (loose.length > 0) out.push({ milestone: null, cards: loose });
  return out;
}

/** A piece of text with card references (#12) found in it. */
export type RefPart = { text: string; number?: undefined } | { text: string; number: number };

/**
 * Text split at card references: `#12` standing on its own (not part of a
 * word, a link's #fragment or an HTML entity such as `&#39;`).
 */
export function cardRefParts(text: string): RefPart[] {
  const out: RefPart[] = [];
  const re = /(^|[^\p{L}\p{N}_&#/])#(\d{1,9})(?![\p{L}\p{N}_])/gu;
  let at = 0;
  for (let m = re.exec(text); m; m = re.exec(text)) {
    const start = m.index + m[1].length;
    if (start > at) out.push({ text: text.slice(at, start) });
    out.push({ text: `#${m[2]}`, number: Number(m[2]) });
    at = start + 1 + m[2].length;
  }
  if (at < text.length) out.push({ text: text.slice(at) });
  return out;
}

/** The numbers a text refers to (each once, in order). */
export function cardRefs(text: string): number[] {
  const seen: number[] = [];
  for (const p of cardRefParts(text)) if (p.number !== undefined && !seen.includes(p.number)) seen.push(p.number);
  return seen;
}

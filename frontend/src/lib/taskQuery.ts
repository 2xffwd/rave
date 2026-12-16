/**
 * The search over one list or board, in the page: the same words and
 * operators as the search over all lists (backend tasks::marks::Query):
 * words in the title or notes (all of them, any case), `#12` (a card number,
 * or a GitHub #12 named in the title or notes),
 * `label:name` and `milestone:name` (`none`, or `open` for any open one);
 * a name with spaces in quotes.
 */

import type { BoardLabel, BoardMilestone, Task } from "@/types/task";

export interface TaskQuery {
  words: string[];
  labels: string[];
  milestone: string | null;
  number: number | null;
}

/** Tokens: up to the next space outside quotes. */
function tokens(q: string): string[] {
  const out: string[] = [];
  let cur = "";
  let quoted = false;
  for (const c of q.trim()) {
    if (c === '"') quoted = !quoted;
    if (/\s/.test(c) && !quoted) {
      if (cur) out.push(cur);
      cur = "";
    } else {
      cur += c;
    }
  }
  if (cur) out.push(cur);
  return out;
}

const unquote = (v: string) => v.trim().replace(/^"+|"+$/g, "").trim();

export function parseTaskQuery(q: string): TaskQuery {
  const out: TaskQuery = { words: [], labels: [], milestone: null, number: null };
  for (const token of tokens(q)) {
    const lower = token.toLowerCase();
    if (lower.startsWith("label:") && unquote(token.slice(6))) {
      out.labels.push(unquote(token.slice(6)));
    } else if (lower.startsWith("milestone:") && unquote(token.slice(10))) {
      out.milestone = unquote(token.slice(10));
    } else if (/^#[1-9]\d*$/.test(token)) {
      out.number = Number(token.slice(1));
    } else {
      out.words.push(lower);
    }
  }
  return out;
}

/** Whether the query needs the board's labels and milestones (to match names). */
export function needsMarks(q: TaskQuery): boolean {
  return q.labels.length > 0 || q.milestone !== null;
}

export function isEmptyQuery(q: TaskQuery): boolean {
  return q.words.length === 0 && !needsMarks(q) && q.number === null;
}

const byIdOrName = <T extends { id: string; name: string }>(xs: T[] | undefined, want: string): T | undefined =>
  xs?.find((x) => x.id === want) ?? xs?.find((x) => x.name.toLowerCase() === want.toLowerCase());

/** Whether a task matches the query, by its board's labels and milestones (when it has them). */
export function matchesTaskQuery(
  task: Pick<Task, "title" | "notes" | "number" | "labels" | "milestone">,
  q: TaskQuery,
  marks?: { labels?: BoardLabel[]; milestones?: BoardMilestone[] },
): boolean {
  const text = `${task.title}\n${task.notes}`.toLowerCase();
  // `#12`: the card's own number, or a GitHub issue or pull request #12 the card names
  // (synced cards carry it in the title or notes, and their board number differs).
  if (q.number !== null && task.number !== q.number && !new RegExp(`#${q.number}(?!\\d)`).test(text)) return false;
  if (!q.words.every((w) => text.includes(w))) return false;
  for (const want of q.labels) {
    const label = byIdOrName(marks?.labels, want);
    if (!label || !(task.labels ?? []).includes(label.id)) return false;
  }
  if (q.milestone !== null) {
    const ms = marks?.milestones;
    const found = byIdOrName(ms, q.milestone);
    const own = task.milestone ? ms?.find((m) => m.id === task.milestone) : undefined;
    if (found) return task.milestone === found.id;
    if (q.milestone.toLowerCase() === "none") return !own;
    if (q.milestone.toLowerCase() === "open") return own?.state === "open";
    return false;
  }
  return true;
}

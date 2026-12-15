import type { Board, BoardCard, BoardColumn } from "@/types/task";

/** A card moved: to `column`, right after `after` or before `before` (neither: the bottom). */
export interface CardMove {
  id: string;
  column: string;
  after: string | null;
  before: string | null;
}

/** The cards shown in each column, in board order (archived ones left out). */
export function cardsByColumn(board: Board): Map<string, BoardCard[]> {
  const out = new Map<string, BoardCard[]>(board.columns.map((c) => [c.id, []]));
  for (const card of board.cards) {
    if (!card.archived) out.get(card.column)?.push(card);
  }
  return out;
}

/**
 * Where a card dropped at `index` of a column goes, by its neighbours there
 * (the column as shown, with the card itself left out).
 */
export function spotAt(column: BoardCard[], movedId: string, index: number): { after: string | null; before: string | null } {
  const rest = column.filter((c) => c.id !== movedId);
  const at = Math.max(0, Math.min(index, rest.length));
  return { after: at > 0 ? rest[at - 1].id : null, before: at < rest.length ? rest[at].id : null };
}

/** The board with a move made, as the server will make it (shown before it answers). */
export function moveLocally(board: Board, m: CardMove): Board {
  const card = board.cards.find((c) => c.id === m.id);
  if (!card) return board;
  const rest = board.cards.filter((c) => c.id !== m.id);
  const moved: BoardCard = { ...card, column: m.column, archived: false };
  const col = board.columns.find((c) => c.id === m.column);
  if (col?.role === "done" || col?.role === "cancelled") moved.completed = true;
  else if (col && card.completed) moved.completed = false;
  let at = -1;
  if (m.after) {
    const i = rest.findIndex((c) => c.id === m.after);
    if (i >= 0) at = i + 1;
  }
  if (at < 0 && m.before) at = rest.findIndex((c) => c.id === m.before);
  if (at < 0) {
    // The bottom of the column: after its last card, or where the column starts.
    const order = new Map(board.columns.map((c, i) => [c.id, i]));
    const target = order.get(m.column) ?? 0;
    at = rest.findIndex((c) => (order.get(c.column) ?? 0) > target);
    if (at < 0) at = rest.length;
  }
  return { ...board, cards: [...rest.slice(0, at), moved, ...rest.slice(at)] };
}

/**
 * The boxes of the Markdown checklist items in notes ("- [ ]" / "- [x]", not
 * in code blocks), in order: where the box's mark is in the text (the space
 * or x between the brackets) and whether it is ticked.
 */
export function checklistBoxes(notes: string): { at: number; checked: boolean }[] {
  const out: { at: number; checked: boolean }[] = [];
  let fence: string | null = null;
  let start = 0;
  for (const raw of notes.split("\n")) {
    const line = raw.endsWith("\r") ? raw.slice(0, -1) : raw;
    const lineStart = start;
    start += raw.length + 1;
    const f = /^\s{0,3}(`{3,}|~{3,})/.exec(line);
    if (f && (fence === null || (f[1][0] === fence[0] && f[1].length >= fence.length))) {
      fence = fence === null ? f[1] : null;
      continue;
    }
    if (fence !== null) continue;
    const m = /^(\s*(?:[-*+]|\d+[.)])\s+\[)( |x|X)\](?:\s|$)/.exec(line);
    if (m) out.push({ at: lineStart + m[1].length, checked: m[2] !== " " });
  }
  return out;
}

/** Markdown checklist items in a card's notes ("- [ ]" / "- [x]", not in code blocks): done and total, or null. */
export function checklist(notes: string): { done: number; total: number } | null {
  const boxes = checklistBoxes(notes);
  return boxes.length > 0 ? { done: boxes.filter((b) => b.checked).length, total: boxes.length } : null;
}

/**
 * The start of a card's notes as plain text, for the card: Markdown marks
 * taken off, checklist items and code blocks left out (the checklist has its
 * own count). Empty when there is nothing else.
 */
export function notesExcerpt(notes: string | null | undefined, max = 240): string {
  return notesExcerptParts(notes, max).map((p) => p.text).join("");
}

/** Links that notes may hold: web pages and mail addresses (notes can come from other people). */
export function isSafeHref(href: string | null | undefined): boolean {
  return !!href && /^(https?:\/\/|mailto:)/i.test(href.trim());
}

/** A piece of a card's excerpt: text, or a link's text with its address. */
export type ExcerptPart = { text: string; href?: string };

/** {@link notesExcerpt} in pieces, links kept as links (Markdown `[text](url)` and `<url>`). */
export function notesExcerptParts(notes: string | null | undefined, max = 240): ExcerptPart[] {
  if (!notes) return [];
  const parts: ExcerptPart[] = [];
  let length = 0;
  let fence = false;
  const push = (part: ExcerptPart) => {
    if (length >= max) return;
    const room = max - length;
    const text = part.text.length > room ? `${part.text.slice(0, Math.max(0, room - 1)).trimEnd()}…` : part.text;
    length += part.text.length;
    if (part.href) parts.push({ text, href: part.href });
    else if (parts.length && !parts[parts.length - 1].href) parts[parts.length - 1].text += text;
    else parts.push({ text });
  };
  for (const raw of notes.split(/\r?\n/)) {
    if (/^\s{0,3}(`{3,}|~{3,})/.test(raw)) {
      fence = !fence;
      continue;
    }
    if (fence || /^\s*(?:[-*+]|\d+[.)])\s+\[( |x|X)\]/.test(raw)) continue;
    const line = raw
      .replace(/^\s{0,3}(?:#{1,6}\s+|>\s?|(?:[-*+]|\d+[.)])\s+)/, "")
      .replace(/(\*\*|__|\*|_|~~|`)(?=\S)([^]*?\S)\1/g, "$2")
      .trim();
    if (!line) continue;
    if (length > 0) push({ text: " " });
    const link = /(!?)\[([^\]]*)\]\(([^)\s]*)[^)]*\)|<(https?:\/\/[^>\s]+)>/g;
    let at = 0;
    for (let m = link.exec(line); m; m = link.exec(line)) {
      if (m.index > at) push({ text: line.slice(at, m.index) });
      const href = m[4] ?? m[3];
      const text = m[4] ?? m[2];
      // Images and unsafe addresses stay text.
      push(!m[1] && isSafeHref(href) ? { text: text || href, href } : { text });
      at = m.index + m[0].length;
    }
    if (at < line.length) push({ text: line.slice(at) });
    if (length >= max) break;
  }
  return parts;
}

/** The message key of a role's default column name. */
export const ROLE_KEYS = { todo: "todo", in_progress: "inProgress", done: "done", cancelled: "cancelled" } as const;

/** Columns a card can be moved to by keyboard: the one before or after `column`. */
export function neighbourColumn(columns: BoardColumn[], column: string, step: -1 | 1): BoardColumn | null {
  const i = columns.findIndex((c) => c.id === column);
  if (i < 0) return null;
  return columns[i + step] ?? null;
}

/** Least sideways travel (px) that counts as a swipe between columns. */
export const SWIPE_MIN_PX = 60;

/**
 * The column a sideways swipe on a phone goes to: left → the next, right →
 * the previous; null when the move was too short, mostly vertical (a scroll)
 * or there is no column that way.
 */
export function swipeColumn(columns: { id: string }[], current: string, dx: number, dy: number): string | null {
  if (Math.abs(dx) < SWIPE_MIN_PX || Math.abs(dx) < Math.abs(dy) * 1.5) return null;
  const i = columns.findIndex((c) => c.id === current);
  if (i < 0) return null;
  return columns[dx < 0 ? i + 1 : i - 1]?.id ?? null;
}

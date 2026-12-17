/**
 * The jump box's matching (Notes, Ctrl/⌘+J): the notes' titles as the
 * server lists them (`GET /api/notebook/titles`, newest change first),
 * filtered and ranked in the browser so each key shows its result at once.
 */
import { fold } from "@/lib/globalSearch";
import type { NotebookTitle } from "@/types/generated/NotebookTitle";

/** How deep a path is followed up (a loop in the parents stops it too). */
const MAX_DEPTH = 64;

/** A note found: the note, where it is (its parents' titles from the top) and how well it matched. */
export interface JumpMatch {
  note: NotebookTitle;
  path: string[];
  /** Lower is better: 0 the title itself, 1 its start, 2 a word's start, 3 inside, 4 letters in order. */
  rank: number;
}

/**
 * Each note's path: the titles of the notes above its first place, from the
 * top (empty at the top). A clone shows the path of its first place, as the
 * list has one row per note.
 */
export function jumpPaths(titles: readonly NotebookTitle[]): Map<string, string[]> {
  const byId = new Map(titles.map((n) => [n.id, n]));
  const out = new Map<string, string[]>();
  for (const n of titles) {
    const path: string[] = [];
    const seen = new Set([n.id]);
    let up = n.parent_id;
    while (up && !seen.has(up) && path.length < MAX_DEPTH) {
      seen.add(up);
      const p = byId.get(up);
      if (!p) break;
      path.unshift(p.title);
      up = p.parent_id;
    }
    out.set(n.id, path);
  }
  return out;
}

/** Whether the letters of `q` are in `s` in this order (a fuzzy match: "mtg" finds "Meeting"). */
function inOrder(s: string, q: string): boolean {
  let i = 0;
  for (const c of s) {
    if (c === q[i]) i++;
    if (i === q.length) return true;
  }
  return false;
}

/** How well a title matches the query (folded both), or null when it does not. */
function rankOf(title: string, q: string): number | null {
  if (title === q) return 0;
  if (title.startsWith(q)) return 1;
  const words = title.split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  const terms = q.split(/\s+/).filter(Boolean);
  if (terms.every((term) => words.some((w) => w.startsWith(term)))) return 2;
  if (title.includes(q)) return 3;
  if (q.length >= 2 && inOrder(title.replace(/\s+/g, ""), q.replace(/\s+/g, ""))) return 4;
  return null;
}

/**
 * The notes a query finds, best first and, as good, the newest change first
 * (the order the server lists them in). An empty query: the newest notes.
 */
export function jumpMatches(titles: readonly NotebookTitle[], query: string, limit = 50, paths = jumpPaths(titles)): JumpMatch[] {
  const q = fold(query.trim());
  const found: JumpMatch[] = [];
  for (const note of titles) {
    const rank = q ? rankOf(fold(note.title), q) : 0;
    if (rank === null) continue;
    found.push({ note, path: paths.get(note.id) ?? [], rank });
  }
  // A stable sort: the server's order (newest first) holds within a rank.
  found.sort((a, b) => a.rank - b.rank);
  return found.slice(0, limit);
}

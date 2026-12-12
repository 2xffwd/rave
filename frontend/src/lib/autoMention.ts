/**
 * Plain `@Name` text → real mentions on send: a name typed or pasted
 * without the @ list becomes the same mention picking it would have made
 * (the text `@Full Name`, a matrix.to pill and the user in `m.mentions`),
 * when it names exactly one member of the room.
 *
 * Rules, at each `@` that starts a word (start of the text, after a space or
 * an opening bracket, quote or mark; not `anna@example.com`), outside code
 * spans and blocks, web and mail addresses and mentions already picked:
 * 1. A full Matrix ID (`@anna:example.com`): that member, if they are in the room.
 * 2. A whole display name, however written (case, accents), longest first
 *    and followed by no further letter or digit: "@Anna Berg" over "@Anna".
 * 3. Else one word: a member whose name's first word, or whose Matrix ID's
 *    local part, is that word ("@anna" for "Anna Berg" or `@anna:example.com`).
 * Two or more members that fit (or the user themself among them) leave the
 * text as it is; so does no match. The user and bridge bots are never
 * mentioned (the server's member list leaves them out; the user's own names
 * still count as candidates, so "@Anna" stays text for Anna herself).
 *
 * Doubt leaves the text too:
 * - a one-word whole name that is also another member's first word ("@Bob"
 *   with Bob and Bob Lind in the room);
 * - a whole name followed by a word that could go on to another member's
 *   name ("@Bob Lindqvist" with Bob and Bob Lind);
 * - a whole name that matched only through folding (styled or look-alike
 *   letters) while another member matches as written;
 * - a whole name must end at a space, punctuation or the end of the text;
 * - `@all`, `@here`, `@room` and the like are never a member;
 * - in a room whose member list is cut short (`truncated`), only whole
 *   names and Matrix IDs count, never a first word: someone not loaded may
 *   share it.
 */
import type { ChatMember } from "@/types/chat";
import type { Mention } from "./chatFormat";
import { foldName } from "./chat";

/** The user's own Matrix IDs and names (they count as candidates, never as mentions). */
export interface OwnIdentity {
  ids: string[];
  names: string[];
}

/** A character that may come right before a mention's `@`. */
const BEFORE = /[\s([{<>"'*_~‘“«—-]/u;
/** What may follow a whole name: a space, punctuation or a symbol (else the end). */
const BOUNDARY = /[\s\p{P}\p{S}]/u;
/** Words that address the whole room in chat apps: never a member. */
const ROOM_WORDS = new Set(["all", "here", "room", "everyone", "channel", "everybody", "alla"]);
const MXID = /^@[a-z0-9._=\-/+]+:[a-z0-9.-]+(?::\d+)?/i;
const WORD = /^[\p{L}\p{N}][\p{L}\p{N}._'-]*/u;
/** Web and mail addresses: nothing in them is a mention. */
const ADDRESS = /(?:\b[a-z][a-z0-9+.-]*:\/\/|\bwww\.|\bmailto:)[^\s<>"]+/gi;
const MAX_TOKENS = 20;

type Range = [number, number];

/** Where nothing becomes a mention: code (blocks and spans) and addresses. */
function protectedRanges(text: string): Range[] {
  const out: Range[] = [];
  // Fenced blocks: a ``` line up to the closing one (or the end).
  const lines = text.split("\n");
  let at = 0;
  let open: number | null = null;
  for (const line of lines) {
    if (open === null && line.trimStart().startsWith("```")) {
      const rest = line.trimStart().slice(3);
      if (rest.length >= 3 && rest.endsWith("```")) out.push([at, at + line.length]);
      else open = at;
    } else if (open !== null && line.trimEnd().endsWith("```")) {
      out.push([open, at + line.length]);
      open = null;
    }
    at += line.length + 1;
  }
  if (open !== null) out.push([open, text.length]);
  for (const m of text.matchAll(/`[^`\n]+`/g)) out.push([m.index, m.index + m[0].length]);
  for (const m of text.matchAll(ADDRESS)) out.push([m.index, m.index + m[0].length]);
  return out;
}

const inside = (ranges: Range[], i: number) => ranges.some(([a, b]) => i >= a && i < b);

/** The `@`s that could start a mention: their index and the word after them. */
export function mentionTokens(text: string, picked: Mention[] = []): { start: number; word: string }[] {
  const ranges = protectedRanges(text);
  for (const m of picked) {
    const token = `@${m.name}`;
    for (let i = text.indexOf(token); i !== -1; i = text.indexOf(token, i + 1)) ranges.push([i, i + token.length]);
  }
  const out: { start: number; word: string }[] = [];
  for (let i = text.indexOf("@"); i !== -1 && out.length < MAX_TOKENS; i = text.indexOf("@", i + 1)) {
    if (i > 0 && !BEFORE.test(text[i - 1])) continue;
    if (inside(ranges, i)) continue;
    const word = WORD.exec(text.slice(i + 1))?.[0].replace(/[.'-]+$/, "");
    if (word) out.push({ start: i, word });
  }
  return out;
}

const localpart = (userId: string) => userId.replace(/^@/, "").split(":")[0];
const firstWord = (name: string) => name.trim().split(/\s+/)[0] ?? "";
/** Case and accents only: what a match "as written" compares (no compatibility forms or look-alikes). */
const plain = (s: string) => s.normalize("NFD").toLowerCase().replace(/\p{M}/gu, "");

interface Candidate {
  userId: string | null;
  name: string;
  own: boolean;
}

/**
 * The text with typed `@Name`s that name one member rewritten as picking
 * would write them, and the mentions to send: the picked ones and the new.
 */
export function autoMention(
  text: string,
  picked: Mention[],
  members: ChatMember[],
  own: OwnIdentity = { ids: [], names: [] },
  opts: { truncated?: boolean } = {},
): { text: string; mentions: Mention[] } {
  const ownIds = new Set(own.ids.map((id) => id.toLowerCase()));
  const people: Candidate[] = [];
  const seen = new Set<string>();
  for (const m of members) {
    if (seen.has(m.user_id) || ownIds.has(m.user_id.toLowerCase())) continue;
    seen.add(m.user_id);
    people.push({ userId: m.user_id, name: (m.name || "").trim() || localpart(m.user_id), own: false });
  }
  const all: Candidate[] = [...people, ...own.names.filter((n) => n.trim()).map((name) => ({ userId: null, name: name.trim(), own: true }))];

  /** One member, or null when none or several (or the user) fit. */
  const only = (fits: Candidate[]): Candidate | null => {
    const ids = new Set(fits.map((c) => (c.own ? "" : c.userId)));
    if (ids.size !== 1 || ids.has("")) return null;
    return fits[0];
  };

  const mentions = [...picked];
  const edits: { start: number; end: number; who: Candidate }[] = [];
  for (const { start, word } of mentionTokens(text, picked)) {
    const after = text.slice(start);
    let who: Candidate | null = null;
    let end = start;
    const id = MXID.exec(after)?.[0].replace(/\.+$/, "");
    if (id) {
      const lower = id.toLowerCase();
      who = people.find((c) => c.userId?.toLowerCase() === lower) ?? null;
      end = start + id.length;
    } else if (ROOM_WORDS.has(foldName(word))) {
      continue;
    } else {
      const byWord = (c: Candidate, f: (s: string) => string) =>
        f(firstWord(c.name)) === f(word) || (c.userId !== null && f(localpart(c.userId)) === f(word));
      /** Whether the word after `name` (typed up to `at`) could go on to `c`'s name. */
      const goesOn = (c: Candidate, name: string, at: number) => {
        const nextWord = /^[ \t]([\p{L}\p{N}][\p{L}\p{N}._'-]*)/u.exec(text.slice(at))?.[1];
        if (!nextWord) return false;
        const head = `${foldName(name)} `;
        const full = foldName(c.name);
        if (!full.startsWith(head)) return false;
        const rest = full.slice(head.length).split(/\s+/)[0] ?? "";
        const typedNext = foldName(nextWord);
        return rest !== "" && (typedNext.startsWith(rest) || rest.startsWith(typedNext));
      };
      // A whole name, the longest that fits.
      let best = 0;
      let fits: Candidate[] = [];
      let folded = false;
      for (const c of all) {
        const n = c.name.length;
        if (n < best || n === 0) continue;
        const typed = text.slice(start + 1, start + 1 + n);
        if (typed.length !== n || foldName(typed) !== foldName(c.name)) continue;
        const next = text[start + 1 + n];
        if (next !== undefined && !BOUNDARY.test(next)) continue;
        if (n > best) {
          best = n;
          fits = [];
          folded = false;
        }
        fits.push(c);
        if (plain(typed) !== plain(c.name)) folded = true;
      }
      if (fits.length > 0) {
        who = only(fits);
        end = start + 1 + best;
        const name = text.slice(start + 1, end);
        const others = (c: Candidate) => !fits.some((f) => f.userId === c.userId && f.own === c.own);
        // A one-word name that is also someone else's first word.
        if (who && !/\s/.test(name.trim()) && all.some((c) => others(c) && byWord(c, foldName))) who = null;
        // The next word may go on to a longer name of someone else.
        if (who && all.some((c) => others(c) && goesOn(c, name, end))) who = null;
        // Matched only through folding while someone else matches as written.
        if (who && folded && all.some((c) => others(c) && (byWord(c, plain) || plain(name).startsWith(plain(c.name))))) who = null;
      } else if (!opts.truncated) {
        who = only(all.filter((c) => byWord(c, foldName)));
        end = start + 1 + word.length;
        // "@Zoe Par…" that is not quite her whole name: the user meant
        // more than the first word; leave it.
        if (who && goesOn(who, word, end)) who = null;
      }
    }
    if (who?.userId) edits.push({ start, end, who });
  }

  // Edits never overlap: a later one inside an earlier one is dropped.
  const kept: typeof edits = [];
  for (const e of edits) if (kept.length === 0 || e.start >= kept[kept.length - 1].end) kept.push(e);
  edits.length = 0;
  edits.push(...kept);

  for (const { who } of edits) {
    if (!mentions.some((m) => m.userId === who.userId)) mentions.push({ userId: who.userId as string, name: who.name });
  }
  let out = text;
  // From the end, so earlier positions stay put.
  for (const e of [...edits].reverse()) out = `${out.slice(0, e.start)}@${e.who.name}${out.slice(e.end)}`;
  return { text: out, mentions };
}

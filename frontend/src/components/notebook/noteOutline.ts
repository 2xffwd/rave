/**
 * The open note's outline (its headings H1–H4) for the details panel: the
 * editor works it out as the text changes (a moment after typing rests) and
 * hands it over here with a way to go to a heading; the panel shows it.
 * By note id, as several notes stay open behind the tabs.
 */
import { create } from "zustand";
import type { Node as PMNode } from "@tiptap/pm/model";

export interface OutlineHeading {
  level: number;
  text: string;
}

/** The deepest heading level the outline shows. */
export const OUTLINE_DEPTH = 4;

/** The headings of the formatted editor's document, from the top, each with its position. */
export function outlineFromDoc(doc: PMNode): (OutlineHeading & { pos: number })[] {
  const out: (OutlineHeading & { pos: number })[] = [];
  doc.descendants((node, pos) => {
    if (node.type.name === "heading") {
      const level = Number(node.attrs.level);
      const text = node.textContent.trim();
      if (level <= OUTLINE_DEPTH && text) out.push({ level, text, pos });
      return false;
    }
    return !node.isTextblock;
  });
  return out;
}

/** Inline Markdown as the text it shows (roughly: links' text, no emphasis marks or escapes). */
function plainInline(s: string): string {
  return s
    .replace(/!?\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/\[\[([^[\]|]+)(?:\|([^[\]]+))?\]\]/g, (_m, name: string, label?: string) => label ?? name)
    .replace(/(\*\*|__|~~|`)/g, "")
    .replace(/(^|[^\w\\])[*_](?=\S)|(?<=\S)[*_](?=$|[^\w])/g, "$1")
    .replace(/\\([\\`*_{}[\]()#+\-.!|~<>])/g, "$1")
    .trim();
}

/**
 * The ATX headings (`# Title`) of a note's Markdown, H1–H4, not those in a
 * fenced code block. Each heading's line number (from 0) comes along, for
 * the Markdown text view.
 */
export function outlineFromMarkdown(md: string): (OutlineHeading & { line: number })[] {
  const out: (OutlineHeading & { line: number })[] = [];
  let fence: string | null = null;
  md.split("\n").forEach((raw, line) => {
    const f = /^ {0,3}(`{3,}|~{3,})/.exec(raw);
    if (f) {
      if (fence === null) fence = f[1];
      else if (f[1][0] === fence[0] && f[1].length >= fence.length && raw.trim() === f[1]) fence = null;
      return;
    }
    if (fence !== null) return;
    const m = /^ {0,3}(#{1,6})(?:[ \t]+(.*?))?(?:[ \t]+#+)?[ \t]*$/.exec(raw);
    if (!m || m[1].length > OUTLINE_DEPTH) return;
    const text = plainInline(m[2] ?? "");
    if (text) out.push({ level: m[1].length, text, line });
  });
  return out;
}

interface NoteOutline {
  headings: OutlineHeading[];
  /** Scroll the note to its n-th heading (as listed). */
  goTo: (index: number) => void;
}

interface NoteOutlineStore {
  byNote: Record<string, NoteOutline>;
  set: (id: string, outline: NoteOutline | null) => void;
}

const sameHeadings = (a: OutlineHeading[], b: OutlineHeading[]) =>
  a.length === b.length && a.every((h, i) => h.level === b[i].level && h.text === b[i].text);

export const useNoteOutlineStore = create<NoteOutlineStore>((set) => ({
  byNote: {},
  set: (id, outline) =>
    set((s) => {
      const old = s.byNote[id];
      if (!outline) {
        if (!old) return s;
        const rest = { ...s.byNote };
        delete rest[id];
        return { byNote: rest };
      }
      // The same headings (and the editor's goTo is stable): nothing for the panel to show anew.
      if (old && old.goTo === outline.goTo && sameHeadings(old.headings, outline.headings)) return s;
      return { byNote: { ...s.byNote, [id]: outline } };
    }),
}));

/** The outline of this note, as its editor last handed it over (null while it has none). */
export function useNoteOutline(id: string): NoteOutline | null {
  return useNoteOutlineStore((s) => s.byNote[id] ?? null);
}

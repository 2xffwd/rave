/**
 * A note's Markdown in the formatted editor (RichTextEditor in its notes
 * form) and back. The editor holds what Markdown has, less tables and raw
 * HTML; a note with those (an import from Trilium with coloured text or
 * merged cells) is edited as its Markdown text instead, so saving it never
 * drops what the editor could not show (`canEditFormatted`).
 *
 * Pictures are `![alt](attachment:<id>)` in the text and the attachment's
 * address in the editor; links to notes stay `note:<id>`.
 */
import { generateHTML, getSchema, type AnyExtension, type JSONContent } from "@tiptap/react";
import StarterKit from "@tiptap/starter-kit";
import HardBreak from "@tiptap/extension-hard-break";
import Link from "@tiptap/extension-link";
import Image from "@tiptap/extension-image";
import { TaskItem, TaskList } from "@tiptap/extension-list";
import { MarkdownManager } from "@tiptap/markdown";
import type { Schema } from "@tiptap/pm/model";
import { Marked, type Token, type marked } from "marked";
import { attachmentIdOfUrl, attachmentUrl, noteVisibleText, safeNoteHref } from "@/lib/notebook";

/** Link addresses the editor keeps (the same as a note shows). */
export function isAllowedNoteUri(url: string): boolean {
  return safeNoteHref(url) !== null;
}

/** What the notes editor holds besides RichTextEditor's own (headings are switched on there). */
export function noteEditorExtensions(): AnyExtension[] {
  return [TaskList, TaskItem.configure({ nested: true })];
}

/**
 * A line break as `\` at the line's end, not two spaces: two breaks in a row
 * (an empty line inside a paragraph, as Trilium's notes have) would make a
 * line of only spaces, which ends the paragraph when read back.
 */
const NoteHardBreak = HardBreak.extend({ renderMarkdown: () => "\\\n" });

/** The schema the Markdown is read into: the same nodes and marks as the editor's. */
function managerExtensions(): AnyExtension[] {
  return [
    StarterKit.configure({ heading: { levels: [1, 2, 3, 4, 5, 6] }, link: false, underline: false, hardBreak: false }),
    NoteHardBreak,
    Link.configure({ openOnClick: false, autolink: false, isAllowedUri: (url) => isAllowedNoteUri(url) }),
    Image.configure({ inline: true }),
    ...noteEditorExtensions(),
  ];
}

interface ManagerInternals {
  encodeTextForMarkdown: (text: string, node: JSONContent, parentNode?: JSONContent) => string;
}

interface Setup {
  manager: MarkdownManager;
  schema: Schema;
  extensions: AnyExtension[];
  /** Text written as it is (no escaping), while set. */
  plain: boolean;
}

let state: Setup | null = null;

function setup(): Setup {
  if (state) return state;
  const extensions = managerExtensions();
  const md = new Marked({ gfm: true }) as unknown as typeof marked;
  const manager = new MarkdownManager({ marked: md, extensions });
  const s: Setup = { manager, schema: getSchema(extensions), extensions, plain: false };
  const inner = manager as unknown as ManagerInternals;
  const encode = inner.encodeTextForMarkdown.bind(manager);
  inner.encodeTextForMarkdown = (text, node, parent) => (s.plain ? text : encode(text, node, parent));
  state = s;
  return s;
}

/** Each image's `src` and each link's `href` through `map` (null: dropped). */
function mapUrls(node: JSONContent, img: (src: string) => string | null, link: (href: string) => string | null): JSONContent {
  const out: JSONContent = { ...node };
  if (node.type === "image" && node.attrs) out.attrs = { ...node.attrs, src: img(String(node.attrs.src ?? "")) };
  if (node.marks) {
    const marks = node.marks.flatMap((m) => {
      if (m.type !== "link") return [m];
      const href = link(String(m.attrs?.href ?? ""));
      return href ? [{ ...m, attrs: { ...m.attrs, href } }] : [];
    });
    if (marks.length) out.marks = marks;
    else delete out.marks;
  }
  if (node.content) out.content = node.content.map((c) => mapUrls(c, img, link));
  return out;
}

/** A note's Markdown as editor content (pictures by their address). */
export function noteToDoc(markdown: string): JSONContent {
  const s = setup();
  const doc = s.manager.parse(markdown.replace(/\r\n?/g, "\n"));
  if (!doc.content?.length) doc.content = [{ type: "paragraph" }];
  return mapUrls(
    doc,
    (src) => (src.startsWith("attachment:") && safeNoteHref(src) ? attachmentUrl(src.slice(11)) : src),
    (href) => safeNoteHref(href),
  );
}

/** The editor's HTML of a note (what RichTextEditor is given). */
export function noteToEditorHtml(markdown: string): string {
  return generateHTML(noteToDoc(markdown), setup().extensions);
}

function trimEnd(doc: JSONContent): JSONContent {
  const content = [...(doc.content ?? [])];
  while (content.length && content[content.length - 1].type === "paragraph" && !content[content.length - 1].content?.length) content.pop();
  return { ...doc, content };
}

function sameDoc(a: JSONContent, b: JSONContent): boolean {
  const s = setup();
  try {
    return s.schema.nodeFromJSON(trimEnd(a)).eq(s.schema.nodeFromJSON(trimEnd(b)));
  } catch {
    return false;
  }
}

/** Only the nodes and attributes the Markdown keeps (the editor's picture width, for one, it does not). */
function forSchema(doc: JSONContent): JSONContent {
  const s = setup();
  const clean = (n: JSONContent): JSONContent | null => {
    if (n.type && n.type !== "text" && !s.schema.nodes[n.type]) return null;
    const out: JSONContent = { ...n };
    if (n.type && n.attrs && s.schema.nodes[n.type]) {
      const known = s.schema.nodes[n.type].spec.attrs ?? {};
      out.attrs = Object.fromEntries(Object.entries(n.attrs).filter(([k]) => k in known));
    }
    if (n.marks) out.marks = n.marks.filter((m) => !!s.schema.marks[m.type]);
    if (n.content) out.content = n.content.map(clean).filter((c): c is JSONContent => c !== null);
    return out;
  };
  return clean(doc) ?? { type: "doc", content: [] };
}

/** Line breaks at the end of a paragraph or heading dropped (one there would be a `\` shown as text). */
function dropEndBreaks(n: JSONContent): JSONContent {
  if (!n.content) return n;
  const content = n.content.map(dropEndBreaks);
  if (n.type === "paragraph" || n.type === "heading") {
    while (content.length && content[content.length - 1].type === "hardBreak") content.pop();
  }
  return { ...n, content };
}

/**
 * Editor content as a note's Markdown: pictures as `attachment:<id>`, text
 * written as it is where that reads back the same, escaped where not.
 */
export function docToNote(editorDoc: JSONContent): string {
  const s = setup();
  const doc = trimEnd(
    dropEndBreaks(
      forSchema(
        mapUrls(
          editorDoc,
          (src) => {
            const id = attachmentIdOfUrl(src);
            return id ? `attachment:${id}` : src;
          },
          (href) => href,
        ),
      ),
    ),
  );
  if (!doc.content?.length) return "";
  s.plain = true;
  let plain: string;
  try {
    plain = s.manager.serialize(doc).replace(/\s+$/, "");
  } finally {
    s.plain = false;
  }
  const back = (md: string) => noteToDoc(md);
  if (sameDoc(back(plain), noteToDoc(s.manager.serialize(doc)))) return plain;
  return s.manager.serialize(doc).replace(/\s+$/, "");
}

/** Raw HTML or a table anywhere in the Markdown (outside code). */
function hasUnheldMarkup(tokens: Token[]): boolean {
  for (const t of tokens) {
    if (t.type === "html" || t.type === "table") return true;
    const inner = (t as { tokens?: Token[] }).tokens;
    if (inner && hasUnheldMarkup(inner)) return true;
    const items = (t as { items?: Token[] }).items;
    if (items && hasUnheldMarkup(items)) return true;
  }
  return false;
}

const squash = (s: string) => s.replace(/\s+/g, "");

function docText(doc: JSONContent): string {
  let out = "";
  const walk = (n: JSONContent) => {
    if (n.type === "text") out += n.text ?? "";
    n.content?.forEach(walk);
  };
  walk(doc);
  return out;
}

/**
 * Whether the formatted editor can hold this note as it is: no raw HTML or
 * tables, all of its text read into the editor, and what the editor writes
 * back reads the same. Otherwise the note is edited as Markdown text.
 */
export function canEditFormatted(markdown: string): boolean {
  if (!markdown.trim()) return true;
  const md = new Marked({ gfm: true });
  if (hasUnheldMarkup(md.lexer(markdown))) return false;
  const doc = noteToDoc(markdown);
  if (squash(docText(doc)) !== squash(noteVisibleText(markdown))) return false;
  return sameDoc(noteToDoc(docToNote(doc)), doc);
}

/**
 * Keeps a note's text as it was until its content really changes (opening
 * a note and leaving it alone never rewrites it): `next` gives what to save
 * for the editor's content.
 */
export class NoteText {
  private original: string;
  private baseline: string;

  constructor(markdown: string) {
    this.original = markdown;
    this.baseline = docToNote(noteToDoc(markdown));
  }

  next(doc: JSONContent): string {
    const md = docToNote(doc);
    return md === this.baseline ? this.original : md;
  }
}

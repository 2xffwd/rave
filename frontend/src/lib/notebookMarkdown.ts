/**
 * A note's Markdown in the formatted editor (RichTextEditor in its notes
 * form) and back.
 *
 * Reading: the Markdown is made into the same safe HTML the note shows
 * (`notePlainHtml`), and the editor reads that HTML, so what the editor shows
 * is what the note shows: headings, lists, checklists, quotes, code, links,
 * pictures, tables (with merged and header cells), text colours and
 * highlights, underline, sub- and superscript.
 *
 * Writing (`docToNote`): Markdown where Markdown has a way to say it, and the
 * small HTML subset the server keeps (backend/src/notebook/sanitize.rs)
 * where it has none: `<span style="color:…;background-color:…">`, `<mark>`,
 * `<u>`, `<sub>`, `<sup>`, and `<table>` for tables a pipe table cannot hold
 * (merged cells, coloured cells, header cells outside the first row). Each
 * tag is written as the server keeps it, byte for byte.
 *
 * A note opens formatted only when nothing is lost (`canEditFormatted`):
 * what the editor holds shows the same as the note (text, formatting,
 * blocks, links, pictures, cells), and what it writes reads back the same.
 * Otherwise it is edited as its Markdown text.
 *
 * Pictures are `![alt](attachment:<id>)` in the text and the attachment's
 * address in the editor; links to notes stay `note:<id>`.
 */
import { generateHTML, generateJSON, getSchema, type AnyExtension, type JSONContent } from "@tiptap/react";
import StarterKit from "@tiptap/starter-kit";
import Link from "@tiptap/extension-link";
import Image from "@tiptap/extension-image";
import Underline from "@tiptap/extension-underline";
import Code from "@tiptap/extension-code";
import CodeBlock from "@tiptap/extension-code-block";
import Highlight from "@tiptap/extension-highlight";
import Subscript from "@tiptap/extension-subscript";
import Superscript from "@tiptap/extension-superscript";
import { TaskItem, TaskList } from "@tiptap/extension-list";
import { Table, TableCell, TableHeader, TableRow } from "@tiptap/extension-table";
import { BackgroundColor, Color, TextStyle } from "@tiptap/extension-text-style";
import type { Schema } from "@tiptap/pm/model";
import type { Token } from "marked";
import { attachmentIdOfUrl, notePlainHtml, notePlainTokens, safeNoteHref, sanitizeNoteHtml } from "@/lib/notebook";
import { parseColour, stripThemeColoursFromHtml } from "@/lib/themeColours";

/** Link addresses the editor keeps (the same as a note shows). */
export function isAllowedNoteUri(url: string): boolean {
  return safeNoteHref(url) !== null;
}

/** A colour value as the server keeps it in a `style` (sanitize.rs `colour_ok`), or null. */
export function keptColour(v: string | null | undefined): string | null {
  const c = (v ?? "").trim();
  if (!c || c.length > 64) return null;
  if (/^#([0-9a-f]{3,4}|[0-9a-f]{6}|[0-9a-f]{8})$/i.test(c)) return c;
  if (/^(rgba?|hsla?)\([0-9 .,%/deg]*\)$/i.test(c)) return c;
  return /^[a-z]+$/i.test(c) ? c : null;
}

/** A `style`'s colour properties, as written in it. */
function styleColours(el: HTMLElement): { color: string | null; backgroundColor: string | null } {
  let color: string | null = null;
  let backgroundColor: string | null = null;
  for (const d of (el.getAttribute("style") ?? "").split(";")) {
    const at = d.indexOf(":");
    if (at < 0) continue;
    const k = d.slice(0, at).trim().toLowerCase();
    const v = d.slice(at + 1).trim();
    if (k === "color") color = v;
    else if (k === "background-color" || k === "background") backgroundColor = v;
  }
  return { color: keptColour(color), backgroundColor: keptColour(backgroundColor) };
}

/** A table cell's colours (text and background), as `<td style>` holds them. */
const cellColours = {
  color: {
    default: null,
    parseHTML: (el: HTMLElement) => styleColours(el).color,
    renderHTML: () => ({}),
  },
  backgroundColor: {
    default: null,
    parseHTML: (el: HTMLElement) => styleColours(el).backgroundColor,
    renderHTML: () => ({}),
  },
};

/** The style a cell is shown with: its colours. */
function cellStyle(attrs: { color?: string | null; backgroundColor?: string | null }): Record<string, string> {
  const style = [attrs.color ? `color: ${attrs.color}` : "", attrs.backgroundColor ? `background-color: ${attrs.backgroundColor}` : ""]
    .filter(Boolean)
    .join("; ");
  return style ? { style } : {};
}

/** A table cell with its colours. */
export const NoteTableCell = TableCell.extend({
  addAttributes() {
    return { ...this.parent?.(), ...cellColours };
  },
  renderHTML({ node, HTMLAttributes }) {
    return ["td", { ...HTMLAttributes, ...cellStyle(node.attrs) }, 0];
  },
});

/** A header cell with its colours. */
export const NoteTableHeader = TableHeader.extend({
  addAttributes() {
    return { ...this.parent?.(), ...cellColours };
  },
  renderHTML({ node, HTMLAttributes }) {
    return ["th", { ...HTMLAttributes, ...cellStyle(node.attrs) }, 0];
  },
});

/** A text colour read as written (`#f8f8f2` stays so, not `rgb(…)`). */
const NoteColor = Color.extend({
  addGlobalAttributes() {
    return [
      {
        types: ["textStyle"],
        attributes: {
          color: {
            default: null,
            parseHTML: (el: HTMLElement) => styleColours(el).color,
            renderHTML: (a: { color?: string | null }) => (a.color ? { style: `color: ${a.color}` } : {}),
          },
        },
      },
    ];
  },
});

/** A text background read as written. */
const NoteBackgroundColor = BackgroundColor.extend({
  addGlobalAttributes() {
    return [
      {
        types: ["textStyle"],
        attributes: {
          backgroundColor: {
            default: null,
            parseHTML: (el: HTMLElement) => styleColours(el).backgroundColor,
            renderHTML: (a: { backgroundColor?: string | null }) => (a.backgroundColor ? { style: `background-color: ${a.backgroundColor}` } : {}),
          },
        },
      },
    ];
  },
});

/** A highlight (`<mark>`), its colour read as written. */
const NoteHighlight = Highlight.extend({
  addAttributes() {
    return {
      color: {
        default: null,
        parseHTML: (el: HTMLElement) => el.getAttribute("data-color") || styleColours(el).backgroundColor,
        renderHTML: (a: { color?: string | null }) => (a.color ? { "data-color": a.color, style: `background-color: ${a.color}; color: inherit` } : {}),
      },
    };
  },
}).configure({ multicolor: true });

/** Code that may be bold, a link or coloured too (`[`x`](…)`, `**`x`**`). */
const NoteCode = Code.extend({ excludes: "" });

/**
 * What the notes editor holds besides RichTextEditor's own (its StarterKit
 * without code, code blocks and underline, its link and picture):
 * `codeBlock` is the code block (the editor's has the Mermaid view).
 */
export function noteEditorExtensions(codeBlock: AnyExtension = CodeBlock): AnyExtension[] {
  return [
    TaskList,
    TaskItem.configure({ nested: true }),
    NoteCode,
    codeBlock,
    Underline,
    TextStyle,
    NoteColor,
    NoteBackgroundColor,
    NoteHighlight,
    Subscript,
    Superscript,
    Table.configure({ resizable: false }),
    TableRow,
    NoteTableHeader,
    NoteTableCell,
  ];
}

/** The schema notes are read into: the same nodes and marks as the editor's. */
function schemaExtensions(): AnyExtension[] {
  return [
    StarterKit.configure({ heading: { levels: [1, 2, 3, 4, 5, 6] }, link: false, underline: false, code: false, codeBlock: false }),
    Link.configure({ openOnClick: false, autolink: false, isAllowedUri: (url) => isAllowedNoteUri(url) }),
    Image.configure({ inline: true }),
    ...noteEditorExtensions(),
  ];
}

interface Setup {
  schema: Schema;
  extensions: AnyExtension[];
}

let state: Setup | null = null;

function setup(): Setup {
  if (state) return state;
  const extensions = schemaExtensions();
  state = { schema: getSchema(extensions), extensions };
  return state;
}

// ---------------------------------------------------------------------------
// Reading
// ---------------------------------------------------------------------------

/** A checklist item's box: an `<input type=checkbox>` first in the item (or in its first paragraph). */
function leadingBox(li: Element): Element | null {
  const first = li.firstElementChild;
  const box = first?.tagName === "INPUT" ? first : first?.tagName === "P" && first.firstElementChild?.tagName === "INPUT" ? first.firstElementChild : null;
  if (!box || box.getAttribute("type") !== "checkbox") return null;
  const before = box.previousSibling;
  if (before && (before.nodeType !== Node.TEXT_NODE || before.textContent?.trim())) return null;
  return box;
}

/** The note's HTML (as shown) made into what the editor reads: note links, checklists, code. */
function editorHtmlOf(shown: string): string {
  const doc = new DOMParser().parseFromString(shown, "text/html");
  for (const a of doc.body.querySelectorAll("a")) {
    const note = a.getAttribute("data-note-link");
    const file = a.getAttribute("data-file-link");
    const att = attachmentIdOfUrl(a.getAttribute("href"));
    if (note) a.setAttribute("href", `note:${note}`);
    else if (file) a.setAttribute("href", `files:${file}`);
    else if (att) a.setAttribute("href", `attachment:${att}`);
    a.removeAttribute("data-note-link");
    a.removeAttribute("data-file-link");
    a.removeAttribute("data-mail-link");
    a.removeAttribute("target");
    a.removeAttribute("rel");
  }
  // A list whose items all start with a box is a checklist.
  for (const ul of doc.body.querySelectorAll("ul")) {
    const items = [...ul.children];
    if (!items.length || items.some((c) => c.tagName !== "LI")) continue;
    const boxes = items.map(leadingBox);
    if (boxes.some((b) => !b)) continue;
    ul.setAttribute("data-type", "taskList");
    items.forEach((li, i) => {
      const box = boxes[i]!;
      li.setAttribute("data-type", "taskItem");
      li.setAttribute("data-checked", box.hasAttribute("checked") ? "true" : "false");
      box.remove();
    });
  }
  // A code block's last line break is the fence's, not the code's.
  for (const code of doc.body.querySelectorAll("pre > code")) {
    const last = code.lastChild;
    if (last?.nodeType === Node.TEXT_NODE && last.textContent?.endsWith("\n")) last.textContent = last.textContent.slice(0, -1);
  }
  return doc.body.innerHTML;
}

const WS = /[ \t\r\n]+/g;

type Mark = NonNullable<JSONContent["marks"]>[number];

/** A mark with only what the note keeps of it (a link's address, colours). */
function normMark(m: Mark): Mark | null {
  const a = m.attrs ?? {};
  switch (m.type) {
    case "link":
      return { type: "link", attrs: { href: a.href ?? null } };
    case "highlight":
      return { type: "highlight", attrs: { color: a.color ?? null } };
    case "textStyle":
      if (!a.color && !a.backgroundColor) return null;
      return { type: "textStyle", attrs: { color: a.color ?? null, backgroundColor: a.backgroundColor ?? null } };
    default:
      return { type: m.type };
  }
}

const isCodeText = (c: JSONContent) => !!c.marks?.some((m) => m.type === "code");

/**
 * The same content written one way: white space as HTML shows it (runs of
 * it one space, none at a line's start or end), no line break at the end of
 * a paragraph (one there shows nothing), marks with only what the note keeps
 * of them, text nodes with the same marks joined.
 */
export function normDoc(doc: JSONContent): JSONContent {
  const norm = (n: JSONContent, inCode: boolean): JSONContent => {
    let out: JSONContent = n;
    if (n.marks) {
      const marks = n.marks.map(normMark).filter((m): m is Mark => m !== null);
      out = { ...n, marks };
      if (!marks.length) delete out.marks;
    }
    if (!n.content) return out;
    const code = inCode || n.type === "codeBlock";
    let content = n.content.map((c) => norm(c, code));
    const textblock = content.some((c) => c.type === "text" || c.type === "hardBreak" || c.type === "image");
    if (textblock && !code) {
      content = content.map((c) => (c.type === "text" && !isCodeText(c) ? { ...c, text: (c.text ?? "").replace(WS, " ") } : c));
      for (let i = 0; i < content.length; i++) {
        const c = content[i];
        if (c.type !== "text" || isCodeText(c)) continue;
        const prev = content[i - 1];
        const next = content[i + 1];
        let text = c.text ?? "";
        if (!prev || prev.type === "hardBreak") text = text.replace(/^ +/, "");
        if (!next || next.type === "hardBreak") text = text.replace(/ +$/, "");
        content[i] = { ...c, text };
      }
      content = content.filter((c) => c.type !== "text" || !!c.text);
      while (content.length && content[content.length - 1].type === "hardBreak") content.pop();
    }
    const joined: JSONContent[] = [];
    for (const c of content) {
      const prev = joined[joined.length - 1];
      if (prev && prev.type === "text" && c.type === "text" && JSON.stringify(prev.marks ?? []) === JSON.stringify(c.marks ?? [])) {
        joined[joined.length - 1] = { ...prev, text: (prev.text ?? "") + (c.text ?? "") };
      } else joined.push(c);
    }
    out = { ...out, content: joined };
    if (!joined.length && n.type !== "doc") delete out.content;
    return out;
  };
  return norm(doc, false);
}

/** A note's Markdown as editor content (pictures by their address). */
export function noteToDoc(markdown: string): JSONContent {
  const s = setup();
  const html = editorHtmlOf(notePlainHtml(markdown.replace(/\r\n?/g, "\n")));
  const doc = normDoc(generateJSON(html, s.extensions));
  if (!doc.content?.length) doc.content = [{ type: "paragraph" }];
  return doc;
}

/** Editor content as the editor's HTML. */
export function docToHtml(doc: JSONContent): string {
  return generateHTML(doc, setup().extensions);
}

/** The editor's HTML of a note (what RichTextEditor is given). */
export function noteToEditorHtml(markdown: string): string {
  return docToHtml(noteToDoc(markdown));
}

/** Pasted HTML as the notes editor takes it: without a code theme's text and background colours. */
export function notePastedHtml(html: string): string {
  return stripThemeColoursFromHtml(html);
}

// ---------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------

/** How a note is written: `safe` escapes every mark-up character and writes formatting as HTML tags. */
interface Out {
  safe: boolean;
}

/** Inline content's place: Markdown text, a heading, a pipe table's cell, or HTML (an HTML table's cell). */
type Where = "md" | "heading" | "cell" | "html";

const escHtml = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
const escAttr = (s: string) => escHtml(s).replace(/"/g, "&quot;");

/** Marks in the order they open (outermost first, when they go on equally long); code is innermost. */
const MARK_ORDER = ["link", "textStyle", "highlight", "underline", "subscript", "superscript", "bold", "italic", "strike", "code"];

const markKey = (m: Mark) => `${m.type}${JSON.stringify(m.attrs ?? {})}`;

/** The style of a text colour and a background, as the server keeps it. */
function colourStyle(color: unknown, background: unknown): string {
  const c = keptColour(typeof color === "string" ? color : null);
  const b = keptColour(typeof background === "string" ? background : null);
  return [c && `color:${c}`, b && `background-color:${b}`].filter(Boolean).join(";");
}

/** The opening and closing of a mark (`inner`: the text it goes around, for `**` and the like). */
function markTags(m: Mark, where: Where, out: Out, inner: string): [string, string] {
  const html = where === "html" || out.safe;
  const a = m.attrs ?? {};
  const delimited = !html && !!inner && !/^\s|\s$/.test(inner);
  switch (m.type) {
    case "bold":
      return delimited ? ["**", "**"] : ["<strong>", "</strong>"];
    case "italic":
      return delimited ? ["*", "*"] : ["<em>", "</em>"];
    case "strike":
      return delimited ? ["~~", "~~"] : ["<s>", "</s>"];
    case "underline":
      return ["<u>", "</u>"];
    case "subscript":
      return ["<sub>", "</sub>"];
    case "superscript":
      return ["<sup>", "</sup>"];
    case "highlight": {
      const bg = keptColour(a.color);
      return [bg ? `<mark style="background-color:${bg}">` : "<mark>", "</mark>"];
    }
    case "textStyle": {
      const style = colourStyle(a.color, a.backgroundColor);
      return style ? [`<span style="${style}">`, "</span>"] : ["", ""];
    }
    case "link": {
      const href = String(a.href ?? "");
      if (html) return [`<a href="${escAttr(href)}">`, "</a>"];
      const dest = /[\s()<>\\]/.test(href) ? `<${href.replace(/[<>]/g, (c) => encodeURIComponent(c))}>` : href;
      return ["[", `](${dest})`];
    }
    default:
      return ["", ""];
  }
}

/** A code span: in enough backticks for what it holds (Markdown), or `<code>` (HTML, and the safe way). */
function codeSpan(text: string, where: Where, out: Out): string {
  if (where === "html") return `<code>${escHtml(text)}</code>`;
  if (out.safe) return `<code>${escapeText(text, { lineStart: false, lineEnd: false, out, where })}</code>`;
  const t = where === "cell" ? text.replace(/\|/g, "\\|") : text;
  const longest = Math.max(0, ...(t.match(/`+/g) ?? []).map((r) => r.length));
  const ticks = "`".repeat(longest + 1);
  const pad = /^`|`$/.test(t) || (/^ /.test(t) && / $/.test(t) && t.trim() !== "") ? " " : "";
  return `${ticks}${pad}${t}${pad}${ticks}`;
}

const WIKI = /\[\[[^[\]\n]{1,600}\]\]/g;
const PUNCT = /[!-/:-@[-`{-~]/;

/** Plain text written so it reads back as the same text. */
function escapeText(text: string, o: { lineStart: boolean; lineEnd: boolean; out: Out; where: Where }): string {
  if (o.where === "html") return escHtml(text);
  if (o.out.safe) return text.replace(/[!-/:-@[-`{-~]/g, (c) => (c === "&" ? "&amp;" : `\\${c}`)).replace(/ /g, "&nbsp;");
  // [[Title]] links stay as they are (escaped, they would not link).
  let s = "";
  let last = 0;
  for (const m of text.matchAll(WIKI)) {
    s += escapePlain(text, last, m.index, o.lineStart && last === 0, false, o.where);
    s += m[0];
    last = m.index + m[0].length;
  }
  s += escapePlain(text, last, text.length, o.lineStart && last === 0, o.lineEnd, o.where);
  if (o.where === "heading" && o.lineEnd) s = s.replace(/(^|\s)(#+)$/, (_m, sp: string, h: string) => `${sp}\\${h}`);
  return s;
}

const isWordChar = (c: string | undefined) => !!c && /[\p{L}\p{N}]/u.test(c);

/** `whole[from..to]` (plain text, no wiki links) escaped where Markdown would read it as mark-up. */
function escapePlain(whole: string, from: number, to: number, lineStart: boolean, lineEnd: boolean, where: Where): string {
  let s = "";
  for (let i = from; i < to; i++) {
    const c = whole[i];
    const prev = whole[i - 1];
    const next = whole[i + 1];
    switch (c) {
      case "\\":
        s += next === undefined || PUNCT.test(next) ? "\\\\" : "\\";
        break;
      case "*":
      case "`":
      case "[":
      case "]":
        s += `\\${c}`;
        break;
      case "_":
        s += isWordChar(prev) && isWordChar(next) ? "_" : "\\_";
        break;
      case "~":
        s += whole.indexOf("~") !== i || whole.lastIndexOf("~") !== i ? "\\~" : "~";
        break;
      case "<":
        s += next && /[A-Za-z/!?]/.test(next) ? "\\<" : "<";
        break;
      case "&":
        s += /^&(#\d+|#x[0-9a-f]+|[a-z][a-z0-9]*);/i.test(whole.slice(i)) ? "\\&" : "&";
        break;
      case "|":
        s += where === "cell" ? "\\|" : "|";
        break;
      case " ":
        // A no-break space at a line's edge would be taken for white space there.
        s += (i === from && lineStart) || (i === to - 1 && lineEnd) ? "&nbsp;" : c;
        break;
      default:
        s += c;
    }
  }
  return lineStart && where === "md" ? escapeLineStart(s) : s;
}

/** A line's start that Markdown would read as a block (a heading, a quote, a list, a rule, a fence). */
function escapeLineStart(s: string): string {
  if (/^(#{1,6}(\s|$)|>|[-+](\s|$)|(=+|-+)\s*$|(-\s*){3,}$|(_\s*){3,}$|~~~)/.test(s)) return `\\${s}`;
  const num = /^(\d{1,9})([.)])(\s|$)/.exec(s);
  if (num) return `${num[1]}\\${s.slice(num[1].length)}`;
  return s;
}

/**
 * Inline content as text: marks opened and closed around runs (the one that
 * goes on longest outside), line breaks, pictures. `atStart`: the content
 * starts a line.
 */
function inline(nodes: JSONContent[], where: Where, out: Out, atStart: boolean, atEnd: boolean): string {
  const stack: Mark[] = [];
  const closers: string[] = [];
  let s = "";
  let lineStart = atStart;
  const has = (j: number, m: Mark) => !!nodes[j]?.marks?.some((x) => markKey(x) === markKey(m));
  const reach = (i: number, m: Mark) => {
    let j = i;
    while (j < nodes.length && has(j, m)) j++;
    return j - i;
  };
  const runText = (i: number, m: Mark) => {
    let t = "";
    for (let j = i; j < i + reach(i, m); j++) t += nodes[j].type === "text" ? (nodes[j].text ?? "") : "x";
    return t;
  };
  for (let i = 0; i < nodes.length; i++) {
    const n = nodes[i];
    const marks = (n.marks ?? []).filter((m) => MARK_ORDER.includes(m.type));
    const keys = new Set(marks.map(markKey));
    let keep = 0;
    while (keep < stack.length && keys.has(markKey(stack[keep]))) keep++;
    while (stack.length > keep) {
      stack.pop();
      s += closers.pop();
    }
    const open = marks
      .filter((m) => m.type !== "code" && !stack.some((x) => markKey(x) === markKey(m)))
      .sort((a, b) => reach(i, b) - reach(i, a) || MARK_ORDER.indexOf(a.type) - MARK_ORDER.indexOf(b.type));
    for (const m of open) {
      const [o, c] = markTags(m, where, out, runText(i, m));
      stack.push(m);
      closers.push(c);
      s += o;
    }
    const next = nodes[i + 1];
    if (n.type === "text") {
      if (marks.some((m) => m.type === "code")) {
        // One code span for this text and the code text after it with the same marks.
        let t = n.text ?? "";
        while (i + 1 < nodes.length && nodes[i + 1].type === "text" && JSON.stringify(nodes[i + 1].marks) === JSON.stringify(n.marks)) t += nodes[++i].text ?? "";
        s += codeSpan(t, where, out);
      } else {
        s += escapeText(n.text ?? "", { lineStart, lineEnd: next ? next.type === "hardBreak" : atEnd, out, where });
      }
      lineStart = false;
    } else if (n.type === "hardBreak") {
      if (where === "md") {
        s += "\\\n";
        lineStart = true;
      } else s += "<br>";
    } else if (n.type === "image") {
      const src = String(n.attrs?.src ?? "");
      const alt = String(n.attrs?.alt ?? "");
      if (where === "html") s += escHtml(alt);
      else s += `![${escapeText(alt, { lineStart: false, lineEnd: false, out, where })}](${/[\s()<>]/.test(src) ? `<${src}>` : src})`;
      lineStart = false;
    }
  }
  while (closers.length) s += closers.pop();
  return s;
}

/** The bare address a link can be written as (its text is the address), or null. */
function bareAddress(n: JSONContent): string | null {
  if (n.type !== "text" || n.marks?.length !== 1 || n.marks[0].type !== "link") return null;
  const href = String(n.marks[0].attrs?.href ?? "");
  const bare = /^https?:\/\/\S+$/i.test(href) ? href : /^mailto:[^\s@]+@[^\s@]+$/i.test(href) ? href.slice(7) : null;
  return bare && n.text === bare ? bare : null;
}

/** Inline content, links whose text is their address written bare (`https://…`). */
function inlineOf(content: JSONContent[] | undefined, where: Where, out: Out): string {
  const nodes = content ?? [];
  if (where !== "md" || out.safe) return inline(nodes, where, out, true, true);
  let s = "";
  let run: JSONContent[] = [];
  let start = 0;
  const flush = (end: boolean) => {
    if (run.length) s += inline(run, where, out, start === 0, end);
    run = [];
  };
  nodes.forEach((n, i) => {
    const bare = bareAddress(n);
    if (bare) {
      flush(false);
      s += bare;
      start = i + 1;
    } else {
      if (!run.length) start = i;
      run.push(n);
    }
  });
  flush(true);
  return s;
}

/** Lines indented by `first` (the first) and `rest` (the others; empty lines stay empty). */
function indent(text: string, first: string, rest: string): string {
  return text
    .split("\n")
    .map((l, i) => (i === 0 ? first + l : l ? rest + l : l))
    .join("\n");
}

const isList = (n: JSONContent) => n.type === "bulletList" || n.type === "orderedList" || n.type === "taskList";

/** Whether a list is tight: each item one paragraph, maybe lists after it. */
function tight(list: JSONContent): boolean {
  return (list.content ?? []).every((item) => {
    const c = item.content ?? [];
    return c.length > 0 && c[0].type === "paragraph" && c.slice(1).every(isList);
  });
}

function listItem(item: JSONContent, marker: string, pad: number, isTight: boolean, out: Out): string {
  let body = "";
  (item.content ?? []).forEach((b, i) => {
    if (i > 0) body += isTight && isList(b) ? "\n" : "\n\n";
    body += block(b, out);
  });
  return indent(body, marker, " ".repeat(pad)).replace(/ +$/, "");
}

function list(n: JSONContent, out: Out): string {
  const t = tight(n);
  const start = Number(n.attrs?.start ?? 1);
  return (n.content ?? [])
    .map((item, i) => {
      if (n.type === "orderedList") {
        const marker = `${start + i}. `;
        return listItem(item, marker, marker.length, t, out);
      }
      if (n.type === "taskList") return listItem(item, item.attrs?.checked ? "- [x] " : "- [ ] ", 2, t, out);
      return listItem(item, "- ", 2, t, out);
    })
    .join(t ? "\n" : "\n\n");
}

/** A table as a pipe table when it can be one, else as the HTML subset. */
function table(t: JSONContent, out: Out): string {
  const rows = (t.content ?? []).map((r) => r.content ?? []);
  const width = Math.max(0, ...rows.map((r) => r.length));
  const pipe =
    rows.length > 0 &&
    width > 0 &&
    rows.every((r, i) =>
      r.length === width &&
      r.every((c) => {
        const a = c.attrs ?? {};
        const blocks = c.content ?? [];
        return (
          (a.colspan ?? 1) === 1 &&
          (a.rowspan ?? 1) === 1 &&
          !a.color &&
          !a.backgroundColor &&
          (c.type === "tableHeader") === (i === 0) &&
          blocks.length <= 1 &&
          blocks.every((b) => b.type === "paragraph")
        );
      }),
    );
  if (pipe) {
    const line = (r: JSONContent[]) => `| ${r.map((c) => inlineOf(c.content?.[0]?.content, "cell", out).trim()).join(" | ")} |`;
    return [line(rows[0]), `|${Array(width).fill(" --- ").join("|")}|`, ...rows.slice(1).map(line)].join("\n");
  }
  const cell = (c: JSONContent) => {
    const a = c.attrs ?? {};
    const tag = c.type === "tableHeader" ? "th" : "td";
    let attrs = "";
    if (Number(a.colspan ?? 1) > 1) attrs += ` colspan="${Number(a.colspan)}"`;
    if (Number(a.rowspan ?? 1) > 1) attrs += ` rowspan="${Number(a.rowspan)}"`;
    const style = colourStyle(a.color, a.backgroundColor);
    if (style) attrs += ` style="${style}"`;
    return `<${tag}${attrs}>${cellHtml(c.content ?? [], out)}</${tag}>`;
  };
  return ["<table>", "<tbody>", ...rows.map((r) => `<tr>${r.map(cell).join("")}</tr>`), "</tbody>", "</table>"].join("\n");
}

/** An HTML table cell's blocks as inline HTML, `<br>` between them (list items as "• " lines). */
function cellHtml(blocks: JSONContent[], out: Out): string {
  const parts: string[] = [];
  const walk = (b: JSONContent) => {
    if (b.type === "paragraph" || b.type === "heading") parts.push(inline(b.content ?? [], "html", out, true, true));
    else if (b.type === "codeBlock") parts.push(`<code>${escHtml(textOf(b))}</code>`);
    else if (b.type === "listItem" || b.type === "taskItem") {
      const [first, ...rest] = b.content ?? [];
      const mark = b.type === "taskItem" ? (b.attrs?.checked ? "☑ " : "☐ ") : "• ";
      parts.push(mark + (first ? inline(first.content ?? [], "html", out, true, true) : ""));
      rest.forEach(walk);
    } else (b.content ?? []).forEach(walk);
  };
  blocks.forEach(walk);
  return parts.join("<br>");
}

function textOf(n: JSONContent): string {
  if (n.type === "text") return n.text ?? "";
  return (n.content ?? []).map(textOf).join("");
}

/** A block as Markdown. */
function block(n: JSONContent, out: Out): string {
  switch (n.type) {
    case "paragraph":
      // An empty paragraph between others (Markdown has none): a no-break space keeps it.
      return inlineOf(n.content, "md", out) || "&nbsp;";
    case "heading": {
      const level = Math.min(6, Math.max(1, Number(n.attrs?.level ?? 1)));
      return `${"#".repeat(level)} ${inlineOf(n.content, "heading", out)}`.replace(/ +$/, "");
    }
    case "blockquote":
      return blocks(n.content, out)
        .split("\n")
        .map((l) => (l ? `> ${l}` : ">"))
        .join("\n");
    case "codeBlock": {
      const text = textOf(n);
      const longest = Math.max(0, ...(text.match(/`+/g) ?? []).map((r) => r.length));
      const fence = "`".repeat(Math.max(3, longest + 1));
      const lang = String(n.attrs?.language ?? "").replace(/[^\w+#.-]/g, "");
      return `${fence}${lang}\n${text}\n${fence}`;
    }
    case "horizontalRule":
      return "---";
    case "bulletList":
    case "orderedList":
    case "taskList":
      return list(n, out);
    case "table":
      return table(n, out);
    default:
      return n.content ? blocks(n.content, out) : "";
  }
}

function blocks(content: JSONContent[] | undefined, out: Out): string {
  return (content ?? []).map((b) => block(b, out)).join("\n\n");
}

/** Each picture's `src` through `img`. */
function mapImages(node: JSONContent, img: (src: string) => string): JSONContent {
  const out: JSONContent = { ...node };
  if (node.type === "image" && node.attrs) out.attrs = { ...node.attrs, src: img(String(node.attrs.src ?? "")) };
  if (node.content) out.content = node.content.map((c) => mapImages(c, img));
  return out;
}

/** Without empty paragraphs at the start and the end (Markdown has none there). */
function trimEnds(doc: JSONContent): JSONContent {
  const content = [...(doc.content ?? [])];
  const empty = (c: JSONContent | undefined) => c?.type === "paragraph" && !c.content?.length;
  while (content.length && empty(content[content.length - 1])) content.pop();
  while (content.length && empty(content[0])) content.shift();
  return { ...doc, content };
}

function sameDoc(a: JSONContent, b: JSONContent): boolean {
  const s = setup();
  try {
    return s.schema.nodeFromJSON(trimEnds(normDoc(a))).eq(s.schema.nodeFromJSON(trimEnds(normDoc(b))));
  } catch {
    return false;
  }
}

/** Only the nodes, marks and attributes the Markdown keeps (the editor's picture width, for one, it does not). */
function forSchema(doc: JSONContent): JSONContent {
  const s = setup();
  const clean = (n: JSONContent): JSONContent | null => {
    if (n.type && n.type !== "text" && !s.schema.nodes[n.type]) return null;
    const out: JSONContent = { ...n };
    if (n.type && n.attrs && s.schema.nodes[n.type]) {
      const known = s.schema.nodes[n.type].spec.attrs ?? {};
      out.attrs = Object.fromEntries(Object.entries(n.attrs).filter(([k]) => k in known && k !== "colwidth" && k !== "align"));
    }
    if (n.marks) {
      const marks = n.marks.filter((m) => !!s.schema.marks[m.type] && !(m.type === "link" && !isAllowedNoteUri(String(m.attrs?.href ?? ""))));
      if (marks.length) out.marks = marks;
      else delete out.marks;
    }
    if (n.content) out.content = n.content.map(clean).filter((c): c is JSONContent => c !== null);
    return out;
  };
  return clean(doc) ?? { type: "doc", content: [] };
}

/** The content as written (pictures as `attachment:<id>`), one of the two ways. */
function write(doc: JSONContent, out: Out): string {
  const withIds = mapImages(doc, (src) => {
    const id = attachmentIdOfUrl(src);
    return id ? `attachment:${id}` : src;
  });
  return blocks(withIds.content, out).replace(/\s+$/, "");
}

/**
 * Editor content as a note's Markdown: plain where that reads back the same
 * (`**bold**`, text unescaped where it can be), else with every mark-up
 * character escaped and formatting as HTML tags.
 */
export function docToNote(editorDoc: JSONContent): string {
  const doc = trimEnds(normDoc(forSchema(editorDoc)));
  if (!doc.content?.length) return "";
  const plain = write(doc, { safe: false });
  if (sameDoc(noteToDoc(plain), doc)) return plain;
  return write(doc, { safe: true });
}

// ---------------------------------------------------------------------------
// The lossless check
// ---------------------------------------------------------------------------

const BLOCK_TAGS = new Set(["P", "H1", "H2", "H3", "H4", "H5", "H6", "LI", "UL", "OL", "BLOCKQUOTE", "PRE", "TABLE", "TR", "TD", "TH", "HR", "DIV", "LABEL"]);

/** A `style` colour, normalised (lower case, no spaces; `inherit` is none). */
function colourKey(el: Element, k: "color" | "background-color"): string {
  let found = "";
  for (const d of (el.getAttribute("style") ?? "").split(";")) {
    const at = d.indexOf(":");
    if (at < 0) continue;
    const name = d.slice(0, at).trim().toLowerCase();
    const v = d.slice(at + 1).trim().toLowerCase().replace(/\s+/g, "");
    if ((name === k || (k === "background-color" && name === "background")) && v && v !== "inherit") {
      const c = parseColour(v);
      found = c ? `${Math.round(c.r)},${Math.round(c.g)},${Math.round(c.b)},${Math.round(c.a * 100)}` : v;
    }
  }
  return found;
}

/** The marks an inline element adds. */
function elementMarks(el: Element, pre: boolean): string[] {
  const fg = colourKey(el, "color");
  const bg = colourKey(el, "background-color");
  switch (el.tagName) {
    case "STRONG":
    case "B":
      return ["b"];
    case "EM":
    case "I":
      return ["i"];
    case "S":
    case "DEL":
      return ["s"];
    case "U":
      return ["u"];
    case "SUB":
      return ["sub"];
    case "SUP":
      return ["sup"];
    case "CODE":
      return pre ? [] : ["code"];
    case "A":
      return el.getAttribute("href") ? [`a=${el.getAttribute("href")}`] : [];
    case "MARK":
      return [`hl=${bg || "default"}`, ...(fg ? [`fg=${fg}`] : [])];
    case "SPAN":
      return [...(fg ? [`fg=${fg}`] : []), ...(bg ? [`bg=${bg}`] : [])];
    default:
      return [];
  }
}

/**
 * What HTML shows, as a string to compare: text with the formatting on it,
 * the blocks around it (a paragraph and a tight list item the same), links,
 * pictures, checkboxes, merged and coloured cells, code with its language.
 */
export function shownSignature(html: string): string {
  const doc = new DOMParser().parseFromString(sanitizeNoteHtml(html), "text/html");
  const out: string[] = [];
  let state = "";
  const boundary = (label = "") => {
    out.push(`\u0003${label}\u0003`);
    state = "";
  };
  const text = (t: string, marks: string[]) => {
    const key = [...new Set(marks)].sort().join(",");
    if (key !== state) {
      out.push(`\u0001${key}\u0002`);
      state = key;
    }
    out.push(t);
  };
  const walk = (n: Node, marks: string[]) => {
    if (n.nodeType === Node.TEXT_NODE) {
      const t = (n.textContent ?? "").replace(/[\u0001-\u0005]/g, "").replace(WS, " ");
      if (t) text(t, marks);
      return;
    }
    if (n.nodeType !== Node.ELEMENT_NODE) return;
    const el = n as Element;
    const tag = el.tagName;
    switch (tag) {
      case "BR":
        out.push("\u0005");
        state = "";
        return;
      case "IMG":
        out.push(`[img ${el.getAttribute("src")} ${el.getAttribute("alt") ?? ""}]`);
        state = "";
        return;
      case "INPUT":
        boundary(el.hasAttribute("checked") ? "☑" : "☐");
        return;
      case "HR":
        boundary("HR");
        return;
      case "PRE":
        boundary(`PRE:${(el.querySelector("code")?.className ?? "").replace("language-", "")}`);
        out.push(`«${(el.textContent ?? "").replace(/\n$/, "")}»`);
        boundary();
        return;
    }
    if (BLOCK_TAGS.has(tag)) {
      let label = "";
      if (/^H\d$/.test(tag) || ["LI", "UL", "BLOCKQUOTE", "TABLE", "TR"].includes(tag)) label = tag;
      else if (tag === "OL") label = `OL${el.getAttribute("start") ?? "1"}`;
      else if (tag === "TD" || tag === "TH") {
        const fg = colourKey(el, "color");
        const bg = colourKey(el, "background-color");
        label = `${tag}${el.getAttribute("colspan") ?? "1"}x${el.getAttribute("rowspan") ?? "1"}${fg ? ` fg=${fg}` : ""}${bg ? ` bg=${bg}` : ""}`;
      }
      boundary(label);
      for (const c of el.childNodes) walk(c, marks);
      boundary();
      return;
    }
    const m = [...marks, ...elementMarks(el, false)];
    for (const c of el.childNodes) walk(c, m);
  };
  for (const c of doc.body.childNodes) walk(c, []);
  // Marks \u0001…\u0002, blocks \u0003…\u0003, line breaks \u0005.
  let sig = out.join("");
  for (let round = 0; round < 3; round++) {
    sig = sig
      .replace(/(\u0001[^\u0002]*\u0002)+(?=\u0001)/g, "")
      .replace(/ (\u0001[^\u0002]*\u0002) +/g, " $1")
      .replace(/ *(\u0001[^\u0002]*\u0002)? *(\u0003|\u0005) *(\u0001[^\u0002]*\u0002)? */g, "$1$2$3")
      .replace(/\u0001[^\u0002]*\u0002(?=\u0003|\u0005|$)/g, "")
      .replace(/\u0005+(?=\u0003)/g, "")
      .replace(/\u0003\u0003+/g, "\u0003");
  }
  return sig;
}

/** Whether a token, or one inside it (in a list, a quote, a table's cells), is one `test` finds. */
function someToken(tokens: Token[], test: (t: Token) => boolean): boolean {
  for (const t of tokens) {
    if (test(t)) return true;
    const inner = (t as { tokens?: Token[] }).tokens;
    if (inner && someToken(inner, test)) return true;
    const items = (t as { items?: Token[] }).items;
    if (items && someToken(items, test)) return true;
    const tbl = t as { header?: { tokens: Token[] }[]; rows?: { tokens: Token[] }[][] };
    if (tbl.header?.some((c) => someToken(c.tokens, test))) return true;
    if (tbl.rows?.some((r) => r.some((c) => someToken(c.tokens, test)))) return true;
  }
  return false;
}

/** A link or picture shown other than written (refused, or from elsewhere): the editor would drop it. */
function hasUnshownTargets(tokens: Token[]): boolean {
  return someToken(tokens, (t) => {
    const href = (t as { href?: string }).href ?? "";
    if (t.type === "link" && !safeNoteHref(href)) return true;
    return t.type === "image" && (!href.startsWith("attachment:") || !safeNoteHref(href));
  });
}

/**
 * What the Markdown says that neither the note's HTML shows nor the editor keeps, so neither
 * comparison sees it go: a table column's alignment (`:---:`), a link's or picture's title
 * (`[x](url "title")`), and a code fence's info beyond a plain language (`js title=a.js`).
 */
function hasUnkeptDetails(tokens: Token[]): boolean {
  return someToken(tokens, (t) => {
    if (t.type === "table" && (t as { align?: (string | null)[] }).align?.some((a) => a)) return true;
    if ((t.type === "link" || t.type === "image") && (t as { title?: string | null }).title) return true;
    if (t.type === "code") {
      const lang = ((t as { lang?: string }).lang ?? "").trim();
      return !!lang && !/^[\w+-]{1,40}$/.test(lang);
    }
    return false;
  });
}

/**
 * Why a note is not edited formatted, or null when it can be: `links` (a
 * link or picture the note does not show as written), `shown` (the editor
 * would show it otherwise), `written` (what the editor writes would read
 * back otherwise).
 */
export function formattedProblem(markdown: string): "links" | "shown" | "written" | null {
  if (!markdown.trim()) return null;
  const tokens = notePlainTokens(markdown);
  if (hasUnshownTargets(tokens)) return "links";
  if (hasUnkeptDetails(tokens)) return "written";
  const doc = noteToDoc(markdown);
  if (shownSignature(notePlainHtml(markdown)) !== shownSignature(docToHtml(doc))) return "shown";
  if (!sameDoc(noteToDoc(docToNote(doc)), doc)) return "written";
  return null;
}

/**
 * Whether the formatted editor can hold this note as it is: it shows the
 * same as the note, and what it writes back reads the same. Otherwise the
 * note is edited as Markdown text, so nothing in it is lost.
 */
export function canEditFormatted(markdown: string): boolean {
  return formattedProblem(markdown) === null;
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

/**
 * Notes (module `notebook`, backend routes/notebook.rs): what the web app
 * needs that is not React: where a view of Notes points (its URL place),
 * which links in a note may be followed, a note's Markdown as safe HTML
 * (Mermaid blocks apart, for the diagram), the place a dragged note lands,
 * and dates of day notes.
 *
 * The server keeps a body's HTML to a small subset but leaves Markdown links
 * alone (`[x](javascript:…)`, `<javascript:…>`), so every link and picture is
 * checked here before it is shown.
 */
import DOMPurify, { type DOMPurify as Purifier } from "dompurify";
import { Marked, type Token, type TokensList } from "marked";
import { apiLinkUrl } from "@/lib/api";
import { NOTE_ID } from "@/lib/notesPlace";

/** The types a note is shown as (text, code, a Mermaid diagram, pictures and files of an import). */
const SHOWN_TYPES = new Set(["text", "code", "mermaid", "image", "file"]);

/**
 * A type imported from Trilium that Rave does not open yet (canvas, mind map,
 * relation map ...): its note says what it was and links its original as an
 * attachment, which is never rendered here.
 */
export function isUnrenderedType(sourceType: string | null | undefined): boolean {
  return !!sourceType && !SHOWN_TYPES.has(sourceType);
}

/**
 * The address a link in a note may have, or null when it must not be
 * followed: the web (http, https), mail (mailto), another note (`note:<id>`),
 * an attachment (`attachment:<id>`), a file of My files (`files:<id>`, the
 * file as it is now) and a place in the page (`#…`). Anything
 * else, `javascript:`, `data:`, `vbscript:`, a relative or protocol-relative
 * address, is refused, also when spaces or control characters hide its
 * scheme (`java\tscript:`).
 */
export function safeNoteHref(raw: string | null | undefined): string | null {
  if (!raw) return null;
  const href = raw.trim();
  // Browsers drop tabs and line breaks inside a URL: "java\nscript:" is "javascript:".
  const squashed = href.replace(/[\u0000- \u007f-\u009f]+/g, "");
  if (!squashed) return null;
  if (squashed.startsWith("#")) return squashed;
  const scheme = /^([a-z][a-z0-9+.-]*):/i.exec(squashed)?.[1]?.toLowerCase();
  if (!scheme) return null;
  if (scheme === "http" || scheme === "https") return /^https?:\/\/[^/]/i.test(squashed) ? squashed : null;
  if (scheme === "mailto") return squashed;
  // A mail by its Message-ID (RFC 2392), as a mail saved as a note links back to it.
  if (scheme === "mid") return MAIL_LINK.test(squashed) ? `mid:${squashed.slice(4)}` : null;
  if (scheme === "note" || scheme === "attachment") {
    const id = squashed.slice(scheme.length + 1);
    return NOTE_ID.test(id) ? `${scheme}:${id}` : null;
  }
  if (scheme === "files") {
    const id = squashed.slice(6);
    return /^[1-9]\d{0,15}$/.test(id) ? `files:${id}` : null;
  }
  return null;
}

/** A `mid:` link as the server writes it (`notebook/capture.rs` `mid_link`). */
const MAIL_LINK = /^mid:[A-Za-z0-9@.\-_~!$&'*+=%]{1,3000}$/i;

/** The API path of an attachment's bytes. */
export function attachmentPath(id: string): string {
  return `/notebook/attachments/${encodeURIComponent(id)}`;
}

/** An attachment's bytes as a URL the browser loads itself (an image's src, a download link). */
export function attachmentUrl(id: string): string {
  return apiLinkUrl(attachmentPath(id));
}

/** An office attachment as PDF, for the viewer (capability `office_preview`). */
export function attachmentPreviewUrl(id: string): string {
  return apiLinkUrl(`${attachmentPath(id)}/preview.pdf`);
}

/** The attachment id of a URL `attachmentUrl` made (the editor's pictures), else null. */
export function attachmentIdOfUrl(url: string | null | undefined): string | null {
  if (!url) return null;
  const m = /\/api\/notebook\/attachments\/([A-Za-z0-9_]{1,64})(?:[?#]|$)/.exec(url);
  return m ? m[1] : null;
}

const STYLE_PROPS = new Set(["color", "background-color"]);

/** Only a colour and a background colour of a `style`, with plain values (no url(), no expressions). */
function keepColours(style: string): string {
  return style
    .split(";")
    .map((d) => d.trim())
    .filter((d) => {
      const at = d.indexOf(":");
      if (at < 0) return false;
      const prop = d.slice(0, at).trim().toLowerCase();
      const value = d.slice(at + 1).trim();
      return STYLE_PROPS.has(prop) && /^[#a-z0-9(),.%\s-]+$/i.test(value) && !/url|expression|var/i.test(value);
    })
    .join("; ");
}

const TAGS = [
  "p", "br", "hr", "h1", "h2", "h3", "h4", "h5", "h6", "strong", "b", "em", "i", "s", "del", "u", "mark", "sub", "sup",
  "span", "code", "pre", "blockquote", "ul", "ol", "li", "a", "img", "table", "thead", "tbody", "tfoot", "tr", "th", "td",
  "input",
];
const ATTRS = ["href", "src", "alt", "title", "style", "colspan", "rowspan", "type", "checked", "disabled", "start", "class"];

let purifier: Purifier | null = null;

/** Its own DOMPurify (its hooks would otherwise change mail's and chat's sanitising too). */
function notePurifier(): Purifier {
  if (purifier) return purifier;
  const p = DOMPurify(window);
  p.addHook("uponSanitizeAttribute", (_node, data) => {
    if (data.attrName === "style") {
      const kept = keepColours(data.attrValue);
      if (kept) data.attrValue = kept;
      else data.keepAttr = false;
    } else if (data.attrName === "class") {
      // Only a code block's language (for its look); no classes that restyle the app.
      const kept = data.attrValue.split(/\s+/).filter((c) => /^language-[\w+-]{1,40}$/.test(c)).join(" ");
      if (kept) data.attrValue = kept;
      else data.keepAttr = false;
    }
  });
  p.addHook("afterSanitizeAttributes", (node) => {
    const el = node as Element;
    if (el.tagName === "A") {
      const href = safeNoteHref(el.getAttribute("href"));
      el.removeAttribute("target");
      // Where a click goes is set here from the href alone: the same attributes written in the
      // note's own HTML (a web link that opens a file or a mail) are dropped.
      el.removeAttribute("data-note-link");
      el.removeAttribute("data-file-link");
      el.removeAttribute("data-mail-link");
      if (!href) {
        el.removeAttribute("href");
        return;
      }
      if (href.startsWith("note:")) {
        el.setAttribute("href", `#note-${href.slice(5)}`);
        el.setAttribute("data-note-link", href.slice(5));
      } else if (href.startsWith("files:")) {
        // Opened in the app's viewer (NoteBody), never followed by the browser.
        el.setAttribute("href", `#files-${href.slice(6)}`);
        el.setAttribute("data-file-link", href.slice(6));
      } else if (href.startsWith("mid:")) {
        // Opened in Mail by the click handler (NoteBody), wherever the mail is now.
        el.setAttribute("href", href);
        el.setAttribute("data-mail-link", href);
      } else if (href.startsWith("attachment:")) {
        el.setAttribute("href", attachmentUrl(href.slice(11)));
        el.setAttribute("target", "_blank");
        el.setAttribute("rel", "noopener noreferrer");
      } else if (!href.startsWith("#")) {
        el.setAttribute("href", href);
        el.setAttribute("target", "_blank");
        el.setAttribute("rel", "noopener noreferrer nofollow");
      }
    } else if (el.tagName === "IMG") {
      // Pictures of the note only: an attachment, or one the editor put in by its address.
      const src = el.getAttribute("src") ?? "";
      const id = src.startsWith("attachment:") ? (safeNoteHref(src) ? src.slice(11) : null) : attachmentIdOfUrl(src);
      if (id) {
        el.setAttribute("src", attachmentUrl(id));
        el.setAttribute("loading", "lazy");
      } else {
        // Not loaded from elsewhere (no tracking pixels): its description stays as text.
        const alt = el.getAttribute("alt");
        if (alt) el.replaceWith(el.ownerDocument.createTextNode(alt));
        else el.remove();
      }
    } else if (el.tagName === "INPUT") {
      // A checklist's box, shown, not ticked here.
      if (el.getAttribute("type") !== "checkbox") el.remove();
      else el.setAttribute("disabled", "");
    }
  });
  purifier = p;
  return p;
}

/** HTML of a note's Markdown made safe to show in the app's page. */
export function sanitizeNoteHtml(html: string): string {
  return notePurifier().sanitize(html, {
    ALLOWED_TAGS: TAGS,
    ALLOWED_ATTR: [...ATTRS, "loading", "rel", "target", "data-note-link", "data-note-ref", "data-file-link", "data-mail-link"],
    ALLOW_DATA_ATTR: false,
    // Values that are no address (a checklist's box, merged table cells, a list's first number):
    // without this DOMPurify holds them to the URI pattern below and drops them.
    ADD_URI_SAFE_ATTR: ["type", "checked", "disabled", "colspan", "rowspan", "start", "data-note-ref"],
    // The schemes are checked in the hook (safeNoteHref); this only lets note:, attachment:, files: and mid: reach it.
    ALLOWED_URI_REGEXP: /^(?:https?:|mailto:|note:|attachment:|files:|mid:|#|\/)/i,
  });
}

let marked: Marked | null = null;

const escapeHtml = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

/** A Markdown backslash escape (`\_`) undone. */
const unescapeMarkdown = (s: string) => s.replace(/\\([!-/:-@[-`{-~])/g, "$1");

/** What a wiki link's target is: a note id (as the editor writes them), else a title. */
export function wikiLinkTarget(name: string): { id: string } | { title: string } {
  return /^[A-Za-z0-9]{12}$/.test(name) && /\d/.test(name) ? { id: name } : { title: name };
}

/**
 * `[[Title]]`, `[[Title|label]]`, `[[<id>]]`: a link to a note by its title or id (what agents and
 * hands write; the server counts them as links too). Shown as a link that finds the note when
 * clicked (`data-note-ref`).
 */
const wikiLink = {
  name: "wikiLink",
  level: "inline" as const,
  start: (src: string) => src.match(/(?<!\\)\[\[/)?.index,
  tokenizer(src: string) {
    const m = /^\[\[([^[\]\n|]{1,600})(?:\|([^[\]\n]{1,600}))?\]\]/.exec(src);
    const name = m?.[1].trim();
    if (!m || !name) return undefined;
    return { type: "wikiLink", raw: m[0], name, label: (m[2] ?? m[1]).trim() || name };
  },
  renderer(token: { name?: string; label?: string }) {
    return `<a href="#" data-note-ref="${escapeHtml(token.name ?? "")}">${escapeHtml(token.label ?? "")}</a>`;
  },
};

let plainMarked: Marked | null = null;

/**
 * A bare address (GFM autolink) is taken from the source as it is, escapes and all
 * (`https://x/a\_b`, as the editor writes `_`): its address and text without them.
 */
function unescapeBareLink(token: Token) {
  if (token.type !== "link" || token.raw.startsWith("[") || token.raw.startsWith("<") || !token.raw.includes("\\")) return;
  token.href = unescapeMarkdown(token.href);
  token.text = unescapeMarkdown(token.text);
  for (const t of token.tokens ?? []) {
    if (t.type === "text") {
      t.text = unescapeMarkdown(t.text);
      t.raw = unescapeMarkdown(t.raw);
    }
  }
}

/**
 * The note's Markdown reader: `wiki` with `[[…]]` as links (what is shown), else as the text
 * they are in the editor (what the editor's text is compared with).
 */
function noteMarked(wiki = true): Marked {
  if (wiki ? !marked : !plainMarked) {
    const m = new Marked({
      gfm: true,
      breaks: false,
      extensions: wiki ? [wikiLink] : [],
      walkTokens: unescapeBareLink,
    });
    if (wiki) marked = m;
    else plainMarked = m;
  }
  return (wiki ? marked : plainMarked)!;
}

/** A piece of a note as shown: HTML, or a Mermaid diagram's source. */
export type NoteBlock = { kind: "html"; html: string } | { kind: "mermaid"; source: string };

/** Whether a fenced block is a Mermaid diagram (` ```mermaid `). */
function isMermaid(token: Token): token is Token & { text: string } {
  return token.type === "code" && (token as { lang?: string }).lang?.trim().toLowerCase() === "mermaid";
}

/**
 * A note's Markdown as what the page shows: runs of safe HTML, and each
 * ` ```mermaid ` block on its own (drawn as a diagram, read-only).
 */
export function noteBlocks(markdown: string): NoteBlock[] {
  const m = noteMarked();
  const tokens = m.lexer(markdown);
  // (parse() walks the tokens itself; lexer() and parser() apart do not)
  m.walkTokens(tokens, unescapeBareLink);
  const out: NoteBlock[] = [];
  let run: Token[] = [];
  const flush = () => {
    if (run.length === 0) return;
    const list = Object.assign(run, { links: tokens.links }) as TokensList;
    out.push({ kind: "html", html: sanitizeNoteHtml(m.parser(list)) });
    run = [];
  };
  for (const token of tokens) {
    if (isMermaid(token)) {
      flush();
      out.push({ kind: "mermaid", source: token.text });
    } else {
      run.push(token);
    }
  }
  flush();
  return out;
}

/**
 * A note's Markdown as the safe HTML it shows, `[[…]]` left as the text it is in the editor and
 * Mermaid blocks as their code: what the formatted editor reads a note from.
 */
export function notePlainHtml(markdown: string): string {
  return sanitizeNoteHtml(noteMarked(false).parse(markdown, { async: false }) as string);
}

/** The text a note's Markdown shows (no markup), for comparing what an editor would keep. */
export function noteVisibleText(markdown: string): string {
  const doc = new DOMParser().parseFromString(notePlainHtml(markdown), "text/html");
  return doc.body.textContent ?? "";
}

/** The tokens of a note's Markdown as the editor reads it (no `[[…]]` links). */
export function notePlainTokens(markdown: string): TokensList {
  return noteMarked(false).lexer(markdown);
}

/**
 * Where a note dragged in the tree goes: `siblings` are the entries of the
 * parent it is dropped in (in their order, the dragged one maybe among them);
 * the answer is its index among the others, as the server counts it.
 */
export function dropIndex(siblings: number[], dragged: number, target: number, where: "before" | "after"): number {
  const others = siblings.filter((e) => e !== dragged);
  const at = others.indexOf(target);
  if (at < 0) return others.length;
  return where === "before" ? at : at + 1;
}

/** A local date as `YYYY-MM-DD` (day notes are by the user's own calendar day). */
export function isoDate(d: Date): string {
  const p = (n: number) => String(n).padStart(2, "0");
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}`;
}

/** The first and last day of a date's month, as `YYYY-MM-DD`. */
export function monthRange(year: number, month: number): { from: string; to: string } {
  return { from: isoDate(new Date(year, month, 1)), to: isoDate(new Date(year, month + 1, 0)) };
}

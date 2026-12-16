/**
 * The chat composer's text → a Matrix message: Slack/WhatsApp-style marks
 * (*bold*, _italic_, ~strike~, `code`, ``` blocks, > quotes, - and 1. lists,
 * [text](url) links) and @-mentions become `formatted_body` HTML
 * (org.matrix.custom.html); `body` stays the text as typed (the plain
 * fallback). Marks a network does not take (its `com.beeper.room_features`
 * formatting) stay as typed.
 */
import type { RoomFeatures } from "@/types/chat";

export type FormatKind = "bold" | "italic" | "strike" | "code" | "codeBlock" | "link" | "bulletList" | "numberedList" | "quote" | "mention";

export const FORMAT_KINDS: FormatKind[] = ["bold", "italic", "strike", "code", "codeBlock", "link", "bulletList", "numberedList", "quote", "mention"];

/** The mautrix `formatting` key of each kind. */
const FEATURE_KEYS: Record<FormatKind, string> = {
  bold: "bold",
  italic: "italic",
  strike: "strikethrough",
  code: "inline_code",
  codeBlock: "code_block",
  link: "inline_link",
  bulletList: "unordered_list",
  numberedList: "ordered_list",
  quote: "blockquote",
  mention: "user_link",
};

/**
 * What a room takes: everything without features (a plain Matrix room, or a
 * bridge that does not say), else the kinds its `formatting` map supports
 * (level above 0).
 */
export function allowedFormats(features: RoomFeatures | null | undefined): Set<FormatKind> {
  const fmt = features?.formatting;
  if (!fmt || typeof fmt !== "object") return new Set(FORMAT_KINDS);
  const levels = fmt as Record<string, unknown>;
  return new Set(FORMAT_KINDS.filter((k) => typeof levels[FEATURE_KEYS[k]] === "number" && (levels[FEATURE_KEYS[k]] as number) > 0));
}

/** Whether a room takes replies and threads (no features: yes). */
export function roomSupports(features: RoomFeatures | null | undefined, what: "reply" | "thread"): boolean {
  if (!features || typeof features !== "object") return true;
  const v = (features as Record<string, unknown>)[what];
  // A bridge that leaves it out does not support it.
  return typeof v === "number" && v > 0;
}

/** A person picked in the mention list, shown as `@name` in the text. */
export interface Mention {
  userId: string;
  name: string;
}

export interface ChatOutgoing {
  body: string;
  /** null: nothing formatted (send as plain text). */
  formatted: string | null;
  mentions: string[];
}

const esc = (s: string) => s.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

/** A link only to the web or mail; anything else stays text. */
const SAFE_URL = /^(?:https?:\/\/|mailto:)[^\s"<>]+$/i;

export const mentionLink = (userId: string) => `https://matrix.to/#/${encodeURIComponent(userId).replace(/%40/g, "@").replace(/%3A/gi, ":")}`;

const MENTION_HREF = /^https:\/\/matrix\.to\/#\/([^/?#]+)(?:\?[^#]*)?$/i;
const USER_ID = /^@[^\s:]+:[^\s/]+$/;

/** The Matrix user a mention link (`https://matrix.to/#/@user:server`) points at, else null (rooms, events, other links). */
export function mentionTarget(href: string | null | undefined): string | null {
  const m = href ? MENTION_HREF.exec(href.trim()) : null;
  if (!m) return null;
  let id: string;
  try {
    id = decodeURIComponent(m[1]);
  } catch {
    return null;
  }
  return USER_ID.test(id) ? id : null;
}

/** Text that reads as a web address or a domain ("https://…", "www.…", "bank.example/login"). */
const ADDRESS_TEXT = /^(?:[a-z][a-z0-9+.-]*:\/\/|www\.)|^[^\s@/]+\.[a-z]{2,}(?:[:/?#]|$)/i;

/**
 * Whether a link's text can stand for a mention: a name or `@name`, not
 * something that reads as an address (a message can put a matrix.to link to
 * anyone behind "https://bank.example/login").
 */
export function mentionText(text: string | null | undefined): boolean {
  const t = (text ?? "").trim();
  return t !== "" && !ADDRESS_TEXT.test(t);
}

/** Placeholder characters (private use) that keep finished HTML out of later rules. */
const PH_OPEN = "";
const PH_CLOSE = "";

class Slots {
  private parts: string[] = [];
  put(html: string): string {
    this.parts.push(html);
    return `${PH_OPEN}${this.parts.length - 1}${PH_CLOSE}`;
  }
  fill(s: string): string {
    // Slots may hold slots (a mention in a link text): fill until none are left.
    let out = s;
    for (let i = 0; i < 4 && out.includes(PH_OPEN); i++) {
      out = out.replace(new RegExp(`${PH_OPEN}(\\d+)${PH_CLOSE}`, "g"), (_, n) => this.parts[Number(n)] ?? "");
    }
    return out;
  }
}

/** A mark around text: not inside a word, not around spaces (like Slack and WhatsApp). */
function markRe(mark: string): RegExp {
  const m = mark.replace(/[*~_]/g, (c) => `\\${c}`);
  return new RegExp(`(^|[\\s([{"'>\\u2014-])${m}(?!\\s)([^\\n]*?[^\\s\\\\])${m}(?=$|[\\s.,:;!?)\\]}"'<\\u2014-])`, "g");
}

function inline(text: string, allowed: Set<FormatKind>, slots: Slots, mentions: Mention[], used: Set<string>): string {
  let s = text;
  // Inline code first: nothing inside it is formatted.
  if (allowed.has("code")) s = s.replace(/`([^`\n]+)`/g, (_, code: string) => slots.put(`<code>${esc(code)}</code>`));
  // Mentions, the longest names first so "@Ann Lee" wins over "@Ann".
  for (const m of [...mentions].sort((a, b) => b.name.length - a.name.length)) {
    const token = `@${m.name}`;
    if (!s.includes(token)) continue;
    used.add(m.userId);
    if (!allowed.has("mention")) continue;
    s = s.split(token).join(slots.put(`<a href="${esc(mentionLink(m.userId))}">${esc(m.name)}</a>`));
  }
  if (allowed.has("link")) {
    s = s.replace(/\[([^\]\n]+)\]\(([^)\s]+)\)/g, (all, label: string, url: string) =>
      SAFE_URL.test(url) ? slots.put(`<a href="${esc(url)}">${esc(label)}</a>`) : all,
    );
  }
  s = esc(s);
  const wrap = (kind: FormatKind, marks: string[], tag: string) => {
    if (!allowed.has(kind)) return;
    for (const mark of marks) s = s.replace(markRe(mark), (_, pre: string, inner: string) => `${pre}${slots.put(`<${tag}>`)}${inner}${slots.put(`</${tag}>`)}`);
  };
  wrap("bold", ["**", "*"], "strong");
  wrap("strike", ["~~", "~"], "del");
  wrap("italic", ["_"], "em");
  return s;
}

type Block = { kind: "p" | "quote" | "ul" | "ol" | "pre"; lines: string[] };

const BULLET = /^\s*[-*•]\s+(.*)$/;
const NUMBERED = /^\s*\d{1,3}[.)]\s+(.*)$/;
const QUOTE = /^>\s?(.*)$/;

function blocks(text: string, allowed: Set<FormatKind>): Block[] {
  const out: Block[] = [];
  const lines = text.split("\n");
  const push = (kind: Block["kind"], line: string) => {
    const last = out[out.length - 1];
    if (last && last.kind === kind && kind !== "pre") last.lines.push(line);
    else out.push({ kind, lines: [line] });
  };
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (allowed.has("codeBlock") && line.trimStart().startsWith("```")) {
      // A fence: up to the closing one (or the end).
      const first = line.trimStart().slice(3);
      const body: string[] = [];
      let closed = false;
      // ```code``` on one line.
      if (first.endsWith("```") && first.length >= 3) {
        out.push({ kind: "pre", lines: [first.slice(0, -3)] });
        continue;
      }
      if (first.trim() && !/^[\w+-]+$/.test(first.trim())) body.push(first);
      for (i = i + 1; i < lines.length; i++) {
        const l = lines[i];
        if (l.trimEnd().endsWith("```")) {
          const rest = l.trimEnd().slice(0, -3);
          if (rest) body.push(rest);
          closed = true;
          break;
        }
        body.push(l);
      }
      if (!closed && body.length === 0) {
        push("p", line);
        continue;
      }
      out.push({ kind: "pre", lines: body });
      continue;
    }
    let m: RegExpMatchArray | null;
    if (allowed.has("quote") && (m = line.match(QUOTE))) push("quote", m[1]);
    else if (allowed.has("bulletList") && (m = line.match(BULLET))) push("ul", m[1]);
    else if (allowed.has("numberedList") && (m = line.match(NUMBERED))) push("ol", m[1]);
    else push("p", line);
  }
  return out;
}

/**
 * The message for a typed text: `formatted` only when something in it is
 * formatted, `mentions` the people still named in it.
 */
export function toMatrix(text: string, opts: { allowed?: Set<FormatKind>; mentions?: Mention[] } = {}): ChatOutgoing {
  const allowed = opts.allowed ?? new Set(FORMAT_KINDS);
  const mentions = opts.mentions ?? [];
  const slots = new Slots();
  const used = new Set<string>();
  const body = text.trim();
  const inl = (s: string) => inline(s, allowed, slots, mentions, used);
  const html = blocks(body, allowed)
    .map((b, i, all) => {
      switch (b.kind) {
        case "pre":
          return slots.put(`<pre><code>${esc(b.lines.join("\n"))}</code></pre>`);
        case "quote":
          return `<blockquote>${b.lines.map(inl).join("<br>")}</blockquote>`;
        case "ul":
          return `<ul>${b.lines.map((l) => `<li>${inl(l)}</li>`).join("")}</ul>`;
        case "ol":
          return `<ol>${b.lines.map((l) => `<li>${inl(l)}</li>`).join("")}</ol>`;
        default:
          // The empty line that ends a quote is not a line of its own: the quote ends its line.
          return (all[i - 1]?.kind === "quote" && b.lines[0] === "" ? b.lines.slice(1) : b.lines).map(inl).join("<br>");
      }
    })
    // Block elements end their own lines; paragraphs between them need nothing more.
    .join("");
  const filled = slots.fill(html);
  // Nothing formatted: the HTML is just the escaped text with line breaks.
  const plain = esc(body).split("\n").join("<br>");
  return { body, formatted: filled === plain ? null : filled, mentions: [...used] };
}

/** The text a stripped-down quote shows for a message (one line, no marks). */
export function quoteLine(text: string, max = 140): string {
  const one = text.replace(/\s+/g, " ").trim();
  return one.length > max ? `${one.slice(0, max - 1)}…` : one;
}

/**
 * Selected message text as a quote for the composer: each line after `> `
 * (an empty one as `>`), runs of empty lines kept to one, no empty lines at
 * the ends. Empty when nothing but space is selected.
 */
export function quoteBlock(text: string): string {
  const lines = text.replace(/\r\n?/g, "\n").replace(/\u00a0/g, " ").split("\n").map((l) => l.trimEnd());
  const kept = lines.filter((l, i) => l !== "" || (i > 0 && lines[i - 1] !== ""));
  while (kept.length && kept[0] === "") kept.shift();
  while (kept.length && kept[kept.length - 1] === "") kept.pop();
  return kept.map((l) => (l === "" ? ">" : `> ${l}`)).join("\n");
}

/** Edits the composer makes for a formatting button: the new text and selection. */
export interface TextEdit {
  text: string;
  start: number;
  end: number;
}

/** Wrap the selection in marks (or insert a pair to type between). */
export function wrapSelection(text: string, start: number, end: number, open: string, close = open): TextEdit {
  const sel = text.slice(start, end);
  // Already wrapped: unwrap.
  if (sel && text.slice(start - open.length, start) === open && text.slice(end, end + close.length) === close) {
    const next = text.slice(0, start - open.length) + sel + text.slice(end + close.length);
    return { text: next, start: start - open.length, end: end - open.length };
  }
  const next = text.slice(0, start) + open + sel + close + text.slice(end);
  return { text: next, start: start + open.length, end: end + open.length };
}

/** Put a prefix before every selected line (lists, quotes); numbered lists count up. */
export function prefixLines(text: string, start: number, end: number, prefix: (n: number) => string): TextEdit {
  const lineStart = text.lastIndexOf("\n", start - 1) + 1;
  const nl = text.indexOf("\n", end);
  const lineEnd = nl === -1 ? text.length : nl;
  const lines = text.slice(lineStart, lineEnd).split("\n");
  const all = lines.every((l, i) => l.startsWith(prefix(i + 1)));
  const changed = lines.map((l, i) => (all ? l.slice(prefix(i + 1).length) : prefix(i + 1) + l)).join("\n");
  const next = text.slice(0, lineStart) + changed + text.slice(lineEnd);
  const delta = changed.length - (lineEnd - lineStart);
  return { text: next, start: lines.length === 1 ? Math.max(lineStart, start + (all ? -prefix(1).length : prefix(1).length)) : lineStart, end: end + delta };
}

/** A fenced code block around the selection (on lines of its own). */
export function codeBlock(text: string, start: number, end: number): TextEdit {
  const before = start > 0 && text[start - 1] !== "\n" ? "\n" : "";
  const after = end < text.length && text[end] !== "\n" ? "\n" : "";
  const sel = text.slice(start, end);
  const open = `${before}\`\`\`\n`;
  const next = text.slice(0, start) + open + sel + "\n```" + after + text.slice(end);
  return { text: next, start: start + open.length, end: start + open.length + sel.length };
}

/** A link: the selection becomes its text, with the address to type selected. */
export function insertLink(text: string, start: number, end: number): TextEdit {
  const sel = text.slice(start, end);
  if (SAFE_URL.test(sel)) {
    const next = `${text.slice(0, start)}[](${sel})${text.slice(end)}`;
    return { text: next, start: start + 1, end: start + 1 };
  }
  const url = "https://";
  const next = `${text.slice(0, start)}[${sel}](${url})${text.slice(end)}`;
  const at = start + sel.length + 3;
  return { text: next, start: at, end: at + url.length };
}

/** The @-mention being typed at the cursor: its query and where it starts, or null. */
export function mentionAt(text: string, cursor: number): { query: string; start: number } | null {
  const before = text.slice(0, cursor);
  const m = before.match(/(^|\s)@([^\s@]{0,40})$/u);
  if (!m) return null;
  return { query: m[2], start: cursor - m[2].length - 1 };
}

/**
 * A message back into the composer's text (to edit it): its HTML's marks as typed (*bold*,
 * _italic_, ~strike~, `code`, ``` blocks, > quotes, - and 1. lists, [text](url) links) and its
 * mention pills as `@Name` with the people they name; without HTML the plain body. The reply
 * fallback (`<mx-reply>`) is left out.
 */
export function fromMatrix(body: string, formatted: string | null | undefined): { text: string; mentions: Mention[] } {
  if (!formatted || typeof DOMParser === "undefined") return { text: body, mentions: [] };
  const doc = new DOMParser().parseFromString(`<div>${formatted}</div>`, "text/html");
  const root = doc.body.firstElementChild;
  if (!root) return { text: body, mentions: [] };
  const mentions: Mention[] = [];
  const MENTION = /^https:\/\/matrix\.to\/#\/(@[^/?]+)/;

  const inline = (n: Node): string => {
    if (n.nodeType === Node.TEXT_NODE) return n.textContent ?? "";
    if (n.nodeType !== Node.ELEMENT_NODE) return "";
    const el = n as Element;
    const inner = () => Array.from(el.childNodes).map(inline).join("");
    switch (el.tagName.toLowerCase()) {
      case "mx-reply":
        return "";
      case "br":
        return "\n";
      case "strong":
      case "b":
        return `*${inner()}*`;
      case "em":
      case "i":
        return `_${inner()}_`;
      case "del":
      case "s":
      case "strike":
        return `~${inner()}~`;
      case "code":
        return `\`${el.textContent ?? ""}\``;
      case "a": {
        const href = el.getAttribute("href") ?? "";
        const text = inner();
        const m = href.match(MENTION);
        if (m) {
          let userId = m[1];
          try {
            userId = decodeURIComponent(userId);
          } catch {
            // As written.
          }
          const name = text.replace(/^@/, "");
          if (!mentions.some((x) => x.userId === userId)) mentions.push({ userId, name });
          return `@${name}`;
        }
        if (!href || href === text) return text;
        return `[${text}](${href})`;
      }
      default:
        return blockText(el);
    }
  };

  const lines = (s: string) => s.replace(/\n+$/, "").split("\n");

  const blockText = (el: Element): string => {
    const parts: string[] = [];
    let run = "";
    const flush = () => {
      if (run !== "") parts.push(run);
      run = "";
    };
    for (const n of Array.from(el.childNodes)) {
      const tag = n.nodeType === Node.ELEMENT_NODE ? (n as Element).tagName.toLowerCase() : "";
      switch (tag) {
        case "p":
        case "div":
          flush();
          parts.push(blockText(n as Element));
          break;
        case "pre":
          flush();
          parts.push("```\n" + ((n as Element).textContent ?? "").replace(/\n$/, "") + "\n```");
          break;
        case "blockquote":
          flush();
          parts.push(lines(blockText(n as Element)).map((l) => `> ${l}`).join("\n"));
          break;
        case "ul":
        case "ol": {
          flush();
          const items = Array.from((n as Element).children).filter((c) => c.tagName.toLowerCase() === "li");
          parts.push(items.map((li, i) => `${tag === "ol" ? `${i + 1}.` : "-"} ${blockText(li).replace(/\n/g, " ")}`).join("\n"));
          break;
        }
        default:
          run += inline(n);
      }
    }
    flush();
    return parts.join("\n");
  };

  const text = blockText(root).trim();
  return { text: text || body, mentions };
}

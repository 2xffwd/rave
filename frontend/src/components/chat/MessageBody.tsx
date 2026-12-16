"use client";

import { createContext, Fragment, type MouseEvent, type ReactNode, useContext, useMemo } from "react";
import { mentionTarget, mentionText } from "@/lib/chatFormat";
import { sanitizeChatHtml } from "@/lib/sanitize";
import { cn } from "@/lib/utils";

const LINK_CLASS = "text-blue-600 underline underline-offset-2 dark:text-blue-400";

/** Formatting for the few tags chat HTML keeps (lib/sanitize: sanitizeChatHtml). */
const HTML_CLASS = cn(
  "break-words [&_a]:text-blue-600 [&_a]:underline [&_a]:underline-offset-2 dark:[&_a]:text-blue-400",
  "[&_pre]:my-1 [&_pre]:max-w-full [&_pre]:whitespace-pre-wrap [&_pre]:break-words [&_pre]:rounded-md [&_pre]:bg-black/10 [&_pre]:p-2 [&_pre]:font-mono [&_pre]:text-xs dark:[&_pre]:bg-white/10",
  "[&_code]:font-mono [&_code]:text-[0.9em] [&_:not(pre)>code]:rounded [&_:not(pre)>code]:bg-black/10 [&_:not(pre)>code]:px-1 dark:[&_:not(pre)>code]:bg-white/10",
  "[&_blockquote]:border-l-2 [&_blockquote]:border-current/40 [&_blockquote]:pl-2 [&_blockquote]:opacity-90",
  "[&_ul]:list-disc [&_ul]:pl-5 [&_ol]:list-decimal [&_ol]:pl-5 [&_p]:my-0.5",
  // Bridged cards (Slack attachments): fields side by side, the footer small under them.
  "[&_table]:my-1 [&_td]:pb-1 [&_td]:pr-6 [&_td]:align-top [&_th]:pr-6 [&_th]:text-left",
  "[&_blockquote>sup]:mt-1 [&_blockquote>sup]:block [&_blockquote>sup]:align-baseline [&_blockquote>sup]:text-[0.75em] [&_blockquote>sup]:opacity-70",
  "[&_h1]:text-base [&_h1]:font-semibold [&_h2]:text-base [&_h2]:font-semibold [&_h3]:font-semibold [&_h4]:font-semibold [&_h5]:font-semibold [&_h6]:font-semibold",
);

/** What a click on a mention (a matrix.to link to a person) does: open the chat with them. Unset: the link opens. */
export const MentionContext = createContext<((userId: string, label: string) => void) | null>(null);

/**
 * A click on a link to a person in a message: handled by `onMention` (with
 * the link's text) instead of opening matrix.to, when the text reads as a
 * name rather than an address. Ctrl/Cmd/Shift-clicks and other buttons go
 * on to the link.
 */
export function mentionClick(e: MouseEvent, onMention: ((userId: string, label: string) => void) | null) {
  if (!onMention || e.button !== 0 || e.ctrlKey || e.metaKey || e.shiftKey || e.altKey) return;
  const link = (e.target as Element | null)?.closest?.("a");
  const userId = mentionTarget(link?.getAttribute("href"));
  const label = link?.textContent ?? "";
  if (!userId || !mentionText(label)) return;
  e.preventDefault();
  onMention(userId, label.trim());
}

/**
 * A chat message's text: its Matrix HTML when it has some (sanitized with a
 * strict allow-list), else the plain body with its line breaks. Mentions
 * open the chat with that person where a {@link MentionContext} says how.
 * `text` renders the plain body's text between its links (card references
 * in task comments, say); HTML bodies are shown as they are.
 */
export function MessageBody({ body, formatted, text }: { body: string; formatted?: string | null; text?: (plain: string) => ReactNode }) {
  const onMention = useContext(MentionContext);
  const html = useMemo(() => (formatted ? linkifyHtml(sanitizeChatHtml(formatted)) : null), [formatted]);
  // One object per text: React 19 writes the HTML again whenever this object is a new one, which
  // replaces the text and drops a selection in it on any re-render of the room.
  const inner = useMemo(() => (html === null ? null : { __html: html }), [html]);
  const linked = useMemo(() => {
    if (html !== null && html.trim() !== "") return null;
    const pieces = linkify(body);
    return text ? pieces.map((p, i) => (typeof p === "string" ? <Fragment key={`t${i}`}>{text(p)}</Fragment> : p)) : pieces;
  }, [html, body, text]);
  const onClick = (e: MouseEvent) => mentionClick(e, onMention);
  if (linked === null && inner !== null) {
    return <div className={HTML_CLASS} data-testid="chat-html" onClick={onClick} dangerouslySetInnerHTML={inner} />;
  }
  return (
    <div className="whitespace-pre-wrap break-words" onClick={onClick}>
      {linked}
    </div>
  );
}

/** Addresses longer than this are left as text (and cost nothing to trim). */
const MAX_URL = 2048;
const URL_RE = /\bhttps?:\/\/[^\s<>"]+/gi;
/** Punctuation that ends a sentence rather than the address. */
const TRAILING = /[.,;:!?)\]}'"]$/;

/** A text's web addresses: plain strings and the addresses found, in order. */
function urlPieces(text: string): (string | { url: string })[] {
  const out: (string | { url: string })[] = [];
  let last = 0;
  for (const m of text.matchAll(URL_RE)) {
    let url = m[0];
    if (url.length > MAX_URL) continue;
    // Drop sentence punctuation at the end, but keep a closing parenthesis
    // that belongs to the address, e.g. wiki/Foo_(bar). Counted once, then
    // kept as characters go.
    let open = 0;
    let close = 0;
    for (const ch of url) {
      if (ch === "(") open++;
      else if (ch === ")") close++;
    }
    while (TRAILING.test(url)) {
      const c = url[url.length - 1];
      if (c === ")" && open >= close) break;
      if (c === ")") close--;
      url = url.slice(0, -1);
    }
    const start = m.index;
    if (start > last) out.push(text.slice(last, start));
    out.push({ url });
    last = start + url.length;
  }
  if (last < text.length) out.push(text.slice(last));
  return out;
}

/** A plain body with its web addresses as links. */
export function linkify(text: string): ReactNode[] {
  let at = 0;
  return urlPieces(text).map((p) => {
    const key = at;
    if (typeof p === "string") {
      at += p.length;
      return p;
    }
    at += p.url.length;
    return (
      <a key={key} href={p.url} target="_blank" rel="noopener noreferrer" className={LINK_CLASS}>
        {p.url}
      </a>
    );
  });
}

/**
 * Sanitized chat HTML with the web addresses in its text as links too (a
 * formatted message, one with a list, say, often has them as plain text).
 * Text already in a link or in code stays as it is.
 */
export function linkifyHtml(html: string): string {
  if (!/https?:\/\//i.test(html) || typeof DOMParser === "undefined") return html;
  const doc = new DOMParser().parseFromString(`<body>${html}</body>`, "text/html");
  const walker = doc.createTreeWalker(doc.body, NodeFilter.SHOW_TEXT);
  const texts: Text[] = [];
  for (let n = walker.nextNode(); n; n = walker.nextNode()) {
    if (!(n.parentElement?.closest("a, code, pre")) && /https?:\/\//i.test(n.nodeValue ?? "")) texts.push(n as Text);
  }
  if (!texts.length) return html;
  for (const t of texts) {
    const pieces = urlPieces(t.nodeValue ?? "");
    if (!pieces.some((p) => typeof p !== "string")) continue;
    const frag = doc.createDocumentFragment();
    for (const p of pieces) {
      if (typeof p === "string") frag.append(p);
      else {
        const a = doc.createElement("a");
        a.href = p.url;
        a.target = "_blank";
        a.rel = "noopener noreferrer";
        a.textContent = p.url;
        frag.append(a);
      }
    }
    t.replaceWith(frag);
  }
  return doc.body.innerHTML;
}

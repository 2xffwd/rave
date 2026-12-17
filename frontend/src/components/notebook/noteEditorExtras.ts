/**
 * What the notes editor adds to the formatted editor: Mermaid blocks drawn
 * as their diagram (the source shown on request), and links that open:
 * Ctrl/Cmd+click on a link or a `[[Title]]` (marked as a link while typing)
 * opens it, and `linkTargetAt` tells the toolbar what the cursor is on.
 */
import { Extension } from "@tiptap/react";
import CodeBlock from "@tiptap/extension-code-block";
import type { Node as PMNode } from "@tiptap/pm/model";
import { Plugin, PluginKey, Selection, TextSelection, type EditorState } from "@tiptap/pm/state";
import { Decoration, DecorationSet, type EditorView } from "@tiptap/pm/view";
import { isDarkNow, onThemeChange, renderMermaid } from "@/lib/mermaid";

/** What a link in a note points at: an address (`note:<id>`, a web address …) or a `[[Title]]`. */
export type LinkTarget = { href: string } | { wiki: string };

const WIKI = /\[\[([^[\]\n|]{1,600})(?:\|[^[\]\n]{1,600})?\]\]/g;

/** A textblock's text with one character for each picture or line break (so offsets match positions). */
const blockText = (node: PMNode) => node.textBetween(0, node.content.size, undefined, "￼");

/** The link or `[[Title]]` at a position, if any. */
export function linkTargetAt(state: EditorState, pos: number): LinkTarget | null {
  const $pos = state.doc.resolve(pos);
  const marks = [...(state.doc.nodeAt(pos)?.marks ?? []), ...$pos.marks()];
  const link = marks.find((m) => m.type.name === "link");
  if (link?.attrs.href) return { href: String(link.attrs.href) };
  if (!$pos.parent.isTextblock) return null;
  const text = blockText($pos.parent);
  const at = $pos.parentOffset;
  for (const m of text.matchAll(WIKI)) {
    if (at >= m.index && at <= m.index + m[0].length) return { wiki: m[1].trim() };
  }
  return null;
}

function wikiDecorations(doc: PMNode): DecorationSet {
  const decos: Decoration[] = [];
  doc.descendants((node, pos) => {
    if (!node.isTextblock || node.type.name === "codeBlock") return true;
    const text = blockText(node);
    if (!text.includes("[[")) return false;
    for (const m of text.matchAll(WIKI)) {
      decos.push(Decoration.inline(pos + 1 + m.index, pos + 1 + m.index + m[0].length, { class: "note-wiki-link" }));
    }
    return false;
  });
  return DecorationSet.create(doc, decos);
}

/**
 * The event a Ctrl/Cmd+click or a middle click on a link sends from the
 * editor (bubbling; `detail`: the link and whether Shift was held, which
 * brings a new tab to the front).
 */
export const OPEN_LINK_EVENT = "note-open-link";

export interface OpenLinkDetail {
  target: LinkTarget;
  shift: boolean;
}

/** `[[Title]]` shown as a link; Ctrl/Cmd+click or a middle click on a link or one sends OPEN_LINK_EVENT. */
export const NoteLinks = Extension.create({
  name: "noteLinks",
  addProseMirrorPlugins() {
    const key = new PluginKey<DecorationSet>("noteLinks");
    return [
      new Plugin<DecorationSet>({
        key,
        state: {
          init: (_, state) => wikiDecorations(state.doc),
          apply: (tr, old) => (tr.docChanged ? wikiDecorations(tr.doc) : old),
        },
        props: {
          decorations: (state) => key.getState(state),
          handleClick(view, pos, event) {
            if (!(event.ctrlKey || event.metaKey) || event.button !== 0) return false;
            const target = linkTargetAt(view.state, pos);
            if (!target) return false;
            event.preventDefault();
            view.dom.dispatchEvent(new CustomEvent<OpenLinkDetail>(OPEN_LINK_EVENT, { detail: { target, shift: event.shiftKey }, bubbles: true }));
            return true;
          },
          handleDOMEvents: {
            // A middle click on a link: open it (in a new tab), not paste there (Linux) or scroll.
            mousedown(view, event) {
              if (event.button !== 1) return false;
              const at = view.posAtCoords({ left: event.clientX, top: event.clientY });
              const target = at ? linkTargetAt(view.state, at.pos) : null;
              if (!target) return false;
              event.preventDefault();
              view.dom.dispatchEvent(new CustomEvent<OpenLinkDetail>(OPEN_LINK_EVENT, { detail: { target, shift: event.shiftKey }, bubbles: true }));
              return true;
            },
          },
        },
      }),
    ];
  },
});

export interface MermaidLabels {
  editSource: string;
  hideSource: string;
  failed: string;
  diagram: string;
}

/**
 * The code block, with Mermaid blocks (```mermaid) drawn as their diagram
 * below an editable source that is hidden until asked for (and shown while
 * the diagram cannot be drawn). Other code blocks are as they are.
 */
export const MermaidCodeBlock = CodeBlock.extend<{ labels: MermaidLabels } & Record<string, unknown>>({
  addOptions() {
    return { ...this.parent?.(), labels: { editSource: "Edit source", hideSource: "Hide source", failed: "The diagram could not be drawn.", diagram: "Diagram" } } as never;
  },
  addNodeView() {
    const labels = (this.options as unknown as { labels: MermaidLabels }).labels;
    return ({ node }) => {
      const mermaid = (n: PMNode) => String(n.attrs.language ?? "").toLowerCase() === "mermaid";
      const pre = document.createElement("pre");
      const code = document.createElement("code");
      pre.appendChild(code);
      const lang = (n: PMNode) => (n.attrs.language ? `language-${n.attrs.language}` : "");
      code.className = lang(node);
      if (!mermaid(node)) {
        return {
          dom: pre,
          contentDOM: code,
          update: (next: PMNode) => {
            if (next.type !== node.type || mermaid(next)) return false;
            code.className = lang(next);
            return true;
          },
        };
      }
      const dom = document.createElement("div");
      dom.className = "note-mermaid";
      dom.setAttribute("data-source", "hidden");
      const bar = document.createElement("div");
      bar.className = "note-mermaid-bar";
      bar.contentEditable = "false";
      const toggle = document.createElement("button");
      toggle.type = "button";
      toggle.setAttribute("data-testid", "note-mermaid-source-toggle");
      bar.appendChild(toggle);
      const figure = document.createElement("figure");
      figure.contentEditable = "false";
      figure.setAttribute("role", "img");
      figure.setAttribute("aria-label", labels.diagram);
      figure.setAttribute("data-testid", "note-mermaid");
      dom.append(bar, pre, figure);
      let shown = false;
      let failed = false;
      const paint = () => {
        dom.setAttribute("data-source", shown || failed ? "shown" : "hidden");
        toggle.textContent = shown ? labels.hideSource : labels.editSource;
        toggle.hidden = failed;
      };
      toggle.addEventListener("mousedown", (e) => e.preventDefault());
      toggle.addEventListener("click", () => {
        shown = !shown;
        paint();
      });
      let source = "";
      let drawn = 0;
      const draw = (text: string) => {
        if (text === source) return;
        source = text;
        const mine = ++drawn;
        if (!text.trim()) {
          failed = true;
          figure.replaceChildren();
          paint();
          return;
        }
        renderMermaid(text, isDarkNow()).then(
          (svg) => {
            if (mine !== drawn) return;
            failed = false;
            figure.innerHTML = svg;
            paint();
          },
          () => {
            if (mine !== drawn) return;
            failed = true;
            figure.textContent = labels.failed;
            paint();
          },
        );
      };
      paint();
      draw(node.textContent);
      // Drawn in the theme's colours: drawn again when the app switches light/dark.
      const stopTheme = onThemeChange(() => {
        const again = source;
        source = "";
        draw(again);
      });
      let timer: ReturnType<typeof setTimeout> | undefined;
      return {
        dom,
        contentDOM: code,
        update: (next: PMNode) => {
          if (next.type !== node.type || !mermaid(next)) return false;
          clearTimeout(timer);
          timer = setTimeout(() => draw(next.textContent), 400);
          return true;
        },
        ignoreMutation: (m) => !code.contains(m.target),
        stopEvent: (e) => bar.contains(e.target as Node) || figure.contains(e.target as Node),
        destroy: () => {
          clearTimeout(timer);
          stopTheme();
        },
      };
    };
  },
});

interface FindState {
  query: string;
  current: number;
  hits: { from: number; to: number }[];
  decos: DecorationSet;
}

const findKey = new PluginKey<FindState>("noteFind");

function findHits(doc: PMNode, query: string): { from: number; to: number }[] {
  const hits: { from: number; to: number }[] = [];
  const q = query.toLocaleLowerCase();
  if (!q) return hits;
  doc.descendants((node, pos) => {
    if (!node.isTextblock) return true;
    const text = blockText(node).toLocaleLowerCase();
    for (let at = text.indexOf(q); at >= 0; at = text.indexOf(q, at + q.length)) hits.push({ from: pos + 1 + at, to: pos + 1 + at + q.length });
    return false;
  });
  return hits;
}

function findDecorations(doc: PMNode, hits: FindState["hits"], current: number): DecorationSet {
  return DecorationSet.create(
    doc,
    hits.map((h, i) => Decoration.inline(h.from, h.to, { class: i === current ? "note-find-hit note-find-current" : "note-find-hit" })),
  );
}

/** Find in the note (Ctrl+F): the hits marked, the current one scrolled to (`setFind`). */
export const NoteFind = Extension.create({
  name: "noteFind",
  addProseMirrorPlugins() {
    return [
      new Plugin<FindState>({
        key: findKey,
        state: {
          init: () => ({ query: "", current: 0, hits: [], decos: DecorationSet.empty }),
          apply(tr, prev, _old, state) {
            const meta = tr.getMeta(findKey) as { query: string; current: number } | undefined;
            if (!meta && !tr.docChanged) return prev;
            const query = meta?.query ?? prev.query;
            const hits = findHits(state.doc, query);
            const wanted = meta?.current ?? prev.current;
            const current = hits.length ? ((wanted % hits.length) + hits.length) % hits.length : 0;
            return { query, current, hits, decos: findDecorations(state.doc, hits, current) };
          },
        },
        props: { decorations: (state) => findKey.getState(state)?.decos },
      }),
    ];
  },
});

/** Find `query` in the editor, the `current`th hit shown; how many hits there are and which is shown. */
export function setFind(view: EditorView, query: string, current: number): { count: number; current: number } {
  view.dispatch(view.state.tr.setMeta(findKey, { query, current }));
  const st = findKey.getState(view.state);
  const hit = st?.hits[st.current];
  if (hit) {
    const { node } = view.domAtPos(hit.from);
    (node.nodeType === Node.TEXT_NODE ? node.parentElement : (node as Element))?.scrollIntoView?.({ block: "center" });
  }
  return { count: st?.hits.length ?? 0, current: st?.current ?? 0 };
}

/** Whether a top-level block holds text one types above by moving up (a paragraph or heading). */
const typedInto = (node: PMNode | null | undefined) => !!node && (node.type.name === "paragraph" || node.type.name === "heading");

/** A new empty paragraph at the top of the note, the cursor in it. */
function paragraphOnTop(view: EditorView): boolean {
  const { state } = view;
  const paragraph = state.schema.nodes.paragraph;
  if (!paragraph) return false;
  const tr = state.tr.insert(0, paragraph.create());
  tr.setSelection(TextSelection.create(tr.doc, 1)).scrollIntoView();
  view.dispatch(tr);
  view.focus();
  return true;
}

/**
 * Whether moving up from the cursor would leave the note at the top with no
 * text above to go to: at the very start of a first block that is a code
 * block, Mermaid diagram or table, or at the start of the block just below a
 * Mermaid diagram that is the first block (its source is hidden, so the
 * cursor cannot stop in it).
 */
export function atTopEdge(state: EditorState): boolean {
  const { selection, doc } = state;
  if (!selection.empty) return false;
  const first = doc.firstChild;
  if (!first || typedInto(first)) return false;
  const pos = selection.from;
  if (pos === Selection.atStart(doc).from) return true;
  const mermaidFirst = first.type.name === "codeBlock" && String(first.attrs.language ?? "").toLowerCase() === "mermaid";
  if (!mermaidFirst || doc.childCount < 2) return false;
  const second = Selection.findFrom(doc.resolve(first.nodeSize), 1, true);
  return !!second && second.from === pos;
}

/**
 * Text above a note that starts with a code block, a Mermaid diagram or a
 * table: moving up from its top (↑ or ←) adds an empty paragraph above it,
 * as does a click in the space above it.
 */
export const NoteTopEdge = Extension.create({
  name: "noteTopEdge",
  addKeyboardShortcuts() {
    const up = () => atTopEdge(this.editor.state) && paragraphOnTop(this.editor.view);
    return { ArrowUp: up, ArrowLeft: up };
  },
  addProseMirrorPlugins() {
    return [
      new Plugin({
        key: new PluginKey("noteTopEdge"),
        props: {
          handleDOMEvents: {
            mousedown: (view, event) => {
              const first = view.state.doc.firstChild;
              if (event.button !== 0 || event.target !== view.dom || !first || typedInto(first)) return false;
              const top = (view.nodeDOM(0) as HTMLElement | null)?.getBoundingClientRect().top;
              if (top === undefined || event.clientY >= top) return false;
              event.preventDefault();
              return paragraphOnTop(view);
            },
          },
        },
      }),
    ];
  },
});

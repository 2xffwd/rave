"use client";

/**
 * The notes editor's slash menu: `/` typed at the start of a paragraph or
 * after a space opens a menu of blocks to put there (headings, lists, a
 * quote, code, a Mermaid diagram, a table, a rule, a link to a note, a
 * picture); typing after the `/` filters it, ↑/↓ and Enter (or Tab) choose,
 * Escape closes it and leaves the `/` as typed. Only the notes editor has
 * it (mail's editor does not load the extension).
 */
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { Extension, type ChainedCommands, type Editor } from "@tiptap/react";
import { Plugin, PluginKey, type EditorState } from "@tiptap/pm/state";
import type { EditorView } from "@tiptap/pm/view";
import { FileSymlink, Heading1, Heading2, Heading3, Image as ImageIcon, List, ListChecks, ListOrdered, Minus, Quote, SquareCode, Table, Workflow } from "lucide-react";
import { fold } from "@/lib/globalSearch";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";

/** The menu open: where its `/` is and what was typed after it. */
export interface SlashState {
  from: number;
  query: string;
}

type SlashMeta = { open: number } | { close: true };

export const slashKey = new PluginKey<SlashState | null>("noteSlash");

/** The longest filter typed after the `/` before the menu gives up. */
const MAX_QUERY = 30;

/** Whether a `/` typed at `pos` opens the menu: in a paragraph, at its start or after a space. */
export function slashOpensAt(state: EditorState, pos: number): boolean {
  const $pos = state.doc.resolve(pos);
  if ($pos.parent.type.name !== "paragraph") return false;
  if ($pos.parentOffset === 0) return true;
  const before = $pos.parent.textBetween($pos.parentOffset - 1, $pos.parentOffset, undefined, "￼");
  return /\s/.test(before);
}

/** The menu's state for a `/` at `from`, or null when the cursor has left it (or it was deleted). */
export function slashAt(state: EditorState, from: number): SlashState | null {
  const { selection, doc } = state;
  if (!selection.empty || from < 0 || from >= doc.content.size) return null;
  const head = selection.from;
  if (head <= from || !doc.resolve(from).sameParent(selection.$from)) return null;
  if (doc.textBetween(from, from + 1) !== "/") return null;
  const query = doc.textBetween(from + 1, head, "\n", "￼");
  if (query.length > MAX_QUERY || /\s/.test(query)) return null;
  return { from, query };
}

/** The menu's key handling (↑/↓/Enter/Tab), by editor view; the menu component sets it. */
const keyHandlers = new WeakMap<EditorView, (e: KeyboardEvent) => boolean>();

/** Closes the menu (the `/` and what follows stay as typed). */
export function closeSlash(view: EditorView): void {
  view.dispatch(view.state.tr.setMeta(slashKey, { close: true } satisfies SlashMeta));
}

export const NoteSlash = Extension.create({
  name: "noteSlash",
  // Its keys come before the lists' and the editor's own (Enter in a list item picks from the menu).
  priority: 1000,
  addProseMirrorPlugins() {
    return [
      new Plugin<SlashState | null>({
        key: slashKey,
        state: {
          init: () => null,
          apply(tr, prev, _old, state) {
            const meta = tr.getMeta(slashKey) as SlashMeta | undefined;
            if (meta && "close" in meta) return null;
            const from = meta && "open" in meta ? meta.open : prev ? tr.mapping.map(prev.from) : null;
            return from === null ? null : slashAt(state, from);
          },
        },
        props: {
          // Only a `/` typed opens it (not the cursor moving after one already in the text).
          handleTextInput(view, from, to, text) {
            if (text !== "/" || from !== to || !slashOpensAt(view.state, from)) return false;
            view.dispatch(view.state.tr.insertText("/", from, to).setMeta(slashKey, { open: from } satisfies SlashMeta));
            return true;
          },
          handleKeyDown(view, event) {
            if (!slashKey.getState(view.state)) return false;
            if (event.key === "Escape") {
              closeSlash(view);
              return true;
            }
            return keyHandlers.get(view)?.(event) ?? false;
          },
        },
      }),
    ];
  },
});

/** A choice of the menu: what it is called, other words that find it, and what it does where the `/` was. */
export interface SlashItem {
  id: string;
  label: string;
  keywords: string;
  icon: ReactNode;
  /** Runs on the editor with the `/…` already taken out. */
  run: (chain: ChainedCommands) => void;
}

/** The items a filter finds, in the menu's order: a word of the label or a keyword starts with it. */
export function filterSlashItems(items: readonly SlashItem[], query: string): SlashItem[] {
  const q = fold(query.trim());
  if (!q) return [...items];
  return items.filter((it) => fold(`${it.label} ${it.keywords}`).split(/[^\p{L}\p{N}]+/u).some((w) => w.startsWith(q)) || fold(it.label).includes(q));
}

/** The menu's items: headings 1–3, lists, quote, code, Mermaid, table, rule, a link to a note, a picture (with uploads). */
export function useSlashItems({ onLinkNote, onImage }: { onLinkNote: () => void; onImage: (() => void) | null }): SlashItem[] {
  const t = useTranslations("notes.editor");
  const tc = useTranslations("compose.editor");
  return useMemo(() => {
    const icon = (I: typeof List) => <I className="size-4" />;
    const items: SlashItem[] = [
      { id: "h1", label: t("headingLevel", { level: 1 }), keywords: "h1 heading title", icon: icon(Heading1), run: (c) => c.setHeading({ level: 1 }).run() },
      { id: "h2", label: t("headingLevel", { level: 2 }), keywords: "h2 heading subtitle", icon: icon(Heading2), run: (c) => c.setHeading({ level: 2 }).run() },
      { id: "h3", label: t("headingLevel", { level: 3 }), keywords: "h3 heading", icon: icon(Heading3), run: (c) => c.setHeading({ level: 3 }).run() },
      { id: "bulletList", label: tc("bulletList"), keywords: "ul bullet list unordered", icon: icon(List), run: (c) => c.toggleBulletList().run() },
      { id: "orderedList", label: tc("orderedList"), keywords: "ol numbered ordered list", icon: icon(ListOrdered), run: (c) => c.toggleOrderedList().run() },
      { id: "checklist", label: tc("checklist"), keywords: "todo task checkbox check list", icon: icon(ListChecks), run: (c) => c.toggleTaskList().run() },
      { id: "quote", label: t("quote"), keywords: "blockquote citation", icon: icon(Quote), run: (c) => c.toggleBlockquote().run() },
      { id: "codeBlock", label: tc("codeBlock"), keywords: "code pre snippet", icon: icon(SquareCode), run: (c) => c.setCodeBlock().run() },
      { id: "mermaid", label: t("slash.mermaid"), keywords: "mermaid diagram chart flowchart graph", icon: icon(Workflow), run: (c) => c.setCodeBlock({ language: "mermaid" }).run() },
      { id: "table", label: t("table"), keywords: "table grid", icon: icon(Table), run: (c) => c.insertTable({ rows: 3, cols: 3, withHeaderRow: true }).run() },
      { id: "rule", label: t("horizontalRule"), keywords: "hr rule divider line separator", icon: icon(Minus), run: (c) => c.setHorizontalRule().run() },
      {
        id: "noteLink",
        label: t("slash.noteLink"),
        keywords: "link note wiki reference",
        icon: icon(FileSymlink),
        run: (c) => {
          c.run();
          onLinkNote();
        },
      },
    ];
    if (onImage) {
      items.push({
        id: "image",
        label: tc("insertImage"),
        keywords: "image picture photo upload",
        icon: icon(ImageIcon),
        run: (c) => {
          c.run();
          onImage();
        },
      });
    }
    return items;
  }, [t, tc, onLinkNote, onImage]);
}

/** The menu, below the `/` (above it when there is no room below), while the editor has one open. */
export function SlashMenu({ editor, items }: { editor: Editor; items: SlashItem[] }) {
  const t = useTranslations("notes.editor");
  const [state, setState] = useState<SlashState | null>(null);
  const [cursor, setCursor] = useState(0);
  const [lastQuery, setLastQuery] = useState<string | null>(null);

  useEffect(() => {
    const update = () => setState(editor.isDestroyed ? null : (slashKey.getState(editor.state) ?? null));
    update();
    editor.on("transaction", update);
    return () => {
      editor.off("transaction", update);
    };
  }, [editor]);

  const shown = useMemo(() => (state ? filterSlashItems(items, state.query) : []), [items, state]);
  // A new filter starts at the first item.
  if ((state?.query ?? null) !== lastQuery) {
    setLastQuery(state?.query ?? null);
    setCursor(0);
  }
  const at = Math.min(cursor, Math.max(0, shown.length - 1));

  const choose = (item: SlashItem) => {
    const st = slashKey.getState(editor.state);
    if (!st) return;
    item.run(editor.chain().focus().deleteRange({ from: st.from, to: editor.state.selection.from }));
  };

  // The keys while it is open (the plugin asks; Escape it handles itself).
  useEffect(() => {
    if (!state) return;
    const view = editor.view;
    keyHandlers.set(view, (e) => {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        if (shown.length) setCursor((at + (e.key === "ArrowDown" ? 1 : -1) + shown.length) % shown.length);
        return true;
      }
      if (e.key === "Enter" || e.key === "Tab") {
        if (!shown[at]) {
          // Nothing found: the menu goes and the key does what it does.
          closeSlash(view);
          return false;
        }
        choose(shown[at]);
        return true;
      }
      return false;
    });
    return () => {
      keyHandlers.delete(view);
    };
  });

  if (!state || editor.isDestroyed) return null;
  let coords: { left: number; top: number; bottom: number };
  try {
    coords = editor.view.coordsAtPos(state.from);
  } catch {
    // No layout to measure (the editor going away): below the editor's top.
    const r = editor.view.dom.getBoundingClientRect();
    coords = { left: r.left, top: r.top, bottom: r.top };
  }
  const height = 320;
  const below = typeof window === "undefined" || coords.bottom + height + 8 < window.innerHeight;
  const left = typeof window === "undefined" ? coords.left : Math.max(8, Math.min(coords.left, window.innerWidth - 272));
  return createPortal(
    <div
      role="listbox"
      aria-label={t("slash.title")}
      className="fixed z-50 max-h-80 w-64 overflow-y-auto rounded-md border border-border bg-popover p-1 text-popover-foreground shadow-md"
      style={below ? { left, top: coords.bottom + 4 } : { left, bottom: window.innerHeight - coords.top + 4 }}
      // The editor keeps the focus (and its cursor) while the mouse picks.
      onMouseDown={(e) => e.preventDefault()}
      data-testid="note-slash-menu"
    >
      {shown.length === 0 ? (
        <p className="px-2 py-1.5 text-sm text-muted-foreground">{t("slash.none")}</p>
      ) : (
        shown.map((item, i) => (
          <div
            key={item.id}
            role="option"
            aria-selected={i === at}
            className={cn("flex cursor-pointer items-center gap-2 rounded px-2 py-1.5 text-sm", i === at && "bg-accent text-accent-foreground")}
            onMouseMove={() => i !== at && setCursor(i)}
            onClick={() => choose(item)}
            ref={(el) => {
              if (i === at) el?.scrollIntoView?.({ block: "nearest" });
            }}
            data-testid={`note-slash-${item.id}`}
          >
            <span className="text-muted-foreground">{item.icon}</span>
            {item.label}
          </div>
        ))
      )}
    </div>,
    document.body,
  );
}

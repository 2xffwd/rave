"use client";

import { useEffect, useRef, useState, type ReactNode } from "react";
import { EditorContent, useEditor, useEditorState, type Editor } from "@tiptap/react";
import { TaskItem } from "@tiptap/extension-list";
import { Bold, Code, Italic, Link as LinkIcon, List, ListChecks, ListOrdered } from "lucide-react";
import { toast } from "sonner";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { useUiStore } from "@/stores/useUiStore";
import { LinkDialog } from "@/components/mail/LinkDialog";
import { isSafeHref, isTickOnly, notesBaseExtensions, NotesText, parseNotes, pasteNotesText, tickNotes } from "./notesMarkdown";

const boxClass =
  "w-full rounded-md border border-input bg-background text-sm outline-none dark:bg-input/30";

function ToolButton({ label, active, onClick, children }: { label: string; active?: boolean; onClick: () => void; children: ReactNode }) {
  return (
    <button
      type="button"
      title={label}
      aria-label={label}
      aria-pressed={active}
      // The editor keeps its selection: the button does not take the focus.
      onMouseDown={(e) => e.preventDefault()}
      onClick={onClick}
      className={cn(
        "rounded p-1 text-muted-foreground transition-colors hover:bg-accent hover:text-foreground",
        active && "bg-accent text-foreground",
      )}
    >
      {children}
    </button>
  );
}

/**
 * Checklist items whose boxes are disabled in read-only notes, labelled by
 * `label`. Notes shown (not edited) whose task can be changed keep them
 * tickable (`tickable`): a tick changes the item as an edit would.
 */
function checklistItem(label: (item: string) => string, tickable: boolean) {
  return TaskItem.extend({
    addNodeView() {
      const parent = this.parent?.();
      if (!parent) return null;
      return (props) => {
        const view = parent(props);
        const box = (view.dom as HTMLElement).querySelector("input[type=checkbox]");
        if (box instanceof HTMLInputElement) {
          box.disabled = !props.editor.isEditable && !tickable;
          box.setAttribute("aria-label", label(props.node.textContent));
          box.addEventListener("change", () => {
            if (props.editor.isEditable || !tickable || typeof props.getPos !== "function") return;
            const pos = props.getPos();
            if (typeof pos !== "number") return;
            const { state } = props.editor.view;
            const node = state.doc.nodeAt(pos);
            if (!node) return;
            props.editor.view.dispatch(state.tr.setNodeMarkup(pos, undefined, { ...node.attrs, checked: box.checked }));
          });
        }
        return view;
      };
    },
  }).configure({ nested: true, a11y: { checkboxLabel: (node) => label(node.textContent) }, onReadOnlyChecked: () => tickable });
}

/**
 * A task's notes: Markdown shown formatted (bold, lists, checklists, links,
 * code), with a switch to the Markdown text itself (remembered in the
 * browser). `value` is the stored text; a note opened and left alone keeps
 * its text exactly. Ticking a checklist box calls `onTick` with the new text
 * (the task saves it at once). Read-only notes are shown, not edited; with
 * `tickable` their checklist can still be ticked (the panel's view mode).
 */
export function NotesEditor({
  id,
  labelId,
  value,
  readOnly,
  onChange,
  onTick,
  tickable = false,
  autoFocus = false,
  plain = false,
}: {
  id: string;
  labelId: string;
  value: string;
  readOnly: boolean;
  onChange: (text: string) => void;
  onTick?: (text: string) => void;
  tickable?: boolean;
  /** Put the cursor at the end of the notes when it opens. */
  autoFocus?: boolean;
  /** Shown as text on the page, without the field's box (read-only). */
  plain?: boolean;
}) {
  const t = useTranslations("tasks.notesEditor");
  const raw = useUiStore((s) => s.taskNotesRaw) && !readOnly;
  const setRaw = useUiStore((s) => s.setTaskNotesRaw);
  const text = useRef(new NotesText());
  // The text last given to onChange (or loaded): a new `value` from outside (Cancel, the Markdown text) is loaded.
  const last = useRef(value);
  const loading = useRef(false);
  const onChangeRef = useRef(onChange);
  const onTickRef = useRef(onTick);
  useEffect(() => {
    onChangeRef.current = onChange;
    onTickRef.current = onTick;
  });

  // Made once: the panel shows its notes and edits them in separate editors, so `tickable` stays as it was.
  const [extensions] = useState(() => notesBaseExtensions(checklistItem((item) => t("checkItem", { item }), tickable)));
  const [initial] = useState(() => parseNotes(value));
  const editor = useEditor({
    immediatelyRender: true,
    editable: !readOnly,
    autofocus: autoFocus && !readOnly ? "end" : false,
    extensions,
    content: initial,
    onUpdate: ({ editor: e, transaction }) => {
      if (loading.current) return;
      const doc = e.getJSON();
      let next = text.current.next(doc);
      const tick = isTickOnly(transaction.before, transaction.doc);
      if (tick) {
        // Only the boxes changed: change them in the text, rather than writing out the content (which would
        // lose what the editor cannot hold, such as tables and images, in someone else's note).
        const ticked = tickNotes(last.current, doc);
        if (ticked !== null) {
          next = ticked;
          text.current.load(ticked, doc);
        }
      }
      if (next !== last.current) {
        last.current = next;
        onChangeRef.current(next);
      }
      if (tick) onTickRef.current?.(next);
    },
    editorProps: {
      attributes: {
        id,
        "aria-labelledby": labelId,
        "aria-multiline": "true",
        "data-testid": "task-notes",
        class: cn("task-notes min-h-[7.5rem] px-2 py-1.5 outline-none", readOnly && "min-h-0"),
      },
      handlePaste: (view, event) => pasteNotesText(view, event),
      handleClick: (_view, _pos, event) => {
        // Ctrl/Cmd+click opens a link (a plain click places the cursor); read-only notes open links as links do.
        if (!(event.ctrlKey || event.metaKey)) return false;
        const a = (event.target as HTMLElement | null)?.closest("a");
        const href = a?.getAttribute("href");
        if (!isSafeHref(href)) return false;
        window.open(href!, "_blank", "noopener,noreferrer");
        return true;
      },
    },
  });

  // The text the content was read from, for "unchanged" (once the editor has the content).
  useEffect(() => {
    if (editor) text.current.load(last.current, editor.getJSON());
  }, [editor]);

  // A value from outside (Cancel, the Markdown text, the task saved elsewhere) replaces the content.
  useEffect(() => {
    if (!editor || raw || value === last.current) return;
    loading.current = true;
    editor.commands.setContent(parseNotes(value), { emitUpdate: false });
    loading.current = false;
    text.current.load(value, editor.getJSON());
    last.current = value;
  }, [editor, raw, value]);

  const active = useEditorState({
    editor,
    selector: ({ editor: e }: { editor: Editor | null }) =>
      e
        ? {
            bold: e.isActive("bold"),
            italic: e.isActive("italic"),
            bulletList: e.isActive("bulletList"),
            orderedList: e.isActive("orderedList"),
            taskList: e.isActive("taskList"),
            link: e.isActive("link"),
            href: e.isActive("link") ? String(e.getAttributes("link").href ?? "") : "",
            code: e.isActive("code"),
          }
        : null,
  });

  // The address is asked in Rave's link dialog (prefilled for a link, with Remove link).
  const [linkPrompt, setLinkPrompt] = useState<string | null>(null);
  const toggleLink = () => {
    if (!editor) return;
    setLinkPrompt(editor.isActive("link") ? String(editor.getAttributes("link").href ?? "") : "");
  };
  const applyLink = (answer: string | null) => {
    setLinkPrompt(null);
    if (!editor) return;
    if (answer === null) {
      editor.commands.focus();
      return;
    }
    if (answer === "") {
      editor.chain().focus().extendMarkRange("link").unsetLink().run();
      return;
    }
    const input = answer.trim();
    const href = /^[a-z][a-z0-9+.-]*:/i.test(input) ? input : input.includes("@") && !input.includes("/") ? `mailto:${input}` : `https://${input}`;
    if (!isSafeHref(href)) {
      toast.error(t("linkInvalid"));
      return;
    }
    if (editor.state.selection.empty && !editor.isActive("link")) {
      editor.chain().focus().insertContent({ type: "text", text: input, marks: [{ type: "link", attrs: { href } }] }).run();
    } else {
      editor.chain().focus().extendMarkRange("link").setLink({ href }).run();
    }
  };

  if (readOnly) {
    return (
      <div className={cn(plain ? "-mx-2 text-sm" : cn(boxClass, "opacity-80"))}>
        <EditorContent editor={editor} />
      </div>
    );
  }

  return (
    <div className={cn(boxClass, "focus-within:border-ring focus-within:ring-[3px] focus-within:ring-ring/50")}>
      <div role="toolbar" aria-label={t("toolbar")} className="flex flex-wrap items-center gap-0.5 border-b border-border px-1 py-0.5">
        {!raw && editor && (
          <>
            <ToolButton label={t("bold")} active={active?.bold} onClick={() => editor.chain().focus().toggleBold().run()}>
              <Bold className="size-3.5" />
            </ToolButton>
            <ToolButton label={t("italic")} active={active?.italic} onClick={() => editor.chain().focus().toggleItalic().run()}>
              <Italic className="size-3.5" />
            </ToolButton>
            <ToolButton label={t("bulletList")} active={active?.bulletList} onClick={() => editor.chain().focus().toggleBulletList().run()}>
              <List className="size-3.5" />
            </ToolButton>
            <ToolButton label={t("orderedList")} active={active?.orderedList} onClick={() => editor.chain().focus().toggleOrderedList().run()}>
              <ListOrdered className="size-3.5" />
            </ToolButton>
            <ToolButton label={t("checklist")} active={active?.taskList} onClick={() => editor.chain().focus().toggleTaskList().run()}>
              <ListChecks className="size-3.5" />
            </ToolButton>
            <ToolButton label={t("link")} active={active?.link} onClick={toggleLink}>
              <LinkIcon className="size-3.5" />
            </ToolButton>
            <ToolButton label={t("code")} active={active?.code} onClick={() => editor.chain().focus().toggleCode().run()}>
              <Code className="size-3.5" />
            </ToolButton>
          </>
        )}
        <span className="flex-1" />
        <button
          type="button"
          title={t("markdownHint")}
          aria-pressed={raw}
          onClick={() => setRaw(!raw)}
          className={cn(
            "rounded px-1.5 py-0.5 text-[11px] font-medium text-muted-foreground transition-colors hover:bg-accent hover:text-foreground",
            raw && "bg-accent text-foreground",
          )}
          data-testid="task-notes-raw"
        >
          {t("markdown")}
        </button>
      </div>
      {raw ? (
        <textarea
          id={id}
          aria-labelledby={labelId}
          value={value}
          rows={8}
          onChange={(e) => onChange(e.target.value)}
          className="block w-full resize-y bg-transparent px-2 py-1.5 font-mono text-[13px] outline-none"
          data-testid="task-notes-markdown"
        />
      ) : (
        <EditorContent editor={editor} />
      )}
      {!raw && active?.link && isSafeHref(active.href) && (
        // The link at the cursor: open it (a plain click in the text places the cursor) or change it.
        <div className="flex items-center gap-2 border-t border-border px-2 py-1 text-xs" data-testid="task-notes-linkbar">
          <LinkIcon className="size-3 shrink-0 text-muted-foreground" aria-hidden />
          <a
            href={active.href}
            target="_blank"
            rel="noopener noreferrer"
            title={t("openLink")}
            className="min-w-0 flex-1 truncate text-primary underline underline-offset-2 hover:opacity-80"
          >
            {active.href}
          </a>
          <button type="button" onClick={toggleLink} className="shrink-0 rounded px-1.5 py-0.5 text-muted-foreground hover:bg-accent hover:text-foreground">
            {t("editLink")}
          </button>
        </div>
      )}
      {linkPrompt !== null && <LinkDialog current={linkPrompt} onDone={applyLink} />}
    </div>
  );
}

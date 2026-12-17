"use client";

import { useState, type ReactNode } from "react";
import { DropdownMenu } from "radix-ui";
import { useEditorState, type Editor } from "@tiptap/react";
import {
  Baseline,
  Bold,
  Check,
  ChevronDown,
  ChevronRight,
  Code,
  Eraser,
  ExternalLink,
  FolderOpen,
  Highlighter,
  IndentDecrease,
  IndentIncrease,
  Italic,
  Link as LinkIcon,
  List,
  ListChecks,
  ListOrdered,
  Minus,
  MoreHorizontal,
  PaintbrushVertical,
  Quote,
  Redo,
  SquareCode,
  Strikethrough,
  Table as TableIcon,
  Underline as UnderlineIcon,
  Undo,
} from "lucide-react";
import { ToolbarButton, type NotesToolbarParts } from "@/components/mail/RichTextEditor";
import { useTranslations } from "@/lib/i18n";
import { useIsMobile } from "@/hooks/useIsMobile";
import { cn } from "@/lib/utils";

/** Text colours offered (real colours that read in both themes; never a theme's grey). */
export const TEXT_COLOURS = [
  ["red", "#e03131"],
  ["orange", "#e8590c"],
  ["yellow", "#f08c00"],
  ["green", "#2f9e44"],
  ["teal", "#0c8599"],
  ["blue", "#1971c2"],
  ["purple", "#7048e8"],
  ["pink", "#c2255c"],
  ["grey", "#868e96"],
] as const;

/** Highlight colours offered (light, with dark text over them). */
export const HIGHLIGHTS = [
  ["yellow", "#ffec99"],
  ["green", "#b2f2bb"],
  ["blue", "#a5d8ff"],
  ["red", "#ffc9c9"],
  ["purple", "#d0bfff"],
  ["orange", "#ffd8a8"],
] as const;

const item =
  "flex cursor-pointer items-center gap-2 rounded px-2 py-1.5 text-sm outline-none data-[highlighted]:bg-accent data-[disabled]:pointer-events-none data-[disabled]:opacity-40";
const content = "z-50 min-w-44 rounded-md border border-border bg-popover p-1 shadow-md";

/** A toolbar button opening a menu (the editor keeps its selection meanwhile). */
function MenuButton({ title, active, children, menu, testId }: { title: string; active?: boolean; children: ReactNode; menu: ReactNode; testId?: string }) {
  return (
    <DropdownMenu.Root modal={false}>
      <DropdownMenu.Trigger asChild>
        <button
          type="button"
          title={title}
          aria-label={title}
          onMouseDown={(e) => e.preventDefault()}
          data-testid={testId}
          className={cn(
            "flex items-center rounded p-1.5 text-muted-foreground transition-colors hover:bg-accent hover:text-foreground data-[state=open]:bg-accent",
            active && "bg-accent text-foreground",
          )}
        >
          {children}
          <ChevronDown className="ml-0.5 size-3" />
        </button>
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content align="start" sideOffset={4} className={content} onCloseAutoFocus={(e) => e.preventDefault()}>
          {menu}
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

const Sep = () => <div className="mx-1 h-4 w-px shrink-0 bg-border" />;

/**
 * The code block languages offered, as Markdown fences name them (```js);
 * Mermaid draws a diagram. Another name can be typed under *Other*.
 */
export const CODE_LANGUAGES: readonly (readonly [string, string])[] = [
  ["mermaid", "Mermaid"],
  ["bash", "Bash"],
  ["c", "C"],
  ["cpp", "C++"],
  ["csharp", "C#"],
  ["css", "CSS"],
  ["diff", "Diff"],
  ["dockerfile", "Dockerfile"],
  ["go", "Go"],
  ["html", "HTML"],
  ["ini", "INI"],
  ["java", "Java"],
  ["javascript", "JavaScript"],
  ["json", "JSON"],
  ["kotlin", "Kotlin"],
  ["lua", "Lua"],
  ["markdown", "Markdown"],
  ["php", "PHP"],
  ["powershell", "PowerShell"],
  ["python", "Python"],
  ["ruby", "Ruby"],
  ["rust", "Rust"],
  ["sql", "SQL"],
  ["swift", "Swift"],
  ["toml", "TOML"],
  ["typescript", "TypeScript"],
  ["xml", "XML"],
  ["yaml", "YAML"],
];

/** Short names fences often use, by the language they name. */
const LANGUAGE_ALIASES: Record<string, string> = {
  js: "javascript", ts: "typescript", py: "python", sh: "bash", shell: "bash", zsh: "bash",
  yml: "yaml", md: "markdown", rs: "rust", "c++": "cpp", cs: "csharp", "c#": "csharp", ps1: "powershell",
};

/** A language name as a fence keeps it: letters, digits and + # . - only. */
const cleanLanguage = (v: string) => v.trim().replace(/[^\w+#.-]/g, "");

/**
 * The code block's language as a dropdown: plain text, the common languages
 * and a field for another. The block changes once per choice, not on each
 * key typed (a Mermaid block is drawn anew when its language changes).
 */
function CodeLanguageMenu({ value, onChange }: { value: string; onChange: (language: string | null) => void }) {
  const t = useTranslations("notes.editor");
  const [other, setOther] = useState("");
  const lower = value.toLowerCase();
  const canonical = LANGUAGE_ALIASES[lower] ?? lower;
  const known = CODE_LANGUAGES.find(([id]) => id === canonical);
  const label = value ? (known?.[1] ?? value) : t("codePlain");
  const choose = (language: string | null) => {
    setOther("");
    onChange(language);
  };
  return (
    <DropdownMenu.Root modal={false} onOpenChange={(open) => !open && setOther("")}>
      <DropdownMenu.Trigger asChild>
        <button
          type="button"
          title={t("codeLanguage")}
          aria-label={`${t("codeLanguage")}: ${label}`}
          onMouseDown={(e) => e.preventDefault()}
          data-testid="note-code-language"
          className="ml-1 flex h-7 items-center gap-1 rounded border border-border px-2 text-xs text-foreground hover:bg-accent data-[state=open]:bg-accent"
        >
          <span className="max-w-28 truncate">{label}</span>
          <ChevronDown className="size-3 shrink-0" />
        </button>
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content
          align="start"
          sideOffset={4}
          className={cn(content, "max-h-[min(24rem,var(--radix-dropdown-menu-content-available-height))] overflow-y-auto")}
          onCloseAutoFocus={(e) => e.preventDefault()}
        >
          {[[null, t("codePlain")] as const, ...CODE_LANGUAGES].map(([id, name]) => {
            const selected = (id ?? "") === canonical;
            return (
              <DropdownMenu.Item key={id ?? ""} className={item} onSelect={() => choose(id)} data-testid={`note-code-language-${id ?? "plain"}`}>
                <Check className={cn("size-4", !selected && "invisible")} />
                {name}
              </DropdownMenu.Item>
            );
          })}
          {value && !known && (
            <DropdownMenu.Item className={item} onSelect={() => choose(value)}>
              <Check className="size-4" />
              {value}
            </DropdownMenu.Item>
          )}
          <DropdownMenu.Separator className="my-1 h-px bg-border" />
          <form
            className="px-1 pb-0.5"
            onSubmit={(e) => {
              e.preventDefault();
              const v = cleanLanguage(other);
              if (v) choose(v);
            }}
          >
            <input
              className="h-7 w-full rounded border border-border bg-transparent px-2 text-xs outline-none focus:border-ring"
              placeholder={t("codeLanguageOther")}
              aria-label={t("codeLanguageOther")}
              value={other}
              onChange={(e) => setOther(e.target.value)}
              // Typing here is not the menu's type-to-select.
              onKeyDown={(e) => e.key !== "Escape" && e.stopPropagation()}
              data-testid="note-code-language-other"
            />
          </form>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

/** What the cursor is on: for the toolbar's active states and what it may do. */
function useToolbarState(editor: Editor) {
  return useEditorState({
    editor,
    selector: ({ editor: e }) => ({
      block: e.isActive("heading", { level: 1 })
        ? "h1"
        : e.isActive("heading", { level: 2 })
          ? "h2"
          : e.isActive("heading", { level: 3 })
            ? "h3"
            : e.isActive("heading", { level: 4 })
              ? "h4"
              : "p",
      bold: e.isActive("bold"),
      italic: e.isActive("italic"),
      underline: e.isActive("underline"),
      strike: e.isActive("strike"),
      code: e.isActive("code"),
      color: (e.getAttributes("textStyle").color as string | undefined) ?? null,
      highlight: e.isActive("highlight"),
      link: e.isActive("link"),
      bulletList: e.isActive("bulletList"),
      orderedList: e.isActive("orderedList"),
      taskList: e.isActive("taskList"),
      quote: e.isActive("blockquote"),
      codeBlock: e.isActive("codeBlock"),
      language: (e.getAttributes("codeBlock").language as string | undefined) ?? "",
      table: e.isActive("table"),
      canSink: e.can().sinkListItem("listItem") || e.can().sinkListItem("taskItem"),
      canLift: e.can().liftListItem("listItem") || e.can().liftListItem("taskItem"),
      canMerge: e.can().mergeCells(),
      canSplit: e.can().splitCell(),
      canUndo: e.can().undo(),
      canRedo: e.can().redo(),
    }),
  });
}

/**
 * The notes editor's toolbar: text style, bold, italic, underline, colour,
 * highlight, lists, links, pictures, tables, and (in the ⋯ menu when the
 * pane is narrow) strikethrough, inline code, indent, quote, code block,
 * rule. `openLink`: the link the cursor is in, to open. `onInsertFile`:
 * *Insert from Files* (null when Files is off).
 */
export function NoteToolbar({
  editor,
  parts,
  openLink,
  onInsertFile = null,
}: {
  editor: Editor;
  parts: NotesToolbarParts;
  openLink: { label: string; open: () => void } | null;
  onInsertFile?: (() => void) | null;
}) {
  const t = useTranslations("notes.editor");
  const tc = useTranslations("compose.editor");
  const s = useToolbarState(editor);
  const isPhone = useIsMobile();
  if (!s) return null;
  const chain = () => editor.chain().focus();
  const listItem = editor.isActive("taskList") ? "taskItem" : "listItem";

  const blockLabel = s.block === "p" ? t("paragraph") : t("headingLevel", { level: Number(s.block.slice(1)) });
  const setBlock = (b: string) => (b === "p" ? chain().setParagraph().run() : chain().setHeading({ level: Number(b.slice(1)) as 1 | 2 | 3 | 4 }).run());

  const phone = isPhone;
  const rare = [
    ...(phone && onInsertFile ? [{ key: "insertFromFiles", icon: <FolderOpen className="size-4" />, title: t("insertFromFiles"), run: onInsertFile }] : []),
    ...(phone
      ? [{ key: "removeColour", icon: <PaintbrushVertical className="size-4" />, title: t("removeColour"), run: () => chain().unsetColor().unsetBackgroundColor().unsetHighlight().run() }]
      : []),
    { key: "strike", icon: <Strikethrough className="size-4" />, title: t("strike"), active: s.strike, run: () => chain().toggleStrike().run() },
    { key: "code", icon: <Code className="size-4" />, title: t("inlineCode"), active: s.code, run: () => chain().toggleCode().run() },
    { key: "outdent", icon: <IndentDecrease className="size-4" />, title: t("outdent"), disabled: !s.canLift, run: () => chain().liftListItem(listItem).run() },
    { key: "indent", icon: <IndentIncrease className="size-4" />, title: t("indent"), disabled: !s.canSink, run: () => chain().sinkListItem(listItem).run() },
    { key: "quote", icon: <Quote className="size-4" />, title: t("quote"), active: s.quote, run: () => chain().toggleBlockquote().run() },
    { key: "codeBlock", icon: <SquareCode className="size-4" />, title: tc("codeBlock"), active: s.codeBlock, run: () => chain().toggleCodeBlock().run() },
    { key: "rule", icon: <Minus className="size-4" />, title: t("horizontalRule"), run: () => chain().setHorizontalRule().run() },
  ];

  const tableItems = (
    <>
      <DropdownMenu.Item className={item} disabled={s.table} onSelect={() => chain().insertTable({ rows: 3, cols: 3, withHeaderRow: true }).run()}>
        {t("insertTable")}
      </DropdownMenu.Item>
      <DropdownMenu.Separator className="my-1 h-px bg-border" />
      <DropdownMenu.Item className={item} disabled={!s.table} onSelect={() => chain().addRowBefore().run()}>
        {t("addRowBefore")}
      </DropdownMenu.Item>
      <DropdownMenu.Item className={item} disabled={!s.table} onSelect={() => chain().addRowAfter().run()}>
        {t("addRowAfter")}
      </DropdownMenu.Item>
      <DropdownMenu.Item className={item} disabled={!s.table} onSelect={() => chain().addColumnBefore().run()}>
        {t("addColumnBefore")}
      </DropdownMenu.Item>
      <DropdownMenu.Item className={item} disabled={!s.table} onSelect={() => chain().addColumnAfter().run()}>
        {t("addColumnAfter")}
      </DropdownMenu.Item>
      <DropdownMenu.Item className={item} disabled={!s.table} onSelect={() => chain().deleteRow().run()}>
        {t("deleteRow")}
      </DropdownMenu.Item>
      <DropdownMenu.Item className={item} disabled={!s.table} onSelect={() => chain().deleteColumn().run()}>
        {t("deleteColumn")}
      </DropdownMenu.Item>
      <DropdownMenu.Separator className="my-1 h-px bg-border" />
      <DropdownMenu.Item className={item} disabled={!s.canMerge} onSelect={() => chain().mergeCells().run()} data-testid="note-merge-cells">
        {t("mergeCells")}
      </DropdownMenu.Item>
      <DropdownMenu.Item className={item} disabled={!s.canSplit} onSelect={() => chain().splitCell().run()}>
        {t("splitCell")}
      </DropdownMenu.Item>
      <DropdownMenu.Item className={item} disabled={!s.table} onSelect={() => chain().toggleHeaderRow().run()}>
        {t("toggleHeaderRow")}
      </DropdownMenu.Item>
      <DropdownMenu.Item className={item} disabled={!s.table} onSelect={() => chain().toggleHeaderCell().run()}>
        {t("toggleHeaderCell")}
      </DropdownMenu.Item>
      <DropdownMenu.Separator className="my-1 h-px bg-border" />
      <DropdownMenu.Item className={cn(item, "text-destructive")} disabled={!s.table} onSelect={() => chain().deleteTable().run()}>
        {t("deleteTable")}
      </DropdownMenu.Item>
    </>
  );

  return (
    <div className="@container/notetools border-b border-border/50">
      <div className="flex flex-wrap items-center gap-0.5 px-3 py-1.5" role="toolbar" aria-label={t("toolbar")} data-testid="note-toolbar">
        <DropdownMenu.Root modal={false}>
          <DropdownMenu.Trigger asChild>
            <button
              type="button"
              onMouseDown={(e) => e.preventDefault()}
              className="flex h-7 w-28 items-center justify-between rounded px-2 text-sm text-muted-foreground hover:bg-accent hover:text-foreground"
              aria-label={t("textStyle")}
              title={t("textStyle")}
              data-testid="note-block-type"
            >
              <span className="truncate">{blockLabel}</span>
              <ChevronDown className="size-3 shrink-0" />
            </button>
          </DropdownMenu.Trigger>
          <DropdownMenu.Portal>
            <DropdownMenu.Content align="start" sideOffset={4} className={content} onCloseAutoFocus={(e) => e.preventDefault()}>
              {["p", "h1", "h2", "h3", "h4"].map((b) => (
                <DropdownMenu.Item key={b} className={cn(item, s.block === b && "font-semibold")} onSelect={() => setBlock(b)}>
                  {b === "p" ? t("paragraph") : t("headingLevel", { level: Number(b.slice(1)) })}
                </DropdownMenu.Item>
              ))}
            </DropdownMenu.Content>
          </DropdownMenu.Portal>
        </DropdownMenu.Root>
        <Sep />
        <ToolbarButton onClick={() => chain().toggleBold().run()} active={s.bold} title={tc("bold")}>
          <Bold className="size-4" />
        </ToolbarButton>
        <ToolbarButton onClick={() => chain().toggleItalic().run()} active={s.italic} title={tc("italic")}>
          <Italic className="size-4" />
        </ToolbarButton>
        <ToolbarButton onClick={() => chain().toggleUnderline().run()} active={s.underline} title={tc("underline")}>
          <UnderlineIcon className="size-4" />
        </ToolbarButton>
        <MenuButton
          title={t("textColour")}
          active={!!s.color}
          testId="note-text-colour"
          menu={
            <>
              <div className="grid grid-cols-5 gap-1 p-1">
                {TEXT_COLOURS.map(([name, c]) => (
                  <DropdownMenu.Item
                    key={name}
                    className="size-7 cursor-pointer rounded border border-border outline-none data-[highlighted]:ring-2 data-[highlighted]:ring-ring"
                    style={{ backgroundColor: c }}
                    aria-label={t(`colours.${name}`)}
                    title={t(`colours.${name}`)}
                    onSelect={() => chain().setColor(c).run()}
                  />
                ))}
              </div>
              <DropdownMenu.Item className={item} onSelect={() => chain().unsetColor().run()}>
                {t("defaultColour")}
              </DropdownMenu.Item>
            </>
          }
        >
          <Baseline className="size-4" style={s.color ? { color: s.color } : undefined} />
        </MenuButton>
        <MenuButton
          title={t("highlight")}
          active={s.highlight}
          testId="note-highlight"
          menu={
            <>
              <div className="grid grid-cols-3 gap-1 p-1">
                {HIGHLIGHTS.map(([name, c]) => (
                  <DropdownMenu.Item
                    key={name}
                    className="size-7 cursor-pointer rounded border border-border outline-none data-[highlighted]:ring-2 data-[highlighted]:ring-ring"
                    style={{ backgroundColor: c }}
                    aria-label={t(`colours.${name}`)}
                    title={t(`colours.${name}`)}
                    onSelect={() => chain().setHighlight({ color: c }).run()}
                  />
                ))}
              </div>
              <DropdownMenu.Item className={item} onSelect={() => chain().unsetHighlight().run()}>
                {t("noHighlight")}
              </DropdownMenu.Item>
            </>
          }
        >
          <Highlighter className="size-4" />
        </MenuButton>
        {!phone && <ToolbarButton onClick={() => chain().unsetColor().unsetBackgroundColor().unsetHighlight().run()} title={t("removeColour")}>
          <PaintbrushVertical className="size-4" />
        </ToolbarButton>}
        <ToolbarButton onClick={() => chain().unsetAllMarks().run()} title={t("removeFormatting")}>
          <Eraser className="size-4" />
        </ToolbarButton>
        <Sep />
        <ToolbarButton onClick={() => chain().toggleBulletList().run()} active={s.bulletList} title={tc("bulletList")}>
          <List className="size-4" />
        </ToolbarButton>
        <ToolbarButton onClick={() => chain().toggleOrderedList().run()} active={s.orderedList} title={tc("orderedList")}>
          <ListOrdered className="size-4" />
        </ToolbarButton>
        <ToolbarButton onClick={() => chain().toggleTaskList().run()} active={s.taskList} title={tc("checklist")}>
          <ListChecks className="size-4" />
        </ToolbarButton>
        <Sep />
        <ToolbarButton onClick={parts.link} active={s.link} title={tc("link")}>
          <LinkIcon className="size-4" />
        </ToolbarButton>
        {parts.imageButton}
        {onInsertFile && !phone && (
          <ToolbarButton onClick={onInsertFile} title={t("insertFromFiles")}>
            <FolderOpen className="size-4" />
          </ToolbarButton>
        )}
        {/* On a phone the table's menu is in ⋯, so the toolbar keeps to two rows. */}
        {!phone && (
          <MenuButton title={t("table")} active={s.table} testId="note-table-menu" menu={tableItems}>
            <TableIcon className="size-4" />
          </MenuButton>
        )}
        {/* Wide: the rarer tools in the row; narrow: in the ⋯ menu. */}
        <div className="hidden items-center gap-0.5 @2xl/notetools:flex">
          <Sep />
          {rare.map((r) => (
            <ToolbarButton key={r.key} onClick={r.run} active={r.active} disabled={r.disabled} title={r.title}>
              {r.icon}
            </ToolbarButton>
          ))}
        </div>
        <div className="flex @2xl/notetools:hidden">
          <DropdownMenu.Root modal={false}>
            <DropdownMenu.Trigger asChild>
              <button
                type="button"
                onMouseDown={(e) => e.preventDefault()}
                className="rounded p-1.5 text-muted-foreground hover:bg-accent hover:text-foreground"
                aria-label={t("more")}
                title={t("more")}
                data-testid="note-toolbar-more"
              >
                <MoreHorizontal className="size-4" />
              </button>
            </DropdownMenu.Trigger>
            <DropdownMenu.Portal>
              <DropdownMenu.Content align="end" sideOffset={4} className={content} onCloseAutoFocus={(e) => e.preventDefault()}>
                {rare.map((r) => (
                  <DropdownMenu.Item key={r.key} className={cn(item, r.active && "font-semibold")} disabled={"disabled" in r ? r.disabled : false} onSelect={r.run}>
                    {r.icon}
                    {r.title}
                  </DropdownMenu.Item>
                ))}
                {phone && (
                  <DropdownMenu.Sub>
                    <DropdownMenu.SubTrigger className={cn(item, s.table && "font-semibold")} data-testid="note-table-submenu">
                      <TableIcon className="size-4" />
                      <span className="flex-1">{t("table")}</span>
                      <ChevronRight className="size-4" />
                    </DropdownMenu.SubTrigger>
                    <DropdownMenu.Portal>
                      <DropdownMenu.SubContent sideOffset={4} className={content}>
                        {tableItems}
                      </DropdownMenu.SubContent>
                    </DropdownMenu.Portal>
                  </DropdownMenu.Sub>
                )}
              </DropdownMenu.Content>
            </DropdownMenu.Portal>
          </DropdownMenu.Root>
        </div>
        {s.codeBlock && (
          <CodeLanguageMenu
            value={s.language}
            onChange={(language) => editor.chain().focus().updateAttributes("codeBlock", { language }).run()}
          />
        )}
        <Sep />
        <ToolbarButton onClick={() => chain().undo().run()} disabled={!s.canUndo} title={tc("undo")}>
          <Undo className="size-4" />
        </ToolbarButton>
        <ToolbarButton onClick={() => chain().redo().run()} disabled={!s.canRedo} title={tc("redo")}>
          <Redo className="size-4" />
        </ToolbarButton>
        {openLink && (
          <button
            type="button"
            onMouseDown={(e) => e.preventDefault()}
            onClick={openLink.open}
            className="ml-auto flex max-w-56 items-center gap-1 rounded-full border border-border px-2 py-0.5 text-xs text-primary hover:bg-accent"
            title={t("openHint")}
            data-testid="note-open-link"
          >
            <ExternalLink className="size-3 shrink-0" />
            <span className="truncate">{openLink.label}</span>
          </button>
        )}
      </div>
    </div>
  );
}

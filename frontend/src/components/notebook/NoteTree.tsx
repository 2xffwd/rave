"use client";

import { useRef, useState, type DragEvent, type ReactNode } from "react";
import { DropdownMenu } from "radix-ui";
import {
  AppWindow,
  Check,
  ChevronDown,
  ChevronRight,
  Copy,
  Download,
  FilePlus2,
  FolderInput,
  LayoutTemplate,
  Loader2,
  MoreHorizontal,
  Pencil,
  Plus,
  SmilePlus,
  Tag,
  Trash2,
  Unlink,
  X,
} from "lucide-react";
import { toast } from "sonner";
import { useQueryClient } from "@tanstack/react-query";
import { confirmDialog } from "@/components/ui/AlertDialog";
import { NameDialog } from "@/components/files/parts";
import {
  exportNotes,
  noteKey,
  saveNote,
  setEntryExpanded,
  useCloneNote,
  useMoveEntry,
  useNoteChildren,
  useNoteTemplates,
  useRemoveEntry,
  useSetNoteIcon,
  useSetNoteTemplate,
  useSetPrefix,
  useTrashNote,
} from "@/hooks/useNotebook";
import { apiGet } from "@/lib/api";
import { errorMessage } from "@/lib/apiErrors";
import { dropIndex } from "@/lib/notebook";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { useIsMobile } from "@/hooks/useIsMobile";
import type { NotebookChild } from "@/types/generated/NotebookChild";
import type { NoteDetail } from "@/types/generated/NoteDetail";
import { menuItem } from "./NoteEditor";
import { NoteIcon, NoteIconPicker, noteKindIcon } from "./NoteIcon";
import { NotePickerDialog } from "./NotePickerDialog";
import { openNoteProps, type OpenHow } from "./noteOpen";

/** The drag's data type: a place of a note (its entry and note, as JSON). */
export const NOTE_DRAG_TYPE = "application/x-rave-note";

type Zone = "before" | "inside" | "after";
type Dragged = { entry: number; note: string };

/** Where on a row a drag is: its top quarter before it, its bottom quarter after it, else into it. */
function zoneOf(e: DragEvent<HTMLElement>): Zone {
  const r = e.currentTarget.getBoundingClientRect();
  const y = e.clientY - r.top;
  if (r.height <= 0) return "inside";
  if (y < r.height / 4) return "before";
  if (y > (r.height * 3) / 4) return "after";
  return "inside";
}

function draggedOf(e: DragEvent): Dragged | null {
  try {
    const v = JSON.parse(e.dataTransfer.getData(NOTE_DRAG_TYPE)) as Dragged;
    return typeof v.entry === "number" && typeof v.note === "string" ? v : null;
  } catch {
    return null;
  }
}

type Pending =
  | { kind: "rename"; child: NotebookChild }
  | { kind: "prefix"; child: NotebookChild }
  | { kind: "move"; child: NotebookChild }
  | { kind: "clone"; child: NotebookChild }
  | { kind: "icon"; child: NotebookChild; anchor: HTMLElement | null }
  | null;

/**
 * The notebook's tree, one level loaded at a time as branches open. A note
 * in several places (a clone) shows in each. Rows are dragged onto a row
 * (into it) or between rows (beside it); each row's menu has the same and
 * more (Move to…, Clone to…, Remove from here, Delete) for keyboards and
 * phones.
 */
export function NoteTree({
  selectedId,
  onOpen,
  onNewNote,
  draggable = true,
}: {
  selectedId: string | null;
  /** Open a note: here, or (Ctrl/⌘+click, middle click) in a new tab. */
  onOpen: (id: string, how?: OpenHow) => void;
  /** A new note below `parent` (null: at the top), from a template when one is given. */
  onNewNote: (parent: string | null, template?: string) => void;
  /** Rows can be dragged (not on phones: their menu moves them there). */
  draggable?: boolean;
}) {
  const t = useTranslations("notes");
  const tc = useTranslations("common");
  const isPhone = useIsMobile();
  const qc = useQueryClient();
  // Open branches: as the server remembers them, then as opened and closed here.
  const [open, setOpen] = useState<Record<number, boolean>>({});
  const [over, setOver] = useState<{ entry: number; zone: Zone } | null>(null);
  const [pending, setPending] = useState<Pending>(null);
  const move = useMoveEntry();
  const clone = useCloneNote();
  const remove = useRemoveEntry();
  const trash = useTrashNote();
  const setPrefix = useSetPrefix();
  const setIcon = useSetNoteIcon();
  const setTemplate = useSetNoteTemplate();
  const templates = useNoteTemplates().data ?? [];
  // The icon picker takes the focus: the closing menu must not give it back to its button.
  const pickerOpening = useRef(false);
  const menuCloseFocus = (e: Event) => {
    if (!pickerOpening.current) return;
    pickerOpening.current = false;
    e.preventDefault();
  };

  const isOpen = (c: NotebookChild) => open[c.entry_id] ?? c.expanded;
  const toggle = (c: NotebookChild) => {
    const next = !isOpen(c);
    setOpen((o) => ({ ...o, [c.entry_id]: next }));
    setEntryExpanded(c.entry_id, next);
  };

  const drop = (e: DragEvent<HTMLElement>, target: NotebookChild, siblings: number[]) => {
    const dragged = draggedOf(e);
    setOver(null);
    if (!dragged) return;
    e.preventDefault();
    const zone = zoneOf(e);
    if (dragged.entry === target.entry_id) return;
    if (zone === "inside") {
      if (dragged.note === target.note_id) return;
      move.mutate({ entry: dragged.entry, parent: target.note_id });
      setOpen((o) => ({ ...o, [target.entry_id]: true }));
    } else {
      move.mutate({ entry: dragged.entry, parent: target.parent_id, position: dropIndex(siblings, dragged.entry, target.entry_id, zone) });
    }
  };

  const del = async (c: NotebookChild) => {
    const ok = await confirmDialog({
      title: t("deleteTitle", { title: c.title }),
      message: t("deleteMessage"),
      confirmLabel: t("delete"),
      destructive: true,
    });
    if (ok) trash.mutate(c.note_id, { onSuccess: () => toast.success(t("deleted", { title: c.title })) });
  };

  const rename = async (c: NotebookChild, title: string) => {
    try {
      const current = await apiGet<NoteDetail>(`/notebook/notes/${encodeURIComponent(c.note_id)}`);
      const d = await saveNote(c.note_id, { title }, current.etag);
      // The note's editor, when it is open, takes the new title from here.
      qc.setQueryData(noteKey(c.note_id), d);
      void qc.invalidateQueries({ queryKey: ["notebook", "tree"] });
      setPending(null);
    } catch (e) {
      toast.error(errorMessage(e));
    }
  };

  const rowMenu = (c: NotebookChild, row: HTMLElement | null): ReactNode => (
    <>
      {/* A touch screen has no Ctrl+click or middle click; a phone has no tabs. */}
      {!isPhone && (
        <DropdownMenu.Item className={menuItem} onSelect={() => onOpen(c.note_id, "tab")} data-testid="note-tree-open-tab">
          <AppWindow className="size-4" />
          {t("openInNewTab")}
        </DropdownMenu.Item>
      )}
      <DropdownMenu.Item className={menuItem} onSelect={() => onNewNote(c.note_id)}>
        <Plus className="size-4" />
        {t("newInside")}
      </DropdownMenu.Item>
      <DropdownMenu.Sub>
        <DropdownMenu.SubTrigger className={menuItem} data-testid="note-tree-from-template">
          <FilePlus2 className="size-4" />
          <span className="flex-1">{t("newFromTemplate")}</span>
          <ChevronRight className="size-3.5 text-muted-foreground" />
        </DropdownMenu.SubTrigger>
        <DropdownMenu.Portal>
          <DropdownMenu.SubContent sideOffset={4} className="z-50 max-h-80 min-w-48 max-w-72 overflow-y-auto rounded-md border border-border bg-popover p-1 shadow-md">
            <TemplateItems templates={templates} onPick={(tpl) => onNewNote(c.note_id, tpl)} />
          </DropdownMenu.SubContent>
        </DropdownMenu.Portal>
      </DropdownMenu.Sub>
      <DropdownMenu.Item className={menuItem} onSelect={() => setPending({ kind: "rename", child: c })}>
        <Pencil className="size-4" />
        {t("rename")}
      </DropdownMenu.Item>
      <DropdownMenu.Item className={menuItem} onSelect={() => setPending({ kind: "move", child: c })}>
        <FolderInput className="size-4" />
        {t("moveTo")}
      </DropdownMenu.Item>
      <DropdownMenu.Item className={menuItem} onSelect={() => setPending({ kind: "clone", child: c })}>
        <Copy className="size-4" />
        {t("cloneTo")}
      </DropdownMenu.Item>
      <DropdownMenu.Item className={menuItem} onSelect={() => setPending({ kind: "prefix", child: c })}>
        <Tag className="size-4" />
        {t("prefix")}
      </DropdownMenu.Item>
      <DropdownMenu.Item className={menuItem} onSelect={() => {
          pickerOpening.current = true;
          setPending({ kind: "icon", child: c, anchor: row });
        }} data-testid="note-tree-set-icon">
        <SmilePlus className="size-4" />
        {t("setIcon")}
      </DropdownMenu.Item>
      {c.icon && (
        <DropdownMenu.Item className={menuItem} onSelect={() => setIcon.mutate({ id: c.note_id, icon: null })} data-testid="note-tree-remove-icon">
          <X className="size-4" />
          {t("removeIcon")}
        </DropdownMenu.Item>
      )}
      <DropdownMenu.CheckboxItem
        className={menuItem}
        checked={c.template}
        onCheckedChange={(on) => setTemplate.mutate({ id: c.note_id, template: on === true })}
        data-testid="note-tree-template"
      >
        <LayoutTemplate className="size-4" />
        <span className="flex-1">{t("useAsTemplate")}</span>
        <DropdownMenu.ItemIndicator>
          <Check className="size-4" />
        </DropdownMenu.ItemIndicator>
      </DropdownMenu.CheckboxItem>
      <DropdownMenu.Item className={menuItem} onSelect={() => exportNotes(c.note_id, `${c.title}.zip`)}>
        <Download className="size-4" />
        {t("export")}
      </DropdownMenu.Item>
      <DropdownMenu.Separator className="my-1 h-px bg-border" />
      {c.places > 1 && (
        <DropdownMenu.Item className={menuItem} onSelect={() => remove.mutate(c.entry_id)}>
          <Unlink className="size-4" />
          {t("removeHere")}
        </DropdownMenu.Item>
      )}
      <DropdownMenu.Item className={cn(menuItem, "text-destructive")} onSelect={() => void del(c)}>
        <Trash2 className="size-4" />
        {t("delete")}
      </DropdownMenu.Item>
    </>
  );

  const ctx: TreeCtx = { selectedId, onOpen, isOpen, toggle, draggable, over, setOver, drop, rowMenu, menuCloseFocus };

  return (
    <div role="tree" aria-label={t("tree")} className="py-1 text-sm" data-testid="note-tree">
      <TreeLevel parent={null} depth={0} ctx={ctx} />
      {pending?.kind === "rename" && (
        <NameDialog
          title={t("rename")}
          label={t("noteTitle")}
          initial={pending.child.title}
          confirmLabel={tc("save")}
          onClose={() => setPending(null)}
          onSubmit={(title) => void rename(pending.child, title)}
        />
      )}
      {pending?.kind === "prefix" && (
        <NameDialog
          title={t("prefix")}
          label={t("prefixLabel")}
          initial={pending.child.prefix ?? ""}
          confirmLabel={tc("save")}
          onClose={() => setPending(null)}
          onSubmit={(prefix) => setPrefix.mutate({ entry: pending.child.entry_id, prefix }, { onSuccess: () => setPending(null) })}
        />
      )}
      {pending?.kind === "icon" && (
        <NoteIconPicker
          anchor={pending.anchor}
          onPick={(icon) => setIcon.mutate({ id: pending.child.note_id, icon })}
          onClose={() => setPending(null)}
        />
      )}
      {(pending?.kind === "move" || pending?.kind === "clone") && (
        <NotePickerDialog
          title={pending.kind === "move" ? t("moveTitle", { title: pending.child.title }) : t("cloneTitle", { title: pending.child.title })}
          confirmLabel={pending.kind === "move" ? t("move") : t("clone")}
          exclude={pending.child.note_id}
          onClose={() => setPending(null)}
          onPick={(parent) => {
            const c = pending.child;
            if (pending.kind === "move") move.mutate({ entry: c.entry_id, parent }, { onSuccess: () => setPending(null) });
            else clone.mutate({ id: c.note_id, parent }, { onSuccess: () => setPending(null) });
          }}
        />
      )}
    </div>
  );
}

interface TreeCtx {
  selectedId: string | null;
  onOpen: (id: string, how?: OpenHow) => void;
  isOpen: (c: NotebookChild) => boolean;
  toggle: (c: NotebookChild) => void;
  draggable: boolean;
  over: { entry: number; zone: Zone } | null;
  setOver: (o: { entry: number; zone: Zone } | null) => void;
  drop: (e: DragEvent<HTMLElement>, target: NotebookChild, siblings: number[]) => void;
  rowMenu: (c: NotebookChild, row: HTMLElement | null) => ReactNode;
  menuCloseFocus: (e: Event) => void;
}

/** The templates to make a note from (a menu's items), or a line saying how to make one. */
export function TemplateItems({ templates, onPick }: { templates: { id: string; title: string; icon: string | null }[]; onPick: (id: string) => void }) {
  const t = useTranslations("notes");
  if (templates.length === 0) {
    return <p className="max-w-64 px-2 py-1.5 text-xs text-muted-foreground" data-testid="note-templates-none">{t("noTemplates")}</p>;
  }
  return (
    <>
      {templates.map((tpl) => (
        <DropdownMenu.Item key={tpl.id} className={menuItem} onSelect={() => onPick(tpl.id)} data-testid="note-template-item">
          <NoteIcon icon={tpl.icon} className="size-4" />
          <span className="min-w-0 flex-1 truncate">{tpl.title || t("untitled")}</span>
        </DropdownMenu.Item>
      ))}
    </>
  );
}

function TreeLevel({ parent, depth, ctx }: { parent: string | null; depth: number; ctx: TreeCtx }) {
  const t = useTranslations("notes");
  const { data, isLoading, error } = useNoteChildren(parent);
  if (isLoading) {
    return (
      <div className="flex items-center gap-2 py-1 text-xs text-muted-foreground" style={{ paddingLeft: depth * 14 + 24 }}>
        <Loader2 className="size-3 animate-spin" aria-hidden />
        {t("loading")}
      </div>
    );
  }
  if (error) return <p className="py-1 text-xs text-destructive" style={{ paddingLeft: depth * 14 + 24 }}>{errorMessage(error)}</p>;
  const children = data ?? [];
  if (children.length === 0 && depth === 0) return <p className="px-3 py-2 text-xs text-muted-foreground">{t("treeEmpty")}</p>;
  const siblings = children.map((c) => c.entry_id);
  return (
    <ul role="group" className="m-0 list-none p-0">
      {children.map((c) => (
        <TreeRow key={c.entry_id} child={c} depth={depth} siblings={siblings} ctx={ctx} />
      ))}
    </ul>
  );
}

function TreeRow({ child: c, depth, siblings, ctx }: { child: NotebookChild; depth: number; siblings: number[]; ctx: TreeCtx }) {
  const t = useTranslations("notes");
  const open = ctx.isOpen(c) && c.children > 0;
  const selected = ctx.selectedId === c.note_id;
  const zone = ctx.over?.entry === c.entry_id ? ctx.over.zone : null;
  const [menuOpen, setMenuOpen] = useState(false);
  const [row, setRow] = useState<HTMLDivElement | null>(null);
  return (
    <li role="treeitem" aria-expanded={c.children > 0 ? open : undefined} aria-selected={selected} data-testid="note-tree-item">
      <div
        className={cn(
          "group relative flex items-center gap-0.5 rounded-md pr-1 hover:bg-accent",
          selected && "bg-accent font-medium",
          zone === "inside" && "ring-2 ring-primary ring-inset",
        )}
        style={{ paddingLeft: depth * 14 + 4 }}
        ref={setRow}
        draggable={ctx.draggable}
        onDragStart={(e) => {
          e.dataTransfer.setData(NOTE_DRAG_TYPE, JSON.stringify({ entry: c.entry_id, note: c.note_id }));
          e.dataTransfer.effectAllowed = "move";
        }}
        onDragOver={(e) => {
          if (!e.dataTransfer.types.includes(NOTE_DRAG_TYPE)) return;
          e.preventDefault();
          e.dataTransfer.dropEffect = "move";
          const z = zoneOf(e);
          if (ctx.over?.entry !== c.entry_id || ctx.over.zone !== z) ctx.setOver({ entry: c.entry_id, zone: z });
        }}
        onDragLeave={() => ctx.over?.entry === c.entry_id && ctx.setOver(null)}
        onDrop={(e) => ctx.drop(e, c, siblings)}
        onContextMenu={(e) => {
          e.preventDefault();
          setMenuOpen(true);
        }}
        data-testid="note-tree-row"
      >
        {zone === "before" && <span className="pointer-events-none absolute inset-x-1 top-0 h-0.5 bg-primary" aria-hidden />}
        {zone === "after" && <span className="pointer-events-none absolute inset-x-1 bottom-0 h-0.5 bg-primary" aria-hidden />}
        {c.children > 0 ? (
          <button
            type="button"
            className="flex size-5 shrink-0 items-center justify-center rounded text-muted-foreground hover:text-foreground"
            aria-label={open ? t("collapse", { title: c.title }) : t("expand", { title: c.title })}
            onClick={() => ctx.toggle(c)}
          >
            {open ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
          </button>
        ) : (
          <span className="size-5 shrink-0" aria-hidden />
        )}
        <button
          type="button"
          className="flex min-w-0 flex-1 items-center gap-1.5 py-1 text-left"
          {...openNoteProps((how) => ctx.onOpen(c.note_id, how))}
          aria-current={selected ? "page" : undefined}
          data-testid="note-tree-title"
        >
          <NoteIcon icon={c.icon} fallback={noteKindIcon(c)} className="size-3.5" />
          <span className="min-w-0 truncate">
            {c.prefix && <span className="text-muted-foreground">{c.prefix} – </span>}
            {c.title}
          </span>
          {c.template && (
            <span title={t("isTemplate")} className="shrink-0 text-muted-foreground" data-testid="note-tree-template-mark">
              <LayoutTemplate className="size-3" aria-label={t("isTemplate")} />
            </span>
          )}
          {c.places > 1 && (
            <span title={t("inPlaces", { count: c.places })} className="shrink-0 text-muted-foreground">
              <Copy className="size-3" aria-label={t("inPlaces", { count: c.places })} />
            </span>
          )}
        </button>
        <DropdownMenu.Root open={menuOpen} onOpenChange={setMenuOpen}>
          <DropdownMenu.Trigger asChild>
            <button
              type="button"
              className="flex size-6 shrink-0 items-center justify-center rounded text-muted-foreground opacity-0 hover:bg-background hover:text-foreground focus-visible:opacity-100 group-hover:opacity-100 data-[state=open]:opacity-100 max-lg:opacity-100"
              aria-label={t("actionsFor", { title: c.title })}
              data-testid="note-tree-menu"
            >
              <MoreHorizontal className="size-4" />
            </button>
          </DropdownMenu.Trigger>
          <DropdownMenu.Portal>
            <DropdownMenu.Content align="end" sideOffset={4} onCloseAutoFocus={ctx.menuCloseFocus} className="z-50 min-w-48 rounded-md border border-border bg-popover p-1 shadow-md">
              {ctx.rowMenu(c, row)}
            </DropdownMenu.Content>
          </DropdownMenu.Portal>
        </DropdownMenu.Root>
      </div>
      {open && <TreeLevel parent={c.note_id} depth={depth + 1} ctx={ctx} />}
    </li>
  );
}

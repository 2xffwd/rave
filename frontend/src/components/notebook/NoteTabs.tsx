"use client";

import { useEffect, useRef, useState, type DragEvent, type KeyboardEvent } from "react";
import { ContextMenu } from "radix-ui";
import { ChevronLeft, ChevronRight, Code2, FileText, Pin, PinOff, Plus, RotateCcw, Shapes, SquarePlus, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useNote } from "@/hooks/useNotebook";
import { ApiRequestError } from "@/lib/apiErrors";
import { isUnrenderedType } from "@/lib/notebook";
import type { NoteTab } from "@/lib/noteTabs";
import { useTranslations } from "@/lib/i18n";
import { formatBinding, isMacPlatform } from "@/lib/shortcuts/engine";
import { DEFAULT_SHORTCUT_PRESET, resolveBindings, type ShortcutAction } from "@/lib/shortcuts/presets";
import { cn } from "@/lib/utils";
import { useUiStore } from "@/stores/useUiStore";
import { useNoteTabsStore } from "@/stores/useNoteTabsStore";
import { menuItem } from "./NoteEditor";

const TAB_DRAG_TYPE = "application/x-rave-note-tab";

/** The tab-strip actions; each may change which note is shown (NotesPanel follows). */
export interface NoteTabActions {
  /** Run a change of the tabs, then show the active tab's note if that changed. */
  run: (fn: (tabs: ReturnType<typeof useNoteTabsStore.getState>) => void) => void;
  /** Show this tab (also when it is the active one behind the trash or a search). */
  show: (key: string) => void;
}

/** The key of a tab action in the shortcut set in use, beside its menu item (none when shortcuts are off). */
function Kbd({ action }: { action: ShortcutAction }) {
  const preset = useUiStore((s) => s.shortcutPreset) ?? DEFAULT_SHORTCUT_PRESET;
  const binding = resolveBindings(preset)[action]?.[0];
  if (!binding) return null;
  const mac = isMacPlatform();
  return <kbd className="ml-auto pl-4 text-xs text-muted-foreground">{formatBinding(binding, mac).map((c) => c.join(mac ? "" : "+")).join(" ")}</kbd>;
}

/**
 * The tabs of open notes above the note, as in Trilium: click to show, ×
 * or a middle click to close, drag to reorder, right click for Pin and the
 * Close variants; + opens a new tab. Pinned tabs are first and compact.
 */
export function NoteTabStrip({ shownKey, actions }: { shownKey: string | null; actions: NoteTabActions }) {
  const t = useTranslations("notes.tabs");
  const tabs = useNoteTabsStore((s) => s.tabs);
  const canReopen = useNoteTabsStore((s) => s.closed.length > 0);
  const [drop, setDrop] = useState<{ key: string; after: boolean } | null>(null);
  const strip = useRef<HTMLDivElement | null>(null);

  // Arrows at the ends when the tabs do not fit; the wheel scrolls the strip sideways.
  const [edges, setEdges] = useState({ left: false, right: false });
  useEffect(() => {
    const el = strip.current;
    if (!el) return;
    const update = () => {
      const left = el.scrollLeft > 1;
      const right = el.scrollLeft + el.clientWidth < el.scrollWidth - 1;
      setEdges((p) => (p.left === left && p.right === right ? p : { left, right }));
    };
    update();
    const onWheel = (e: WheelEvent) => {
      if (el.scrollWidth <= el.clientWidth || Math.abs(e.deltaX) > Math.abs(e.deltaY)) return;
      e.preventDefault();
      el.scrollLeft += e.deltaY;
    };
    el.addEventListener("scroll", update, { passive: true });
    el.addEventListener("wheel", onWheel, { passive: false });
    const ro = typeof ResizeObserver === "undefined" ? null : new ResizeObserver(update);
    ro?.observe(el);
    return () => {
      el.removeEventListener("scroll", update);
      el.removeEventListener("wheel", onWheel);
      ro?.disconnect();
    };
  }, [tabs.length]);
  const scrollBy = (dir: -1 | 1) => {
    const el = strip.current;
    if (el) el.scrollBy({ left: dir * el.clientWidth * 0.75, behavior: "smooth" });
  };

  // The tab shown stays in view when the strip scrolls.
  useEffect(() => {
    if (!shownKey) return;
    const el = [...(strip.current?.querySelectorAll<HTMLElement>("[data-tab-key]") ?? [])].find((x) => x.dataset.tabKey === shownKey);
    el?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [shownKey, tabs.length]);

  const onDrop = (e: DragEvent, target: NoteTab) => {
    const key = e.dataTransfer.getData(TAB_DRAG_TYPE);
    setDrop(null);
    if (!key) return;
    e.preventDefault();
    const list = useNoteTabsStore.getState().tabs;
    const from = list.findIndex((x) => x.key === key);
    const ti = list.findIndex((x) => x.key === target.key);
    if (from < 0 || ti < 0) return;
    let to = isAfter(e) ? ti + 1 : ti;
    if (from < to) to -= 1;
    actions.run((s) => s.move(key, to));
  };

  return (
    <div className="flex h-9 shrink-0 items-end gap-1 border-b border-border bg-sidebar pl-1 pr-1" data-testid="note-tabs">
      {edges.left && (
        <Button size="icon-sm" variant="ghost" className="mb-0.5 shrink-0" aria-label={t("scrollLeft")} title={t("scrollLeft")}
          onClick={() => scrollBy(-1)} data-testid="note-tabs-left">
          <ChevronLeft className="size-4" />
        </Button>
      )}
      <div ref={strip} role="tablist" aria-label={t("label")} className="flex min-w-0 flex-1 items-end gap-0.5 overflow-x-auto [scrollbar-width:none]">
        {tabs.map((tab) => (
          <TabItem
            key={tab.key}
            tab={tab}
            shown={tab.key === shownKey}
            canReopen={canReopen}
            actions={actions}
            dropAt={drop?.key === tab.key ? (drop.after ? "after" : "before") : null}
            onDragOverTab={(e) => {
              if (!e.dataTransfer.types.includes(TAB_DRAG_TYPE)) return;
              e.preventDefault();
              e.dataTransfer.dropEffect = "move";
              const after = isAfter(e);
              if (drop?.key !== tab.key || drop.after !== after) setDrop({ key: tab.key, after });
            }}
            onDragLeaveTab={() => drop?.key === tab.key && setDrop(null)}
            onDropTab={(e) => onDrop(e, tab)}
          />
        ))}
      </div>
      {edges.right && (
        <Button size="icon-sm" variant="ghost" className="mb-0.5 shrink-0" aria-label={t("scrollRight")} title={t("scrollRight")}
          onClick={() => scrollBy(1)} data-testid="note-tabs-right">
          <ChevronRight className="size-4" />
        </Button>
      )}
      <Button
        size="icon-sm"
        variant="ghost"
        className="mb-0.5 shrink-0"
        aria-label={t("new")}
        title={t("new")}
        onClick={() => actions.run((s) => s.newTab())}
        data-testid="note-tab-new"
      >
        <Plus className="size-4" />
      </Button>
    </div>
  );
}

/** Whether a drag is over the right half of a tab. */
function isAfter(e: DragEvent): boolean {
  const r = (e.currentTarget as HTMLElement).getBoundingClientRect();
  return e.clientX > r.left + r.width / 2;
}

function TabItem({
  tab,
  shown,
  canReopen,
  actions,
  dropAt,
  onDragOverTab,
  onDragLeaveTab,
  onDropTab,
}: {
  tab: NoteTab;
  shown: boolean;
  canReopen: boolean;
  actions: NoteTabActions;
  dropAt: "before" | "after" | null;
  onDragOverTab: (e: DragEvent) => void;
  onDragLeaveTab: () => void;
  onDropTab: (e: DragEvent) => void;
}) {
  const t = useTranslations("notes.tabs");
  const { data: note } = useNote(tab.noteId);
  const title = tab.noteId === null ? t("newTabTitle") : (note?.title ?? "…");
  const Icon = tab.pinned ? Pin : !note ? FileText : isUnrenderedType(note.source_type) ? Shapes : note.kind === "code" ? Code2 : FileText;
  const close = () => actions.run((s) => s.close(tab.key));

  const onKey = (e: KeyboardEvent) => {
    if (e.key === "Enter" || e.key === " ") {
      e.preventDefault();
      actions.show(tab.key);
    } else if (e.key === "Delete") {
      e.preventDefault();
      close();
    }
  };

  return (
    <ContextMenu.Root>
      <ContextMenu.Trigger asChild>
        <div
          role="tab"
          aria-selected={shown}
          tabIndex={shown ? 0 : -1}
          title={title}
          data-tab-key={tab.key}
          data-pinned={tab.pinned || undefined}
          className={cn(
            "group relative flex h-8 min-w-0 shrink cursor-default select-none items-center gap-1.5 rounded-t-md border border-b-0 px-2 text-sm outline-none focus-visible:ring-2 focus-visible:ring-ring/50",
            tab.pinned ? "max-w-28 shrink-0" : "w-48 min-w-28",
            shown ? "border-border bg-background text-foreground" : "border-transparent text-muted-foreground hover:bg-accent hover:text-foreground",
          )}
          draggable
          onDragStart={(e) => {
            e.dataTransfer.setData(TAB_DRAG_TYPE, tab.key);
            e.dataTransfer.effectAllowed = "move";
          }}
          onDragOver={onDragOverTab}
          onDragLeave={onDragLeaveTab}
          onDrop={onDropTab}
          onClick={() => actions.show(tab.key)}
          onMouseDown={(e) => {
            if (e.button === 1) e.preventDefault();
          }}
          onAuxClick={(e) => {
            if (e.button !== 1) return;
            e.preventDefault();
            close();
          }}
          onKeyDown={onKey}
          data-testid="note-tab"
        >
          {dropAt && <span className={cn("pointer-events-none absolute inset-y-1 w-0.5 bg-primary", dropAt === "before" ? "-left-0.5" : "-right-0.5")} aria-hidden />}
          <Icon className={cn("size-3.5 shrink-0", !tab.pinned && "text-muted-foreground")} aria-hidden />
          <span className="min-w-0 flex-1 truncate" data-testid="note-tab-title">
            {title}
          </span>
          {tab.pinned ? (
            <span className="sr-only">{t("pinned")}</span>
          ) : (
            <button
              type="button"
              tabIndex={-1}
              className={cn(
                "shrink-0 rounded p-0.5 text-muted-foreground hover:bg-accent hover:text-foreground",
                shown ? "opacity-100" : "opacity-0 group-hover:opacity-100 focus-visible:opacity-100",
              )}
              aria-label={t("closeNamed", { title })}
              title={t("close")}
              onClick={(e) => {
                e.stopPropagation();
                close();
              }}
              data-testid="note-tab-close"
            >
              <X className="size-3.5" />
            </button>
          )}
        </div>
      </ContextMenu.Trigger>
      <ContextMenu.Portal>
        <ContextMenu.Content className="z-50 min-w-56 rounded-md border border-border bg-popover p-1 shadow-md" data-testid="note-tab-menu">
          <ContextMenu.Item className={menuItem} onSelect={() => actions.run((s) => s.togglePin(tab.key))} data-testid="note-tab-pin">
            {tab.pinned ? <PinOff className="size-4" /> : <Pin className="size-4" />}
            {tab.pinned ? t("unpin") : t("pin")}
          </ContextMenu.Item>
          <ContextMenu.Separator className="my-1 h-px bg-border" />
          <ContextMenu.Item className={menuItem} onSelect={close} data-testid="note-tab-close-item">
            <X className="size-4" />
            <span className="flex-1">{t("close")}</span>
            <Kbd action="noteTabClose" />
          </ContextMenu.Item>
          <ContextMenu.Item className={cn(menuItem, "pl-8")} onSelect={() => actions.run((s) => s.closeOthers(tab.key))} data-testid="note-tab-close-others">
            {t("closeOthers")}
          </ContextMenu.Item>
          <ContextMenu.Item className={cn(menuItem, "pl-8")} onSelect={() => actions.run((s) => s.closeRight(tab.key))} data-testid="note-tab-close-right">
            {t("closeRight")}
          </ContextMenu.Item>
          <ContextMenu.Item className={cn(menuItem, "pl-8")} onSelect={() => actions.run((s) => s.closeAll())} data-testid="note-tab-close-all">
            {t("closeAll")}
          </ContextMenu.Item>
          <ContextMenu.Separator className="my-1 h-px bg-border" />
          <ContextMenu.Item className={menuItem} disabled={!canReopen} onSelect={() => actions.run((s) => s.reopen())} data-testid="note-tab-reopen">
            <RotateCcw className="size-4" />
            <span className="flex-1">{t("reopen")}</span>
            <Kbd action="noteTabReopen" />
          </ContextMenu.Item>
          <ContextMenu.Item className={menuItem} onSelect={() => actions.run((s) => s.newTab())}>
            <SquarePlus className="size-4" />
            {t("new")}
          </ContextMenu.Item>
        </ContextMenu.Content>
      </ContextMenu.Portal>
    </ContextMenu.Root>
  );
}

/**
 * Watches the notes in tabs: a note deleted (moved to the trash while its
 * tab is open) or gone for good closes its tab. A note opened from the trash
 * stays: only the change closes it.
 */
export function NoteTabWatcher({ noteId, onGone }: { noteId: string; onGone: (id: string) => void }) {
  const { data, error } = useNote(noteId);
  const trashed = data ? data.trashed_at !== null : null;
  const was = useRef<boolean | null>(null);
  const gone = error instanceof ApiRequestError && error.code === "NOTEBOOK_NOT_FOUND";
  useEffect(() => {
    if (gone) onGone(noteId);
  }, [gone, noteId, onGone]);
  useEffect(() => {
    if (trashed === null) return;
    if (was.current === false && trashed) onGone(noteId);
    was.current = trashed;
  }, [trashed, noteId, onGone]);
  return null;
}

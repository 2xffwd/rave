"use client";

import { useState, type DragEvent, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";
import { DropdownMenu } from "radix-ui";
import { ArrowDown, ArrowUp, MoreHorizontal } from "lucide-react";
import { Sheet } from "@/components/ui/Sheet";
import { collectDataTransfer, dragHasFiles } from "@/lib/filesUpload";
import { endFilesDrag, moveDropHandlers, startFilesDrag } from "@/lib/filesDrag";
import { useUploadStore } from "@/stores/useUploadStore";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { FileEntry, FileSort } from "@/types/files";
import { FileTags, FileTypeIcon, fileDate, fileSize, useFileTypeLabel } from "./parts";

/** An action on an item: in its ⋯ menu (a sheet on phones). */
export interface FileAction {
  key: string;
  label: string;
  icon: ReactNode;
  onSelect: () => void;
  destructive?: boolean;
}

function ActionsMenu({ item, actions, isMobile }: { item: FileEntry; actions: FileAction[]; isMobile: boolean }) {
  const t = useTranslations("files");
  const [open, setOpen] = useState(false);
  const label = t("actionsFor", { name: item.name });
  const trigger = (
    <button
      type="button"
      aria-label={label}
      title={label}
      onClick={isMobile ? () => setOpen(true) : undefined}
      className="flex size-8 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
      data-testid="file-actions"
    >
      <MoreHorizontal className="size-4" />
    </button>
  );
  if (isMobile) {
    return (
      <>
        {trigger}
        <Sheet open={open} onClose={() => setOpen(false)} title={label} testId="file-actions-sheet">
          <div className="flex items-center gap-2 border-b border-border px-4 pb-3 pt-1">
            <FileTypeIcon type={item.file_type} className="size-5" />
            <span className="min-w-0 truncate text-sm font-medium">{item.name}</span>
          </div>
          <ul className="py-1">
            {actions.map((a) => (
              <li key={a.key}>
                <button
                  type="button"
                  onClick={() => {
                    setOpen(false);
                    a.onSelect();
                  }}
                  className={cn("flex min-h-12 w-full items-center gap-3 px-4 text-left text-sm hover:bg-accent", a.destructive && "text-destructive")}
                >
                  {a.icon}
                  {a.label}
                </button>
              </li>
            ))}
          </ul>
        </Sheet>
      </>
    );
  }
  return (
    <DropdownMenu.Root>
      <DropdownMenu.Trigger asChild>{trigger}</DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content align="end" sideOffset={4} className="z-50 min-w-48 rounded-md border border-border bg-popover p-1 shadow-md">
          {actions.map((a) => (
            <DropdownMenu.Item
              key={a.key}
              onSelect={a.onSelect}
              className={cn(
                "flex cursor-pointer items-center gap-2 rounded px-2 py-1.5 text-sm outline-none data-[highlighted]:bg-accent",
                a.destructive && "text-destructive",
              )}
            >
              {a.icon}
              {a.label}
            </DropdownMenu.Item>
          ))}
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

function SortHeader({
  column,
  label,
  sort,
  order,
  onSort,
  className,
}: {
  column: FileSort;
  label: string;
  sort?: FileSort;
  order?: "asc" | "desc";
  onSort?: (sort: FileSort, order: "asc" | "desc") => void;
  className?: string;
}) {
  const active = sort === column;
  if (!onSort) return <th className={cn("px-2 py-2 font-medium", className)}>{label}</th>;
  return (
    <th className={cn("px-2 py-2 font-medium", className)} aria-sort={active ? (order === "asc" ? "ascending" : "descending") : undefined}>
      <button
        type="button"
        onClick={() => onSort(column, active && order === "asc" ? "desc" : "asc")}
        className="inline-flex items-center gap-1 rounded hover:text-foreground"
      >
        {label}
        {active && (order === "asc" ? <ArrowUp className="size-3" aria-hidden /> : <ArrowDown className="size-3" aria-hidden />)}
      </button>
    </th>
  );
}

/**
 * The list of a place: folders and files with their icon, name, change
 * date, size and tags (a second line on phones), a checkbox to select, and
 * a ⋯ menu. A click on the name opens (a folder, or the preview); a click
 * elsewhere on the row selects it (Ctrl/⌘ adds, Shift a range). Files and
 * folders dragged from the computer onto a folder row go up into it; on a
 * desktop rows (the selection, or the row alone) are dragged onto a folder
 * row to move them there.
 */
export function FileTable({
  items,
  isMobile,
  selected,
  onSelect,
  onOpen,
  actionsFor,
  showPath = false,
  sort,
  order,
  onSort,
  label,
  selecting = false,
  dropOnFolders = true,
  onMoveInto,
}: {
  items: FileEntry[];
  isMobile: boolean;
  selected: Set<number>;
  onSelect: (ids: Set<number>, last?: number) => void;
  onOpen: (item: FileEntry) => void;
  actionsFor: (item: FileEntry) => FileAction[];
  /** The folders an item is in (search, recent and the trash). */
  showPath?: boolean;
  sort?: FileSort;
  order?: "asc" | "desc";
  onSort?: (sort: FileSort, order: "asc" | "desc") => void;
  label: string;
  /** Phones: checkboxes shown (selecting from the ⋯ sheet). */
  selecting?: boolean;
  /** Uploads dropped on a folder row go into it. */
  dropOnFolders?: boolean;
  /** Rows can be dragged (desktop) and dropped on folder rows, which moves them there. */
  onMoveInto?: (ids: number[], target: number | null) => void;
}) {
  const t = useTranslations("files");
  const typeLabel = useFileTypeLabel();
  const enqueue = useUploadStore((s) => s.enqueue);
  const [anchor, setAnchor] = useState<number | null>(null);
  const [dropOn, setDropOn] = useState<number | null>(null);
  const allSelected = items.length > 0 && items.every((i) => selected.has(i.id));
  const showChecks = !isMobile || selecting || selected.size > 0;

  const toggle = (id: number) => {
    const next = new Set(selected);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    setAnchor(id);
    onSelect(next, id);
  };

  const clickRow = (e: MouseEvent, item: FileEntry) => {
    if ((e.target as HTMLElement).closest("button, a, input, [role=menuitem]")) return;
    if (isMobile) {
      if (showChecks && selected.size > 0) toggle(item.id);
      else onOpen(item);
      return;
    }
    if (e.shiftKey && anchor !== null) {
      const a = items.findIndex((i) => i.id === anchor);
      const b = items.findIndex((i) => i.id === item.id);
      const [from, to] = a < b ? [a, b] : [b, a];
      onSelect(new Set(items.slice(from, to + 1).map((i) => i.id)), item.id);
      return;
    }
    if (e.metaKey || e.ctrlKey) {
      toggle(item.id);
      return;
    }
    setAnchor(item.id);
    onSelect(new Set([item.id]), item.id);
  };

  const keyRow = (e: KeyboardEvent<HTMLTableRowElement>, item: FileEntry, index: number) => {
    if (e.target !== e.currentTarget) return;
    if (e.key === "Enter") {
      e.preventDefault();
      onOpen(item);
    } else if (e.key === " ") {
      e.preventDefault();
      toggle(item.id);
    } else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      const rows = (e.currentTarget.parentElement?.children ?? []) as HTMLCollectionOf<HTMLElement>;
      rows[index + (e.key === "ArrowDown" ? 1 : -1)]?.focus();
    }
  };

  const canDrag = !!onMoveInto && !isMobile;

  /** Dragging a selected row takes the selection, any other row only itself. */
  const dragStart = (e: DragEvent, item: FileEntry) => {
    const dragged = selected.has(item.id) ? items.filter((i) => selected.has(i.id)) : [item];
    startFilesDrag(e, dragged, dragged.length === 1 ? dragged[0].name : t("dragItems", { count: dragged.length }));
  };

  const dropProps = (item: FileEntry) => {
    if (item.kind !== "folder" || item.trashed_at !== null || (!dropOnFolders && !onMoveInto)) return {};
    const move = onMoveInto && moveDropHandlers(item.id, [item.id], onMoveInto, (on) => setDropOn((d) => (on ? item.id : d === item.id ? null : d)));
    return {
      onDragOver: (e: DragEvent) => {
        if (move && move.onDragOver(e)) return;
        if (!dropOnFolders || !dragHasFiles(e)) return;
        e.preventDefault();
        e.stopPropagation();
        e.dataTransfer.dropEffect = "copy";
        setDropOn(item.id);
      },
      onDragLeave: () => setDropOn((d) => (d === item.id ? null : d)),
      onDrop: (e: DragEvent) => {
        if (move && move.onDrop(e)) return;
        if (!dropOnFolders || !dragHasFiles(e)) return;
        e.preventDefault();
        e.stopPropagation();
        setDropOn(null);
        void collectDataTransfer(e.dataTransfer).then((u) => enqueue(u, item.id));
      },
    };
  };

  return (
    <table className="w-full table-fixed border-collapse text-sm" aria-label={label} data-testid="file-table">
      {/* Phones: no header row (the second line of each row says what it holds; a hidden thead still took its height). */}
      {!isMobile && (
      <thead className="sticky top-0 z-10 bg-background text-left text-xs text-muted-foreground">
        <tr className="border-b border-border">
          {showChecks && (
            <th className="w-10 px-2 py-2">
              <input
                type="checkbox"
                className="size-4 align-middle accent-primary"
                checked={allSelected}
                aria-label={t("selectAll")}
                onChange={() => onSelect(allSelected ? new Set() : new Set(items.map((i) => i.id)))}
              />
            </th>
          )}
          <SortHeader column="name" label={t("columns.name")} sort={sort} order={order} onSort={onSort} />
          {!isMobile && <SortHeader column="modified" label={t("columns.modified")} sort={sort} order={order} onSort={onSort} className="w-36" />}
          {!isMobile && <SortHeader column="size" label={t("columns.size")} sort={sort} order={order} onSort={onSort} className="w-24 text-right" />}
          {!isMobile && <SortHeader column="type" label={t("columns.type")} sort={sort} order={order} onSort={onSort} className="w-28" />}
          <th className="w-10 px-2 py-2">
            <span className="sr-only">{t("columns.actions")}</span>
          </th>
        </tr>
      </thead>
      )}
      <tbody>
        {items.map((item, index) => {
          const isSel = selected.has(item.id);
          const meta = item.kind === "folder" ? fileDate(item.modified_at) : `${fileSize(item.size)} · ${fileDate(item.modified_at)}`;
          return (
            <tr
              key={item.id}
              tabIndex={0}
              aria-selected={isSel}
              onClick={(e) => clickRow(e, item)}
              onDoubleClick={() => !isMobile && onOpen(item)}
              onKeyDown={(e) => keyRow(e, item, index)}
              className={cn(
                "group border-b border-border outline-none focus-visible:bg-accent/60",
                isSel ? "bg-primary/10" : "hover:bg-accent/40",
                dropOn === item.id && "outline-2 -outline-offset-2 outline-primary",
              )}
              data-testid="file-row"
              data-kind={item.kind}
              draggable={canDrag || undefined}
              onDragStart={canDrag ? (e) => dragStart(e, item) : undefined}
              onDragEnd={canDrag ? endFilesDrag : undefined}
              {...dropProps(item)}
            >
              {showChecks && (
                <td className="w-10 px-2 py-1.5">
                  <input
                    type="checkbox"
                    className="size-4 align-middle accent-primary"
                    checked={isSel}
                    aria-label={t("selectItem", { name: item.name })}
                    onChange={() => toggle(item.id)}
                  />
                </td>
              )}
              <td className={cn("px-2", isMobile ? "py-2" : "py-1.5")}>
                <div className="flex min-w-0 items-center gap-2.5">
                  <FileTypeIcon type={item.file_type} className={isMobile ? "size-5" : undefined} />
                  <div className="min-w-0 flex-1">
                    <div className="flex min-w-0 items-center gap-2">
                      <button
                        type="button"
                        onClick={() => onOpen(item)}
                        className="min-w-0 truncate text-left hover:underline"
                        title={item.name}
                        data-testid="file-name"
                      >
                        {item.name}
                      </button>
                      {!isMobile && <FileTags tags={item.tags} className="hidden shrink flex-nowrap overflow-hidden xl:flex" />}
                    </div>
                    {(isMobile || (showPath && item.path)) && (
                      <div className="truncate text-xs text-muted-foreground">
                        {isMobile ? meta : null}
                        {showPath && item.path ? `${isMobile ? " · " : ""}${item.path}` : null}
                      </div>
                    )}
                    {isMobile && item.tags.length > 0 && <FileTags tags={item.tags} className="mt-0.5" />}
                  </div>
                </div>
              </td>
              {!isMobile && <td className="truncate px-2 py-1.5 text-xs text-muted-foreground">{fileDate(item.modified_at)}</td>}
              {!isMobile && <td className="px-2 py-1.5 text-right text-xs text-muted-foreground">{item.kind === "folder" ? "—" : fileSize(item.size)}</td>}
              {!isMobile && <td className="truncate px-2 py-1.5 text-xs text-muted-foreground">{typeLabel(item.file_type)}</td>}
              <td className="w-10 px-1 py-1">
                <ActionsMenu item={item} actions={actionsFor(item)} isMobile={isMobile} />
              </td>
            </tr>
          );
        })}
      </tbody>
    </table>
  );
}

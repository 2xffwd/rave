import type { DragEvent } from "react";
import { addDownloadToDrag } from "@/lib/dragOut";

/*
 * Moving files and folders by dragging them inside the Files view: a row
 * of the list onto a folder row, a folder of the tree, My files or a
 * breadcrumb. The drag carries the ids under a private type (never "Files",
 * so it is no upload), and the items' folders are kept here while it lasts:
 * a drag over a target only shows the types, not the data.
 *
 * The file under the pointer also goes along as a download (#123), so a drop
 * outside the browser saves it; the drag then allows copy as well as move,
 * and the targets here still ask for a move.
 */

export const FILES_DRAG_TYPE = "application/x-rave-files";

interface FilesDrag {
  /** The items dragged and the folder each is in. */
  items: { id: number; parent: number | null }[];
}

let current: FilesDrag | null = null;

/**
 * Starts a drag of `items` (the selection or one row), labelled `label`
 * beside the pointer. `out`: the file dragged, saved by a drop outside the
 * browser (one file, even with several selected; none for a folder).
 */
export function startFilesDrag(
  e: DragEvent,
  items: { id: number; parent_id: number | null }[],
  label: string,
  out?: { mime: string | null | undefined; name: string; path: string } | null,
) {
  current = { items: items.map((i) => ({ id: i.id, parent: i.parent_id })) };
  const dt = e.dataTransfer;
  dt.setData(FILES_DRAG_TYPE, JSON.stringify(items.map((i) => i.id)));
  dt.effectAllowed = "move";
  if (out) addDownloadToDrag(dt, out);
  if (typeof dt.setDragImage === "function" && typeof document !== "undefined") {
    const ghost = document.createElement("div");
    ghost.textContent = label;
    ghost.className = "fixed -top-96 left-0 max-w-64 truncate rounded-md bg-primary px-2.5 py-1 text-sm font-medium text-primary-foreground shadow-md";
    document.body.append(ghost);
    dt.setDragImage(ghost, -12, -8);
    setTimeout(() => ghost.remove(), 0);
  }
}

export function endFilesDrag() {
  current = null;
}

/** Whether `e` is a drag of items of the Files view (not files from the computer). */
export function isFilesDrag(e: { dataTransfer: DataTransfer | null }): boolean {
  return current !== null && Array.from(e.dataTransfer?.types ?? []).includes(FILES_DRAG_TYPE);
}

/**
 * The ids of the dragged items that go into `target` (null: My files). None
 * when an item is the target or above it (`chain`: the target and the
 * folders above it, as far as they are known; the server refuses the rest),
 * and the items already in `target` stay where they are.
 */
export function movableInto(target: number | null, chain: number[]): number[] {
  if (!current) return [];
  if (current.items.some((i) => i.id === target || chain.includes(i.id))) return [];
  return current.items.filter((i) => i.parent !== target).map((i) => i.id);
}

/**
 * The drag-over and drop of a move target. Each returns whether the event
 * was an internal drag (so an upload handler on the same element leaves it);
 * `setOver` marks the target while the items can be dropped on it.
 */
export function moveDropHandlers(target: number | null, chain: number[], onMove: (ids: number[], target: number | null) => void, setOver: (over: boolean) => void) {
  return {
    onDragOver: (e: DragEvent): boolean => {
      if (!isFilesDrag(e)) return false;
      if (movableInto(target, chain).length === 0) {
        setOver(false);
        return true;
      }
      e.preventDefault();
      e.stopPropagation();
      e.dataTransfer.dropEffect = "move";
      setOver(true);
      return true;
    },
    onDrop: (e: DragEvent): boolean => {
      if (!isFilesDrag(e)) return false;
      e.preventDefault();
      e.stopPropagation();
      setOver(false);
      const ids = movableInto(target, chain);
      endFilesDrag();
      if (ids.length > 0) onMove(ids, target);
      return true;
    },
  };
}

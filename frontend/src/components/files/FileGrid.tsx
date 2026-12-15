"use client";

import { useRef, useState, type KeyboardEvent, type MouseEvent, type PointerEvent, type ReactNode } from "react";
import { ContextMenu } from "radix-ui";
import { LayoutGrid, List } from "lucide-react";
import { endFilesDrag } from "@/lib/filesDrag";
import { fileThumbUrl } from "@/hooks/useFiles";
import { useThumbnail } from "@/hooks/useThumbnail";
import { useServerCapability } from "@/hooks/usePgp";
import { useTranslations } from "@/lib/i18n";
import { officeKind } from "@/lib/officeTypes";
import { cn } from "@/lib/utils";
import { useUiStore, type FilesViewMode, type FilesViewPlace } from "@/stores/useUiStore";
import type { FileEntry } from "@/types/files";
import { ActionsMenu, FileContextMenu, openMenuAt, useClickSelect, useDragItems, useFolderDrop, type FileAction, type RowMenu } from "./FileTable";
import { FileTypeIcon, fileDate, fileSize } from "./parts";

/** A press this long on a tile (touch) opens its actions. */
const LONG_PRESS_MS = 500;

/**
 * The List / Grid switch of the Files header (#108), remembered in this
 * browser with the other layout choices: one for My files (its folders and
 * search), one each for Mail attachments and Chat files (`place`, #115).
 */
export function FilesViewToggle({ place }: { place?: FilesViewPlace }) {
  const t = useTranslations("files.view");
  const view = useFilesView(place);
  const setFilesView = useUiStore((s) => s.setFilesView);
  const setPlaceView = useUiStore((s) => s.setFilesPlaceView);
  const setView = (v: FilesViewMode) => (place ? setPlaceView(place, v) : setFilesView(v));
  const option = (value: FilesViewMode, label: string, icon: ReactNode) => (
    <button
      type="button"
      aria-pressed={view === value}
      aria-label={label}
      title={label}
      onClick={() => setView(value)}
      className={cn(
        "flex size-7 items-center justify-center rounded text-muted-foreground hover:text-foreground",
        view === value && "bg-background text-foreground shadow-sm",
      )}
      data-testid={`files-view-${value}`}
    >
      {icon}
    </button>
  );
  return (
    <div role="group" aria-label={t("label")} className="flex shrink-0 items-center gap-0.5 rounded-md bg-muted p-0.5">
      {option("list", t("list"), <List className="size-4" />)}
      {option("grid", t("grid"), <LayoutGrid className="size-4" />)}
    </div>
  );
}

/** How `place` (none: My files) is shown, list or grid. */
export function useFilesView(place?: FilesViewPlace): FilesViewMode {
  return useUiStore((s) => (place ? s.filesPlaceViews[place] : s.filesView));
}

/**
 * Where an arrow key goes from tile `index` of `count` laid out in rows of
 * `cols`: left and right through the order, up and down a row (Down from
 * the row before a shorter last row lands on its last tile). `null`: nowhere.
 */
export function gridMove(key: string, index: number, count: number, cols: number): number | null {
  const c = Math.max(1, cols);
  switch (key) {
    case "ArrowLeft":
      return index > 0 ? index - 1 : null;
    case "ArrowRight":
      return index < count - 1 ? index + 1 : null;
    case "ArrowUp":
      return index - c >= 0 ? index - c : null;
    case "ArrowDown":
      if (Math.floor(index / c) >= Math.floor((count - 1) / c)) return null;
      return Math.min(index + c, count - 1);
    case "Home":
      return 0;
    case "End":
      return count - 1;
    default:
      return null;
  }
}

/** Tiles in the first row of the laid-out grid. */
export function columnsOf(tiles: HTMLElement[]): number {
  if (tiles.length === 0) return 1;
  const top = tiles[0].getBoundingClientRect().top;
  const n = tiles.findIndex((el) => el.getBoundingClientRect().top > top + 1);
  return n === -1 ? tiles.length : Math.max(1, n);
}

/** Videos the server takes a frame of (with ffmpeg, capability `video_thumbs`): by the name, else the type. Mirrors the backend's `ocr::video::is_video`. */
const VIDEO_NAME = /\.(mp4|m4v|mov|qt|webm|mkv)$/i;
const VIDEO_TYPES: ReadonlySet<string> = new Set(["video/mp4", "video/x-m4v", "video/quicktime", "video/webm", "video/x-matroska"]);

export function isVideoFile(mime: string, name: string): boolean {
  return VIDEO_NAME.test(name) || VIDEO_TYPES.has(mime.split(";")[0].trim().toLowerCase());
}

/** Which kinds of thumbnails this server makes beyond pictures and PDFs: Office documents (an office converter) and videos (ffmpeg). */
export interface ThumbCaps {
  office: boolean;
  video: boolean;
}

export function useThumbCaps(): ThumbCaps {
  return { office: useServerCapability("office_preview", false), video: useServerCapability("video_thumbs", false) };
}

/** What the server can make a thumbnail of, for a file of this type (`file_type`), content type and name: a picture (`cover`), a page (`page`: a PDF, an Office document with a converter) or a video frame (`cover`); `null`: none, the type's icon. */
export function thumbFitOf(fileType: string, mime: string, name: string, can: ThumbCaps): "cover" | "page" | null {
  if (fileType === "images") return "cover";
  if (fileType === "pdf") return "page";
  // The same test as the server's (type and name must agree): text files and CSV are no Office documents.
  if (officeKind(mime, name)) return can.office ? "page" : null;
  if (isVideoFile(mime, name)) return can.video ? "cover" : null;
  return null;
}

/** [`thumbFitOf`] for an item of Files (folders have none). */
export function thumbFit(item: FileEntry, can: ThumbCaps): "cover" | "page" | null {
  return item.kind === "file" ? thumbFitOf(item.file_type, item.mime, item.name, can) : null;
}

/**
 * A thumbnail from the server (a picture, the first page of a PDF or an
 * Office document, a frame of a video) over the type's icon: the icon shows
 * until the thumbnail has loaded (the server may still be making it), and
 * stays when there is none.
 */
function Thumb({ item, fit }: { item: FileEntry; fit: "cover" | "page" | null }) {
  const { target, url, onError } = useThumbnail(fit ? fileThumbUrl(item) : null);
  const [shown, setShown] = useState<string | null>(null);
  const loaded = !!url && shown === url;
  const icon = <FileTypeIcon type={item.file_type} className="size-12 sm:size-14" />;
  const img = url && (
    // eslint-disable-next-line @next/next/no-img-element -- an API image, not a static asset
    <img
      src={url}
      data-src={fileThumbUrl(item)}
      alt=""
      decoding="async"
      draggable={false}
      onLoad={() => setShown(url)}
      onError={onError}
      // A page is shown whole as a sheet, a picture or a video frame fills the tile.
      className={fit === "page" ? PAGE_SHEET : cn("absolute inset-0 size-full object-cover", !loaded && "opacity-0")}
      data-testid="file-thumb"
    />
  );
  return (
    <div ref={target} className="relative flex size-full items-center justify-center">
      {!loaded && icon}
      {img && fit === "page" ? <div className={cn(PAGE_BACKDROP, !loaded && "opacity-0")}>{img}</div> : img}
    </div>
  );
}

/**
 * Behind a page's thumbnail (a PDF, an Office document): a tile a shade
 * darker in the light theme, so a white page stands out from the card.
 */
export const PAGE_BACKDROP = "absolute inset-0 flex items-center justify-center bg-foreground/[0.07] p-2 dark:bg-transparent sm:p-2.5";
/** A page's thumbnail as a sheet of paper: whole, with a thin edge and a shadow. Not for photos. */
export const PAGE_SHEET =
  "max-h-full max-w-full rounded-[2px] bg-white object-contain shadow-[0_1px_3px_rgb(0_0_0/0.2)] ring-1 ring-black/10 dark:shadow-[0_1px_3px_rgb(0_0_0/0.6)] dark:ring-white/10";

/** The tiles' layout: two or three across on a phone, as many as fit on a wider screen. */
export const GRID_TILES = "grid grid-cols-2 gap-2 min-[420px]:grid-cols-3 sm:grid-cols-[repeat(auto-fill,minmax(9.5rem,1fr))] sm:gap-3";

/** A tile's frame (its border and selection colours are the caller's). */
export const TILE =
  "group relative flex min-w-0 cursor-default select-none flex-col [-webkit-touch-callout:none] overflow-hidden rounded-lg border outline-none transition-colors focus-visible:ring-2 focus-visible:ring-ring";

/** A tile's content: the thumbnail (or icon) above the name and a line of size, date and `extra`. */
export function TileFace({ thumb, name, meta, extra }: { thumb: ReactNode; name: string; meta: ReactNode; extra?: ReactNode }) {
  return (
    <>
      <div className="flex aspect-[4/3] items-center justify-center overflow-hidden bg-muted/50 dark:bg-muted/30">{thumb}</div>
      <div className="min-w-0 px-2 py-1.5">
        <div className="truncate text-sm" data-testid="file-tile-name">
          {name}
        </div>
        <div className="flex min-w-0 items-center gap-1 text-xs text-muted-foreground">
          <span className="truncate">{meta}</span>
          {extra}
        </div>
      </div>
    </>
  );
}

/**
 * A place as tiles (#108): folders first, then files, each with a
 * thumbnail (a picture's own, the first page of a PDF or an Office document,
 * a frame of a video, made by the server) or its type's icon, the name and the size and date. It behaves as the list: a click selects
 * (Ctrl/⌘ adds, Shift a range), a double click opens (a phone: a tap), the
 * arrow keys move across the rows (selecting; Ctrl only moves), Enter opens,
 * Space toggles, the context menu (right-click, Shift+F10, a long press on
 * a phone, the ⋯) is the list's, and tiles are dragged onto folder tiles,
 * the tree or the path to move them.
 */
export function FileGrid({
  items,
  isMobile,
  selected,
  onSelect,
  onOpen,
  actionsFor,
  label,
  selecting = false,
  dropOnFolders = true,
  onMoveInto,
  menuFor,
}: {
  items: FileEntry[];
  isMobile: boolean;
  selected: Set<number>;
  onSelect: (ids: Set<number>, last?: number) => void;
  onOpen: (item: FileEntry) => void;
  actionsFor: (item: FileEntry) => FileAction[];
  label: string;
  /** Phones: checkboxes shown (selecting from the ⋯ sheet). */
  selecting?: boolean;
  /** Uploads dropped on a folder tile go into it. */
  dropOnFolders?: boolean;
  /** Tiles can be dragged (desktop) and dropped on folder tiles, which moves them there. */
  onMoveInto?: (ids: number[], target: number | null) => void;
  /** The context menu of a tile (desktop); without it the tile's ⋯ actions. */
  menuFor?: (item: FileEntry) => RowMenu;
}) {
  const t = useTranslations("files");
  const { toggle, selectOne, selectRange, click } = useClickSelect(items, selected, onSelect);
  const dragStart = useDragItems(items, selected);
  const { dropOn, dropProps } = useFolderDrop(dropOnFolders, onMoveInto);
  const [menuItem, setMenuItem] = useState<FileEntry | null>(null);
  const [sheetFor, setSheetFor] = useState<number | null>(null);
  const menuTile = useRef<HTMLElement | null>(null);
  const grid = useRef<HTMLDivElement>(null);
  const press = useRef<{ timer: ReturnType<typeof setTimeout> | null; fired: boolean }>({ timer: null, fired: false });
  const showChecks = !isMobile || selecting || selected.size > 0;
  const canDrag = !!onMoveInto && !isMobile;
  const thumbsOf = useThumbCaps();

  const tiles = () => Array.from(grid.current?.querySelectorAll<HTMLElement>("[data-testid=file-tile]") ?? []);

  const clickTile = (e: MouseEvent, item: FileEntry) => {
    if ((e.target as HTMLElement).closest("button, a, input, [role=menuitem]")) return;
    if (press.current.fired) {
      press.current.fired = false;
      return;
    }
    if (isMobile) {
      if (selecting || selected.size > 0) toggle(item.id);
      else onOpen(item);
      return;
    }
    click(e, item);
  };

  /** A right-click on a tile not selected selects it alone; the menu then opens (the grid's trigger). */
  const tileMenu = (e: MouseEvent<HTMLElement>, item: FileEntry) => {
    if (isMobile) {
      // A long press on a phone: the tile's actions sheet, not the browser's menu.
      e.preventDefault();
      setSheetFor(item.id);
      return;
    }
    if (e.clientX === 0 && e.clientY === 0) {
      e.preventDefault();
      e.stopPropagation();
      openMenuAt(e.currentTarget);
      return;
    }
    if (!selected.has(item.id)) selectOne(item.id);
    menuTile.current = e.currentTarget;
    setMenuItem(item);
  };

  const pressStart = (e: PointerEvent, item: FileEntry) => {
    if (e.pointerType !== "touch" || (e.target as HTMLElement).closest("button, input")) return;
    press.current.fired = false;
    if (press.current.timer) clearTimeout(press.current.timer);
    press.current.timer = setTimeout(() => {
      press.current.timer = null;
      press.current.fired = true;
      setSheetFor(item.id);
    }, LONG_PRESS_MS);
  };
  const pressEnd = () => {
    if (press.current.timer) clearTimeout(press.current.timer);
    press.current.timer = null;
  };

  const keyTile = (e: KeyboardEvent<HTMLElement>, item: FileEntry, index: number) => {
    if (!isMobile && (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10"))) {
      e.preventDefault();
      openMenuAt(e.currentTarget);
      return;
    }
    if (e.target !== e.currentTarget) return;
    if (e.key === "Enter") {
      e.preventDefault();
      onOpen(item);
      return;
    }
    if (e.key === " ") {
      e.preventDefault();
      toggle(item.id);
      return;
    }
    // Alt+↑ is the panel's (up a folder).
    if (e.altKey) return;
    const all = tiles();
    const to = gridMove(e.key, index, all.length, columnsOf(all));
    if (to === null) {
      if (e.key.startsWith("Arrow")) e.preventDefault();
      return;
    }
    e.preventDefault();
    all[to]?.focus();
    const target = items[to];
    if (!target || e.ctrlKey || e.metaKey) return;
    if (e.shiftKey) selectRange(target.id);
    else selectOne(target.id);
  };

  // The item may have gone (moved, deleted) while its menu was open.
  const menuTarget = menuItem && items.find((i) => i.id === menuItem.id);
  const menu: RowMenu | null = menuTarget ? (menuFor?.(menuTarget) ?? { label: t("actionsFor", { name: menuTarget.name }), actions: actionsFor(menuTarget) }) : null;

  return (
    <ContextMenu.Root>
      <ContextMenu.Trigger asChild disabled={isMobile}>
        <div
          ref={grid}
          role="grid"
          aria-label={label}
          aria-multiselectable
          className="p-2 sm:p-3"
          data-testid="file-grid"
        >
          <div role="row" className={GRID_TILES}>
            {items.map((item, index) => {
              const isSel = selected.has(item.id);
              const meta = item.kind === "folder" ? fileDate(item.modified_at) : `${fileSize(item.size)} · ${fileDate(item.modified_at)}`;
              return (
                <div
                  key={item.id}
                  role="gridcell"
                  tabIndex={0}
                  aria-selected={isSel}
                  aria-label={item.name}
                  title={item.path ? `${item.name}\n${item.path}` : item.name}
                  onClick={(e) => clickTile(e, item)}
                  onDoubleClick={() => !isMobile && onOpen(item)}
                  // A double-click's second press would select words on the page the folder opens to.
                  onMouseDown={(e) => e.detail > 1 && e.preventDefault()}
                  onKeyDown={(e) => keyTile(e, item, index)}
                  onContextMenu={(e) => tileMenu(e, item)}
                  onPointerDown={isMobile ? (e) => pressStart(e, item) : undefined}
                  onPointerUp={isMobile ? pressEnd : undefined}
                  onPointerMove={isMobile ? pressEnd : undefined}
                  onPointerCancel={isMobile ? pressEnd : undefined}
                  aria-keyshortcuts={isMobile ? undefined : "Shift+F10"}
                  className={cn(
                    TILE,
                    isSel ? "border-primary/60 bg-primary/10" : "border-border hover:bg-accent/40",
                    dropOn === item.id && "ring-2 ring-primary",
                  )}
                  data-testid="file-tile"
                  data-kind={item.kind}
                  draggable={canDrag || undefined}
                  onDragStart={canDrag ? (e) => dragStart(e, item) : undefined}
                  onDragEnd={canDrag ? endFilesDrag : undefined}
                  {...dropProps(item)}
                >
                  <TileFace
                    thumb={<Thumb item={item} fit={thumbFit(item, thumbsOf)} />}
                    name={item.name}
                    meta={meta}
                    extra={
                      item.tags.length > 0 && (
                        <span role="img" className="ml-auto flex shrink-0 gap-0.5" aria-label={item.tags.map((x) => x.name).join(", ")}>
                          {item.tags.slice(0, 4).map((x) => (
                            <span key={x.id} className="size-2 rounded-full" style={{ backgroundColor: x.color }} title={x.name} />
                          ))}
                        </span>
                      )
                    }
                  />
                  {showChecks && (
                    <input
                      type="checkbox"
                      className={cn(
                        "absolute left-2 top-2 size-4 accent-primary transition-opacity",
                        !isMobile && !isSel && selected.size === 0 && "opacity-0 group-hover:opacity-100 group-focus-visible:opacity-100 focus-visible:opacity-100",
                      )}
                      checked={isSel}
                      aria-label={t("selectItem", { name: item.name })}
                      onChange={() => toggle(item.id)}
                    />
                  )}
                  <div
                    className={cn(
                      "absolute right-1 top-1 rounded-md bg-background/80 backdrop-blur-sm",
                      !isMobile && !isSel && "opacity-0 group-hover:opacity-100 group-focus-visible:opacity-100 focus-within:opacity-100",
                    )}
                  >
                    <ActionsMenu
                      item={item}
                      actions={actionsFor(item)}
                      isMobile={isMobile}
                      open={isMobile ? sheetFor === item.id : undefined}
                      onOpenChange={isMobile ? (o) => setSheetFor(o ? item.id : null) : undefined}
                    />
                  </div>
                </div>
              );
            })}
          </div>
        </div>
      </ContextMenu.Trigger>
      <FileContextMenu menu={menu} returnTo={menuTile} />
    </ContextMenu.Root>
  );
}

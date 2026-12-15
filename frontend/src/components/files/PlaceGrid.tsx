"use client";

import type { ReactNode } from "react";
import { useThumbnail } from "@/hooks/useThumbnail";
import { dragOutHandler } from "@/lib/dragOut";
import { cn } from "@/lib/utils";
import { GRID_TILES, PAGE_BACKDROP, PAGE_SHEET, TILE, TileFace } from "./FileGrid";
import { FileTypeIcon } from "./parts";

/**
 * A file's thumbnail in a row of Mail attachments or Chat files (#115):
 * 32 px in the icon's fixed slot, fetched once the row is near the screen
 * (through the shared queue, `useThumbnail`), a picture cropped to fill it
 * and a PDF page shown whole (`contain`). Without `src`, until it is here,
 * or when there is none, the type's icon.
 */
export function RowThumb({ src, type, contain = false, isMobile, testId }: { src: string | null; type: string; contain?: boolean; isMobile: boolean; testId: string }) {
  const { target, url, onError } = useThumbnail(src);
  return (
    <span ref={target} className="flex size-8 shrink-0 items-center justify-center overflow-hidden rounded" data-testid={testId}>
      {url ? (
        // eslint-disable-next-line @next/next/no-img-element -- served by the API, not a static asset
        <img
          src={url}
          data-src={src ?? undefined}
          alt=""
          decoding="async"
          width={32}
          height={32}
          onError={onError}
          className={cn("size-8 bg-muted", contain ? "object-contain" : "object-cover")}
        />
      ) : (
        <FileTypeIcon type={type} className={isMobile ? "size-5" : undefined} />
      )}
    </span>
  );
}

/** A tile's thumbnail, as the Files grid shows one: the picture filling the tile, a page whole, else (and until it is here) the type's icon. */
function TileThumb({ src, type, contain }: { src: string | null; type: string; contain: boolean }) {
  const { target, url, onError } = useThumbnail(src);
  return (
    <div ref={target} className="relative flex size-full items-center justify-center">
      {url ? (
        contain ? (
          // A page (PDF, Office document) as a sheet of paper on a darker tile.
          <div className={PAGE_BACKDROP}>
            {/* eslint-disable-next-line @next/next/no-img-element -- served by the API, not a static asset */}
            <img src={url} data-src={src ?? undefined} alt="" decoding="async" draggable={false} onError={onError} className={PAGE_SHEET} data-testid="file-thumb" />
          </div>
        ) : (
          // eslint-disable-next-line @next/next/no-img-element -- served by the API, not a static asset
          <img src={url} data-src={src ?? undefined} alt="" decoding="async" draggable={false} onError={onError} className="size-full object-cover" data-testid="file-thumb" />
        )
      ) : (
        <FileTypeIcon type={type} className="size-12 sm:size-14" />
      )}
    </div>
  );
}

export interface PlaceTile {
  key: string;
  name: string;
  /** Size, date and the like, one line. */
  meta: string;
  /** Where its thumbnail is; null: the type's icon. */
  thumb: string | null;
  /** A page (PDF): shown whole, not cropped. */
  contain?: boolean;
  type: string;
  open: () => void;
  /** Its ⋯ menu, the row's. */
  actions: ReactNode;
  /** The file to save when the tile is dragged out of the browser (#123); its API path. */
  dragOut?: { mime: string | null | undefined; name: string; path: string };
}

export interface PlaceTileGroup {
  key: string;
  /** Above the group's tiles (a message, a chat); none in one flat list. */
  header?: ReactNode;
  tiles: PlaceTile[];
}

/**
 * Mail attachments or Chat files as tiles (#115), with the Files grid's
 * layout and tile face: under each group's header (the message, the chat)
 * its files, or one run of tiles for the flat list. A tile opens the
 * preview; its ⋯ (always shown on a phone, on hover or focus on a desktop)
 * is the row's menu. On a desktop a tile can be dragged out of the browser
 * to save the file there.
 */
export function PlaceGrid({ groups, label, isMobile }: { groups: PlaceTileGroup[]; label: string; isMobile: boolean }) {
  return (
    <div aria-label={label} role="region" className="space-y-4 p-2 sm:p-3" data-testid="place-grid">
      {groups.map((g) => (
        <section key={g.key} data-testid="place-grid-group">
          {g.header && <div className="px-1 pb-2">{g.header}</div>}
          <ul className={GRID_TILES}>
            {g.tiles.map((tile) => (
              <li
                key={tile.key}
                className={cn(TILE, "border-border hover:bg-accent/40 focus-within:ring-2 focus-within:ring-ring")}
                title={tile.name}
                data-testid="place-tile"
                draggable={(!isMobile && !!tile.dragOut) || undefined}
                onDragStart={!isMobile && tile.dragOut ? dragOutHandler(tile.dragOut) : undefined}
              >
                <button type="button" onClick={tile.open} className="flex min-w-0 flex-col text-left outline-none" aria-label={tile.name}>
                  <TileFace thumb={<TileThumb src={tile.thumb} type={tile.type} contain={!!tile.contain} />} name={tile.name} meta={tile.meta} />
                </button>
                <div
                  className={cn(
                    "absolute right-1 top-1 rounded-md bg-background/80 backdrop-blur-sm",
                    !isMobile && "opacity-0 group-hover:opacity-100 focus-within:opacity-100",
                  )}
                >
                  {tile.actions}
                </div>
              </li>
            ))}
          </ul>
        </section>
      ))}
    </div>
  );
}

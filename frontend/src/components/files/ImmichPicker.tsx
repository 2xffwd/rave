"use client";

import { Check, Loader2, Search } from "lucide-react";
import { useState } from "react";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import { immichAttachable, immichInsertable, immichThumbUrl, useImmichAssets } from "@/hooks/useImmich";
import { useThumbnail } from "@/hooks/useThumbnail";
import { MAX_ATTACHMENT_BYTES } from "@/lib/draftUpload";
import { formatFileSize } from "@/lib/i18n/format";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { ImmichAsset } from "@/types/files";
import { FileTypeIcon, fileDate } from "./parts";

function Thumb({ asset }: { asset: ImmichAsset }) {
  const { target, url, onError } = useThumbnail(immichThumbUrl(asset));
  return (
    <span ref={target} className="flex size-full items-center justify-center bg-muted">
      {url ? (
        // eslint-disable-next-line @next/next/no-img-element -- served by the API, not a static asset
        <img src={url} alt="" decoding="async" draggable={false} onError={onError} className="size-full object-cover" />
      ) : (
        <FileTypeIcon type={asset.file_type} className="size-8" />
      )}
    </span>
  );
}

/**
 * Photos of the user's Immich server to pick (Attach from Files → Immich):
 * the timeline newest first, or what the search finds (smart search where
 * the server has it). `picked` by id. With `imagesOnly` (Insert image in
 * the composer) only pictures are listed and pickable, whatever their size:
 * their preview goes in, not the original.
 */
export function ImmichPicker({
  picked,
  onToggle,
  imagesOnly = false,
}: {
  picked: Map<string, ImmichAsset>;
  onToggle: (a: ImmichAsset) => void;
  imagesOnly?: boolean;
}) {
  const t = useTranslations("files.immich");
  const tf = useTranslations("files");
  const [text, setText] = useState("");
  const q = useDebouncedValue(text.trim(), 400);
  const assets = useImmichAssets({ q: q || undefined, ...(imagesOnly ? { type: "image" as const } : {}) }, true, 60);
  const items = (assets.data?.pages ?? []).flatMap((p) => p.items);
  return (
    <div className="flex min-h-0 flex-1 flex-col gap-2" data-testid="immich-picker">
      <div className="flex items-center gap-2 rounded-md border border-border px-2">
        <Search className="size-4 text-muted-foreground" aria-hidden />
        <input
          type="search"
          value={text}
          onChange={(e) => setText(e.target.value)}
          placeholder={t("searchPlaceholder")}
          aria-label={t("searchLabel")}
          className="h-9 min-w-0 flex-1 bg-transparent text-sm outline-none"
        />
      </div>
      <div className="min-h-48 flex-1 overflow-y-auto rounded-md border border-border p-2">
        {assets.isLoading ? (
          <div className="flex justify-center p-6">
            <Loader2 className="size-5 animate-spin text-muted-foreground" />
          </div>
        ) : assets.isError ? (
          <p className="p-6 text-center text-sm text-muted-foreground">{(assets.error as Error).message}</p>
        ) : items.length === 0 ? (
          <p className="p-6 text-center text-sm text-muted-foreground">{q ? tf("noResults") : t("empty")}</p>
        ) : (
          <ul className="grid grid-cols-[repeat(auto-fill,minmax(6.5rem,1fr))] gap-2">
            {items.map((a) => {
              const ok = imagesOnly ? immichInsertable(a) : immichAttachable(a);
              const on = picked.has(a.id);
              const why = imagesOnly ? tf("notAPicture") : tf("tooLargeToAttach", { max: formatFileSize(MAX_ATTACHMENT_BYTES) });
              const title = ok ? `${a.filename} · ${fileDate(a.date)}` : `${a.filename} · ${why}`;
              return (
                <li key={a.id}>
                  <button
                    type="button"
                    aria-pressed={on}
                    aria-label={a.filename}
                    title={title}
                    disabled={!ok}
                    onClick={() => onToggle(a)}
                    className={cn(
                      "relative block aspect-square w-full overflow-hidden rounded-md border-2 border-transparent disabled:opacity-50",
                      on && "border-primary",
                    )}
                  >
                    <Thumb asset={a} />
                    {on && (
                      <span className="absolute right-1 top-1 flex size-5 items-center justify-center rounded-full bg-primary text-primary-foreground">
                        <Check className="size-3.5" aria-hidden />
                      </span>
                    )}
                  </button>
                </li>
              );
            })}
          </ul>
        )}
        {assets.hasNextPage && (
          <div className="flex justify-center p-2">
            <button
              type="button"
              onClick={() => void assets.fetchNextPage()}
              disabled={assets.isFetchingNextPage}
              className="inline-flex items-center gap-1.5 rounded-md border border-border px-3 py-1 text-sm hover:bg-accent disabled:opacity-60"
            >
              {assets.isFetchingNextPage && <Loader2 className="size-3.5 animate-spin" aria-hidden />}
              {tf("loadMore")}
            </button>
          </div>
        )}
      </div>
    </div>
  );
}

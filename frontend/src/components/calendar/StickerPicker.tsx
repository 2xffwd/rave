"use client";

import { useMemo, useState } from "react";
import { X } from "lucide-react";
import { Sheet, SheetClose, SheetTitle } from "@/components/ui/Sheet";
import { cn } from "@/lib/utils";
import { useTranslations } from "@/lib/i18n";
import { formatCalendarDate } from "@/lib/i18n/format";
import type { StickerDef } from "@/types/sticker";

type StickerPickerProps = {
  open: boolean;
  date: Date | null;
  /** Currently assigned sticker_id for this date, if any. */
  currentStickerId: string | null;
  catalog: StickerDef[];
  onSelect: (stickerId: string) => void;
  onRemove: () => void;
  onClose: () => void;
};

export function StickerPicker({
  open,
  date,
  currentStickerId,
  catalog,
  onSelect,
  onRemove,
  onClose,
}: StickerPickerProps) {
  const t = useTranslations("calendar.stickers");
  const tc = useTranslations("common");
  const categories = useMemo(() => {
    const seen = new Set<string>();
    const order: string[] = [];
    for (const s of catalog) {
      if (!seen.has(s.category)) { seen.add(s.category); order.push(s.category); }
    }
    return order;
  }, [catalog]);

  const [activeCategory, setActiveCategory] = useState<string | null>(null);

  const selectedCategory =
    activeCategory && categories.includes(activeCategory)
      ? activeCategory
      : categories[0] ?? "";

  const visible = useMemo(
    () => catalog.filter((s) => s.category === selectedCategory),
    [ catalog, selectedCategory ],
  );

  const label = date ? formatCalendarDate(date, "dayMonthLong") : "";

  // A modal sheet from the bottom (the shared Sheet): focus kept in it and
  // given back, Escape and a tap outside close it.
  return (
    <Sheet
      open={open}
      onClose={onClose}
      handle={false}
      testId="sticker-picker"
      className="z-[80] mx-auto max-h-[70vh] max-w-md overflow-hidden border-0 bg-background pb-0"
      overlayClassName="z-[80]"
      header={
        <div className="flex shrink-0 items-center justify-between border-b border-border px-4 py-3">
          <SheetTitle className="text-sm font-medium text-foreground">
            {t("title", { date: label })}
          </SheetTitle>
          <SheetClose
            aria-label={tc("close")}
            className="rounded-full p-1 text-muted-foreground hover:bg-accent"
          >
            <X className="size-4" />
          </SheetClose>
        </div>
      }
    >
      {/* Category tabs */}
      <div className="flex gap-1 overflow-x-auto px-3 pt-2 pb-1 scrollbar-none">
        {categories.map((cat) => (
          <button
            key={cat}
            type="button"
            onClick={() => setActiveCategory(cat)}
            className={cn(
              "shrink-0 rounded-full px-3 py-1 text-xs font-medium capitalize transition-colors",
              cat === selectedCategory
                ? "bg-primary text-primary-foreground"
                : "bg-muted text-muted-foreground hover:bg-muted/80",
            )}
          >
            {cat}
          </button>
        ))}
      </div>

      {/* Sticker grid */}
      <div className="flex-1 overflow-y-auto px-3 py-2">
        <div className="grid grid-cols-5 gap-2">
          {visible.map((s) => (
            <button
              key={s.id}
              type="button"
              onClick={() => { onSelect(s.id); onClose(); }}
              className={cn(
                "flex aspect-square items-center justify-center rounded-xl p-1 transition-colors hover:bg-accent",
                s.id === currentStickerId && "ring-2 ring-primary bg-accent",
              )}
              title={s.label}
            >
              {/* Sticker assets are pre-resized/re-encoded to WebP at their actual max
                  render size (see frontend/scripts/optimize-stickers.mjs) - next/image
                  would add no benefit here (static export has no server to run its
                  optimizer) and animated stickers need src to stay a plain file path. */}
              {/* eslint-disable-next-line @next/next/no-img-element */}
              <img
                src={`/stickers/${s.file}`}
                alt={s.label}
                className="h-full w-full object-contain"
                loading="lazy"
              />
            </button>
          ))}
        </div>
      </div>

      {/* Remove button - only shown if a sticker is already set */}
      {currentStickerId && (
        <div className="border-t border-border px-4 py-2">
          <button
            type="button"
            onClick={() => { onRemove(); onClose(); }}
            className="w-full rounded-lg py-2 text-sm text-destructive hover:bg-destructive/10"
          >
            {t("remove")}
          </button>
        </div>
      )}
    </Sheet>
  );
}

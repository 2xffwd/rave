"use client";

import { useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/Dialog";
import { cn } from "@/lib/utils";
import {
  IMAGE_SIZES,
  formatBytes,
  resizeImage,
  scaledSize,
  type ImageInfo,
  type ImageSize,
} from "@/lib/imageResize";
import { useTranslations } from "@/lib/i18n";

interface ImageSizeDialogProps {
  file: File;
  info: ImageInfo;
  onChoose: (size: ImageSize | null, remember: boolean) => void;
}

/** Asks how large an inserted image should be; shows each option's real size. */
export function ImageSizeDialog({ file, info, onChoose }: ImageSizeDialogProps) {
  const t = useTranslations("compose.imageSize");
  const tc = useTranslations("common");
  const [choice, setChoice] = useState<ImageSize>("medium");
  const [remember, setRemember] = useState(false);
  const [bytes, setBytes] = useState<Partial<Record<ImageSize, number>>>({ original: file.size });

  // Encode each size once to show what it will weigh (fast for a few images).
  useEffect(() => {
    let cancelled = false;
    (async () => {
      for (const s of IMAGE_SIZES) {
        try {
          const out = await resizeImage(file, s.maxSide);
          if (cancelled) return;
          setBytes((b) => ({ ...b, [s.id]: out.size }));
        } catch {
          // Leave the size unknown.
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [file]);

  const options: { id: ImageSize; label: string; dims: ImageInfo }[] = [
    ...IMAGE_SIZES.map((s) => ({ id: s.id as ImageSize, label: t(s.id), dims: scaledSize(info, s.maxSide) })),
    { id: "original", label: t("original"), dims: info },
  ];

  return (
    <Dialog
      title={t("title")}
      description={<span className="block truncate text-xs">{file.name}</span>}
      onClose={() => onChoose(null, false)}
      size="sm"
      // Phones: a centred card, not a bottom sheet over the text being edited.
      mobile="center"
      // Enter inserts the chosen size, wherever focus is (as before).
      onKeyDown={(e) => {
        if (e.key !== "Enter") return;
        e.preventDefault();
        e.stopPropagation();
        onChoose(choice, remember);
      }}
      footer={
        <>
          <Button variant="outline" size="sm" onClick={() => onChoose(null, false)}>
            {tc("cancel")}
          </Button>
          <Button size="sm" onClick={() => onChoose(choice, remember)}>
            {t("insert")}
          </Button>
        </>
      }
    >
      <div className="space-y-1" role="radiogroup" aria-label={t("title")}>
        {options.map((o) => (
          <button
            key={o.id}
            type="button"
            role="radio"
            aria-checked={choice === o.id}
            onClick={() => setChoice(o.id)}
            onDoubleClick={() => onChoose(o.id, remember)}
            className={cn(
              "flex w-full items-center gap-3 rounded-md border px-3 py-2 text-left text-sm transition-colors",
              choice === o.id ? "border-primary bg-primary/10" : "border-border hover:bg-accent",
            )}
          >
            <span className="flex-1 font-medium">{o.label}</span>
            <span className="text-xs text-muted-foreground">
              {o.dims.width}×{o.dims.height}
            </span>
            <span className="w-16 text-right text-xs text-muted-foreground">
              {bytes[o.id] !== undefined ? formatBytes(bytes[o.id]!) : "…"}
            </span>
          </button>
        ))}
      </div>

      <p className="mt-2 text-[11px] text-muted-foreground">{t("metadataHint")}</p>

      <label className="mt-3 flex items-center gap-2 text-xs">
        <input type="checkbox" checked={remember} onChange={(e) => setRemember(e.target.checked)} />
        {t("remember")}
      </label>
    </Dialog>
  );
}

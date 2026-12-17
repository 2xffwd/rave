"use client";

import { useEffect, useRef } from "react";
import dynamic from "next/dynamic";
import { Code2, FileText, Shapes, type LucideIcon } from "lucide-react";
import { isUnrenderedType } from "@/lib/notebook";
import { cn } from "@/lib/utils";

const EmojiPicker = dynamic(() => import("@/components/mail/EmojiPicker").then((m) => m.EmojiPicker), { ssr: false });

/** The default icon of a note of this kind (no emoji of its own). */
export function noteKindIcon(note: { kind: string; source_type: string } | null | undefined): LucideIcon {
  if (!note) return FileText;
  return isUnrenderedType(note.source_type) ? Shapes : note.kind === "code" ? Code2 : FileText;
}

/**
 * A note's icon: its emoji when it has one (the `iconEmoji` label, or
 * Trilium's icon as an emoji), else the default icon of its kind.
 */
export function NoteIcon({
  icon,
  fallback: Fallback = FileText,
  className,
}: {
  icon: string | null | undefined;
  fallback?: LucideIcon;
  /** Size and colour of the default icon; the emoji takes the same box. */
  className?: string;
}) {
  if (icon) {
    return (
      <span
        className={cn("inline-flex shrink-0 items-center justify-center leading-none", className, "text-[0.95em] text-inherit")}
        aria-hidden
        data-testid="note-icon"
      >
        {icon}
      </span>
    );
  }
  return <Fallback className={cn("shrink-0 text-muted-foreground", className)} aria-hidden />;
}

/** The emoji picker for a note's icon, beside the element it was opened from. */
export function NoteIconPicker({ anchor, onPick, onClose }: { anchor: HTMLElement | null; onPick: (emoji: string) => void; onClose: () => void }) {
  // The picker places itself once per anchor (a ref that keeps the element).
  const ref = useRef<HTMLElement | null>(anchor);
  // Opened from a menu: its search gets the focus once the menu has let it go
  // (and the picker has loaded, the first time).
  useEffect(() => {
    let tries = 0;
    const id = setInterval(() => {
      const input = document.querySelector<HTMLInputElement>("[data-testid=emoji-picker] input");
      if (input) input.focus();
      if (input || ++tries > 40) clearInterval(id);
    }, 30);
    return () => clearInterval(id);
  }, []);
  return (
    <EmojiPicker
      anchor={ref}
      onPick={(emoji) => {
        onPick(emoji);
        onClose();
      }}
      onClose={onClose}
    />
  );
}

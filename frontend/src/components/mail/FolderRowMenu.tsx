"use client";

import { MoreHorizontal } from "lucide-react";
import { useTranslations } from "@/lib/i18n";

type FolderRowMenuProps = {
  onOpen: (pos: { x: number; y: number }) => void;
};

export function FolderRowMenu({ onOpen }: FolderRowMenuProps) {
  const t = useTranslations("folderTree");

  return (
    <button
      type="button"
      aria-label={t("folderOptions")}
      onClick={(e) => {
        e.stopPropagation();
        const rect = e.currentTarget.getBoundingClientRect();
        // Anchor to right edge of button so the menu doesn't overflow on mobile
        onOpen({ x: rect.right, y: rect.bottom });
      }}
      className="md:hidden flex size-6 shrink-0 items-center justify-center rounded text-muted-foreground hover:bg-accent hover:text-foreground"
    >
      <MoreHorizontal className="size-3.5" />
    </button>
  );
}

"use client";

import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { FolderOpen, Images, Monitor } from "lucide-react";
import { useImmichAccount } from "@/hooks/useImmich";
import { useTranslations } from "@/lib/i18n";

export type ImageSource = "computer" | "files" | "immich";

/**
 * Where *Insert image* takes a picture from, when there is more than the
 * computer: Files and/or Immich (only those given; Immich once an account
 * is connected whose key may download). Portaled and fixed to
 * the viewport like the template menu, since the toolbar scrolls sideways;
 * mousedown is prevented so the editor keeps its selection.
 */
export function ImageSourceMenu({
  anchor,
  files,
  immich,
  onPick,
  onClose,
}: {
  anchor: React.RefObject<HTMLElement | null>;
  files: boolean;
  immich: boolean;
  onPick: (source: ImageSource) => void;
  onClose: () => void;
}) {
  const t = useTranslations("compose.editor");
  const account = useImmichAccount();
  const immichOn = immich && !!account.data?.account?.can_download;
  const rootRef = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null);

  useLayoutEffect(() => {
    const place = () => {
      if (!anchor.current) return;
      const r = anchor.current.getBoundingClientRect();
      const width = 208;
      const height = 120;
      const left = Math.max(8, Math.min(r.left, window.innerWidth - width - 8));
      const below = r.bottom + 4;
      setPos({ left, top: below + height > window.innerHeight - 8 ? Math.max(8, r.top - height - 4) : below });
    };
    place();
    window.addEventListener("resize", place);
    return () => window.removeEventListener("resize", place);
  }, [anchor]);

  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      const target = e.target as Node;
      if (rootRef.current && !rootRef.current.contains(target) && !anchor.current?.contains(target)) onClose();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
      }
    };
    document.addEventListener("mousedown", onDown);
    document.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("keydown", onKey, true);
    };
  }, [onClose, anchor]);

  const items: { id: ImageSource; label: string; icon: React.ReactNode }[] = [
    { id: "computer", label: t("imageFromComputer"), icon: <Monitor className="size-4" aria-hidden /> },
    ...(files ? [{ id: "files" as const, label: t("imageFromFiles"), icon: <FolderOpen className="size-4" aria-hidden /> }] : []),
    ...(immichOn ? [{ id: "immich" as const, label: t("imageFromImmich"), icon: <Images className="size-4" aria-hidden /> }] : []),
  ];

  if (typeof document === "undefined") return null;
  return createPortal(
    <div
      ref={rootRef}
      role="menu"
      aria-label={t("insertImage")}
      data-testid="image-source-menu"
      style={pos ? { left: pos.left, top: pos.top } : { visibility: "hidden" }}
      className="fixed z-[80] w-52 rounded-lg border border-border bg-popover p-1 text-sm shadow-lg"
    >
      {items.map((item) => (
        <button
          key={item.id}
          type="button"
          role="menuitem"
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => onPick(item.id)}
          className="flex w-full items-center gap-2 rounded px-2 py-1.5 text-left hover:bg-accent"
        >
          {item.icon}
          {item.label}
        </button>
      ))}
    </div>,
    document.body,
  );
}

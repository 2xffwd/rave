"use client";

import { useCallback, useEffect, useRef, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useMenuKeyboard } from "@/hooks/useMenuKeyboard";

export interface PointMenuItem {
  key: string;
  label: string;
  icon?: ReactNode;
  onSelect: () => void;
  testId?: string;
}

const WIDTH = 220;
const ITEM_HEIGHT = 34;

/**
 * A small menu at a point of the window (a right-click, a long press): its
 * first item takes the focus, the arrow keys move, Escape, a click elsewhere
 * or the window losing the focus (a click into a mail's iframe) close it,
 * and the focus goes back to `returnFocus`.
 */
export function PointMenu({
  at,
  items,
  label,
  onClose,
  returnFocus,
  testId,
}: {
  at: { x: number; y: number };
  items: PointMenuItem[];
  label: string;
  onClose: () => void;
  returnFocus?: HTMLElement | null;
  testId?: string;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const close = useCallback(() => {
    onClose();
    returnFocus?.focus?.();
  }, [onClose, returnFocus]);
  useMenuKeyboard(ref, true, close);
  useEffect(() => {
    const onDown = (e: MouseEvent) => {
      if (!ref.current?.contains(e.target as Node)) onClose();
    };
    const onBlur = () => onClose();
    document.addEventListener("mousedown", onDown);
    window.addEventListener("blur", onBlur);
    window.addEventListener("resize", onBlur);
    return () => {
      document.removeEventListener("mousedown", onDown);
      window.removeEventListener("blur", onBlur);
      window.removeEventListener("resize", onBlur);
    };
  }, [onClose]);
  if (typeof document === "undefined") return null;
  const height = items.length * ITEM_HEIGHT + 10;
  return createPortal(
    <div
      ref={ref}
      role="menu"
      aria-label={label}
      data-testid={testId}
      className="fixed z-[80] min-w-[180px] rounded-md border border-border bg-popover py-1 text-popover-foreground shadow-md"
      style={{
        left: Math.max(4, Math.min(at.x, window.innerWidth - WIDTH - 4)),
        top: Math.max(4, Math.min(at.y, window.innerHeight - height - 4)),
        maxWidth: WIDTH,
      }}
    >
      {items.map((item) => (
        <button
          key={item.key}
          type="button"
          role="menuitem"
          data-menu-item
          data-testid={item.testId}
          onClick={() => {
            close();
            item.onSelect();
          }}
          className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent focus-visible:bg-accent focus-visible:outline-none active:bg-accent/70"
        >
          {item.icon}
          <span className="min-w-0 truncate">{item.label}</span>
        </button>
      ))}
    </div>,
    document.body,
  );
}

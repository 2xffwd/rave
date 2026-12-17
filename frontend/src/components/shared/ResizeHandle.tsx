"use client";

import { useCallback } from "react";
import { cn } from "@/lib/utils";
import { useTranslations } from "@/lib/i18n";

/**
 * A draggable divider between two panels. Like the floating windows
 * (useFloatingWindow): the pointer is captured, so the drag follows the mouse
 * over the message's frame and outside the window and always ends on release;
 * the size is the start size plus the distance moved (so hitting a limit and
 * coming back does not drift); and the panel is resized at most once a frame.
 * Arrow keys move it too. `axis` "x" sizes the panel to its left (a width),
 * "y" the panel above it (a height). `reverse` sizes the panel to its right
 * (or below it) instead: moving left makes it wider.
 */
export function ResizeHandle({
  getSize,
  setSize,
  axis = "x",
  reverse = false,
}: {
  getSize: () => number;
  setSize: (size: number) => void;
  axis?: "x" | "y";
  reverse?: boolean;
}) {
  const t = useTranslations("shell");
  const onPointerDown = useCallback(
    (e: React.PointerEvent<HTMLButtonElement>) => {
      if (e.button !== 0) return;
      e.preventDefault();
      const handle = e.currentTarget;
      handle.setPointerCapture(e.pointerId);
      const coord = (ev: { clientX: number; clientY: number }) => (axis === "x" ? ev.clientX : ev.clientY);
      const start = coord(e);
      const startSize = getSize();
      let pending = startSize;
      let frame = 0;
      const paint = () => {
        frame = 0;
        setSize(pending);
      };
      const move = (ev: PointerEvent) => {
        pending = startSize + (reverse ? start - coord(ev) : coord(ev) - start);
        if (!frame) frame = requestAnimationFrame(paint);
      };
      const end = () => {
        handle.removeEventListener("pointermove", move);
        handle.removeEventListener("pointerup", end);
        handle.removeEventListener("pointercancel", end);
        handle.removeEventListener("lostpointercapture", end);
        if (frame) cancelAnimationFrame(frame);
        setSize(pending);
        document.documentElement.classList.remove("rav-window-dragging");
        document.body.style.cursor = "";
      };
      // Same class as window drags: no text selection, frames ignore the pointer.
      document.documentElement.classList.add("rav-window-dragging");
      document.body.style.cursor = axis === "x" ? "col-resize" : "row-resize";
      handle.addEventListener("pointermove", move);
      handle.addEventListener("pointerup", end);
      handle.addEventListener("pointercancel", end);
      handle.addEventListener("lostpointercapture", end);
    },
    [axis, reverse, getSize, setSize],
  );

  const onKeyDown = useCallback(
    (e: React.KeyboardEvent) => {
      const step = e.shiftKey ? 64 : 16;
      const keys = axis === "x" ? ["ArrowLeft", "ArrowRight"] : ["ArrowUp", "ArrowDown"];
      const [less, more] = reverse ? [keys[1], keys[0]] : keys;
      if (e.key === less) setSize(getSize() - step);
      else if (e.key === more) setSize(getSize() + step);
      else return;
      e.preventDefault();
    },
    [axis, reverse, getSize, setSize],
  );

  return (
    <button
      type="button"
      aria-label={t("resizePanel")}
      onPointerDown={onPointerDown}
      onKeyDown={onKeyDown}
      className={cn(
        "group relative z-10 touch-none outline-none",
        axis === "x" ? "w-0 cursor-col-resize" : "h-0 w-full shrink-0 cursor-row-resize",
      )}
    >
      {/* Invisible wider hit area: wider still for a finger (a tablet, an unfolded phone). */}
      <div
        className={cn(
          "absolute group-hover:bg-primary/20 group-focus-visible:bg-primary/30 group-active:bg-primary/30",
          axis === "x"
            ? "inset-y-0 -left-1 w-2 pointer-coarse:-left-3 pointer-coarse:w-6"
            : "inset-x-0 -top-1 h-2 pointer-coarse:-top-3 pointer-coarse:h-6",
        )}
      />
      {/* On a touch screen a grip shows where to drag. */}
      <span
        aria-hidden
        className={cn(
          "pointer-events-none absolute hidden rounded-full bg-muted-foreground/40 pointer-coarse:block",
          axis === "x" ? "top-1/2 -left-0.5 h-10 w-1 -translate-y-1/2" : "left-1/2 -top-0.5 h-1 w-10 -translate-x-1/2",
        )}
      />
    </button>
  );
}

"use client";

import { useCallback, useEffect, useRef, useState } from "react";

interface Geometry {
  x: number;
  y: number;
  w: number;
  h: number;
}

const MIN_W = 360;
const MIN_H = 260;

function clamp(g: Geometry): Geometry {
  if (typeof window === "undefined") return g;
  const vw = window.innerWidth;
  const vh = window.innerHeight;
  const w = Math.min(Math.max(g.w, MIN_W), vw - 16);
  const h = Math.min(Math.max(g.h, MIN_H), vh - 16);
  return {
    w,
    h,
    // Keep at least the title bar on screen.
    x: Math.min(Math.max(g.x, 8 - w + 120), vw - 120),
    y: Math.min(Math.max(g.y, 8), vh - 48),
  };
}

/**
 * Wholly on screen: for a window that opens or a screen that changed size
 * (another monitor, a dock unplugged). Dragging may leave it partly off
 * screen (`clamp`), but a remembered place never opens it there.
 */
export function fitOnScreen(g: Geometry): Geometry {
  const c = clamp(g);
  if (typeof window === "undefined") return c;
  return {
    ...c,
    x: Math.min(Math.max(c.x, 8), window.innerWidth - c.w - 8),
    y: Math.min(Math.max(c.y, 8), window.innerHeight - c.h - 8),
  };
}

function initial(key: string, width: number, height: number): Geometry {
  try {
    const saved = JSON.parse(localStorage.getItem(`rav-window-${key}`) ?? "null");
    if (saved && typeof saved.x === "number") return fitOnScreen(saved);
  } catch {
    // Not remembered: use the default place.
  }
  if (typeof window === "undefined") return { x: 0, y: 0, w: width, h: height };
  // Bottom right, as mail programs open new messages.
  return fitOnScreen({ x: window.innerWidth - width - 24, y: window.innerHeight - height - 24, w: width, h: height });
}

/**
 * A movable, resizable window on the desktop (a compose window, the event
 * form): drag it by `dragProps` (its title bar), resize it by `resizeHandle`
 * (bottom-right corner). Pass `attachWindow` to the window element. Its place
 * and size are remembered per `key`.
 */
export function useFloatingWindow(key: string, width: number, height: number) {
  const [geo, setGeo] = useState<Geometry>(() => initial(key, width, height));
  const geoRef = useRef(geo);
  useEffect(() => {
    geoRef.current = geo;
  }, [geo]);

  const save = useCallback(() => {
    try {
      localStorage.setItem(`rav-window-${key}`, JSON.stringify(geoRef.current));
    } catch {
      // Not remembered.
    }
    // Other windows with the same key (the event view and the event form)
    // follow, so switching between them keeps the window where it is.
    window.dispatchEvent(new CustomEvent("rav-window-moved", { detail: { key, geo: geoRef.current } }));
  }, [key]);

  useEffect(() => {
    const onMoved = (e: Event) => {
      const { key: k, geo: g } = (e as CustomEvent<{ key: string; geo: Geometry }>).detail;
      if (k === key) setGeo(g);
    };
    window.addEventListener("rav-window-moved", onMoved);
    return () => window.removeEventListener("rav-window-moved", onMoved);
  }, [key]);

  // Wholly on screen again when the browser window gets smaller.
  useEffect(() => {
    const onResize = () => setGeo((g) => fitOnScreen(g));
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  // The window element, moved directly while dragging (no re-render per move).
  const [windowEl, attachWindow] = useState<HTMLElement | null>(null);
  const elRef = useRef<HTMLElement | null>(null);
  useEffect(() => {
    elRef.current = windowEl;
  }, [windowEl]);

  const track = useCallback(
    (e: React.PointerEvent, apply: (dx: number, dy: number, start: Geometry) => Geometry) => {
      if (e.button !== 0) return;
      e.preventDefault();
      // The pointer stays with the handle until it is released, wherever that
      // is (over a message's frame or outside the browser), so the drag ends.
      const handle = e.currentTarget as HTMLElement;
      handle.setPointerCapture(e.pointerId);
      const start = geoRef.current;
      const sx = e.clientX;
      const sy = e.clientY;
      let current = start;
      let frame = 0;
      const paint = () => {
        frame = 0;
        const el = elRef.current;
        if (!el) return;
        el.style.left = `${current.x}px`;
        el.style.top = `${current.y}px`;
        el.style.width = `${current.w}px`;
        el.style.height = `${current.h}px`;
      };
      const move = (ev: PointerEvent) => {
        current = clamp(apply(ev.clientX - sx, ev.clientY - sy, start));
        if (!frame) frame = requestAnimationFrame(paint);
      };
      const end = () => {
        handle.removeEventListener("pointermove", move);
        handle.removeEventListener("pointerup", end);
        handle.removeEventListener("pointercancel", end);
        handle.removeEventListener("lostpointercapture", end);
        if (frame) cancelAnimationFrame(frame);
        document.documentElement.classList.remove("rav-window-dragging");
        geoRef.current = current;
        setGeo(current);
        save();
      };
      document.documentElement.classList.add("rav-window-dragging");
      handle.addEventListener("pointermove", move);
      handle.addEventListener("pointerup", end);
      handle.addEventListener("pointercancel", end);
      handle.addEventListener("lostpointercapture", end);
    },
    [save],
  );

  // Double-clicking the title bar fills the screen (and back), as windows do.
  const [maximized, setMaximized] = useState(false);
  const onTitleBar = (e: React.SyntheticEvent) => !(e.target as HTMLElement).closest("button, input, select, textarea, a");

  const dragProps = {
    onPointerDown: (e: React.PointerEvent) => {
      // Buttons and fields in the title bar keep working; a full-screen
      // window stays put.
      if (!onTitleBar(e) || maximized) return;
      track(e, (dx, dy, s) => ({ ...s, x: s.x + dx, y: s.y + dy }));
    },
    onDoubleClick: (e: React.MouseEvent) => {
      if (onTitleBar(e)) setMaximized((m) => !m);
    },
    style: { cursor: maximized ? "default" : "move" } as React.CSSProperties,
  };

  // Every edge and corner resizes, as desktop windows do. Left and top edges
  // keep the opposite edge still (the window's width is held at its minimum
  // instead of the window sliding).
  const edge = (e: React.PointerEvent, dir: string) =>
    track(e, (dx, dy, s) => {
      let { x, y, w, h } = s;
      if (dir.includes("e")) w = s.w + dx;
      if (dir.includes("s")) h = s.h + dy;
      if (dir.includes("w")) {
        w = Math.max(MIN_W, s.w - dx);
        x = s.x + (s.w - w);
      }
      if (dir.includes("n")) {
        h = Math.max(MIN_H, s.h - dy);
        y = s.y + (s.h - h);
      }
      return { x, y, w, h };
    });
  const EDGES: [string, string][] = [
    ["n", "left-2 right-2 top-0 h-1.5 cursor-n-resize"],
    ["s", "bottom-0 left-2 right-2 h-1.5 cursor-s-resize"],
    ["w", "bottom-2 left-0 top-2 w-1.5 cursor-w-resize"],
    ["e", "bottom-2 right-0 top-2 w-1.5 cursor-e-resize"],
    ["nw", "left-0 top-0 size-3 cursor-nw-resize"],
    ["ne", "right-0 top-0 size-3 cursor-ne-resize"],
    ["sw", "bottom-0 left-0 size-3 cursor-sw-resize"],
  ];
  const resizeHandle = (
    <>
      {EDGES.map(([dir, cls]) => (
        <div key={dir} aria-hidden data-resize={dir} onPointerDown={(e) => edge(e, dir)} className={`absolute z-30 ${cls}`} />
      ))}
      <div
        aria-hidden
        data-resize="se"
        onPointerDown={(e) => edge(e, "se")}
        className="absolute bottom-0 right-0 z-30 size-4 cursor-se-resize"
        style={{
          background:
            "linear-gradient(135deg, transparent 50%, var(--border) 50%, var(--border) 60%, transparent 60%, transparent 75%, var(--border) 75%, var(--border) 85%, transparent 85%)",
        }}
      />
    </>
  );

  const style: React.CSSProperties = maximized
    ? { left: 16, top: 16, width: "calc(100vw - 32px)", height: "calc(100vh - 32px)" }
    : { left: geo.x, top: geo.y, width: geo.w, height: geo.h };
  return { style, dragProps, resizeHandle: maximized ? null : resizeHandle, attachWindow, maximized };
}

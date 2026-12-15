"use client";

import { useEffect, useImperativeHandle, useRef, useState, type PointerEvent as ReactPointerEvent, type Ref } from "react";
import { cn } from "@/lib/utils";

const MIN = 1;
const MAX = 6;
/** Double tap or double click zooms to this, or back to fit. */
const DOUBLE = 2.5;
const TAP_MS = 300;
const TAP_SLOP = 10;

interface View {
  s: number;
  x: number;
  y: number;
}
const FIT: View = { s: 1, x: 0, y: 0 };
/** A button or key zooms by this much. */
const STEP = 1.25;

/** Zoom to `s` (within MIN..max), keeping the picture's point under (px, py) where it is. */
function zoomTo(v: View, s: number, px: number, py: number, max: number): View {
  const ns = Math.min(max, Math.max(MIN, s));
  if (ns === MIN) return FIT;
  const k = ns / v.s;
  return { s: ns, x: px - (px - v.x) * k, y: py - (py - v.y) * k };
}

/** What a toolbar does to the picture (the image preview's buttons and keys). */
export interface ZoomHandle {
  zoomIn: () => void;
  zoomOut: () => void;
  /** The whole picture in the box. */
  fit: () => void;
  /** One pixel of the picture on one pixel of the screen (CSS pixels). */
  actual: () => void;
}

/**
 * A picture in a viewer that zooms: pinch with two fingers, drag to pan when
 * zoomed, double tap or double click to zoom in at that point or back to fit,
 * the mouse wheel on a computer. The page itself never zooms (the app's
 * viewport), so this is how a phone looks closer at a picture. A tap or click
 * beside the picture at fit size calls `onBackgroundClick` (viewers close then).
 */
export function ZoomableImage({
  src,
  alt,
  className,
  onBackgroundClick,
  rotation = 0,
  onZoomChange,
  ref,
}: {
  src: string;
  alt: string;
  className?: string;
  onBackgroundClick?: () => void;
  /** The view turned by this many degrees (90° steps); the file is not changed. */
  rotation?: number;
  /** The size shown, in percent of the picture's own (null until it has loaded). */
  onZoomChange?: (percent: number | null) => void;
  ref?: Ref<ZoomHandle>;
}) {
  const box = useRef<HTMLDivElement>(null);
  // The picture's own size and the box's, to fit a turned picture and to
  // know what 100 % is; until both are known the picture fits by CSS.
  const [natural, setNatural] = useState<{ w: number; h: number } | null>(null);
  const [boxSize, setBoxSize] = useState<{ w: number; h: number } | null>(null);
  const turned = Math.abs(Math.round(rotation / 90)) % 2 === 1;
  /** The fitted picture's scale against its own size (at most 1: never blown up to fit). */
  const fitScale =
    natural && boxSize && boxSize.w > 0 && boxSize.h > 0
      ? Math.min(1, boxSize.w / (turned ? natural.h : natural.w), boxSize.h / (turned ? natural.w : natural.h))
      : null;
  const fitScaleRef = useRef(fitScale);
  /** As far in as 6× the fitted size, or twice the picture's own size when that is more. */
  const maxRef = useRef(MAX);
  useEffect(() => {
    fitScaleRef.current = fitScale;
    maxRef.current = Math.max(MAX, fitScale ? 2 / fitScale : MAX);
  }, [fitScale]);
  const clamp = (s: number) => Math.min(maxRef.current, Math.max(MIN, s));
  const [view, setViewState] = useState<View>(FIT);
  const viewRef = useRef(view);
  /** The view now (gestures read it between renders). */
  const setView = (v: View | ((v: View) => View)) => {
    const next = typeof v === "function" ? v(viewRef.current) : v;
    viewRef.current = next;
    setViewState(next);
  };
  // No easing while a finger or the mouse moves the picture.
  const [gesturing, setGesturing] = useState(false);
  const pointers = useRef(new Map<number, { x: number; y: number }>());
  const pinch = useRef<{ d: number; mx: number; my: number; v: View } | null>(null);
  const pan = useRef<{ x: number; y: number; v: View } | null>(null);
  const moved = useRef(false);
  // Whether the press began beside the picture: with pointer capture the
  // click lands on the box even when the picture itself was tapped.
  const besidePicture = useRef(false);
  const lastTap = useRef<{ t: number; x: number; y: number } | null>(null);

  // A new picture starts at fit size, and so does a turned one.
  const [shown, setShown] = useState({ src, rotation });
  if (shown.src !== src || shown.rotation !== rotation) {
    if (shown.src !== src) setNatural(null);
    setShown({ src, rotation });
    setViewState(FIT);
  }
  useEffect(() => {
    viewRef.current = FIT;
  }, [src, rotation]);

  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const measure = () => setBoxSize({ w: el.clientWidth, h: el.clientHeight });
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  const percent = fitScale ? Math.round(view.s * fitScale * 100) : null;
  useEffect(() => {
    onZoomChange?.(percent);
  }, [percent, onZoomChange]);

  /** A point relative to the picture's untransformed centre (the box's centre). */
  const local = (clientX: number, clientY: number) => {
    const r = box.current?.getBoundingClientRect();
    return r ? { x: clientX - (r.left + r.width / 2), y: clientY - (r.top + r.height / 2) } : { x: 0, y: 0 };
  };

  const zoomAt = (v: View, s: number, px: number, py: number): View => zoomTo(v, s, px, py, maxRef.current);

  useImperativeHandle(ref, () => ({
    zoomIn: () => setView((v) => zoomAt(v, v.s * STEP, 0, 0)),
    zoomOut: () => setView((v) => zoomAt(v, v.s / STEP, 0, 0)),
    fit: () => setView(FIT),
    actual: () => {
      const k = fitScaleRef.current;
      setView(k && 1 / k > MIN ? { s: clamp(1 / k), x: 0, y: 0 } : FIT);
    },
  }));

  useEffect(() => {
    const el = box.current;
    if (!el) return;
    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const p = local(e.clientX, e.clientY);
      setView((v) => zoomTo(v, v.s * Math.exp(-e.deltaY * 0.002), p.x, p.y, maxRef.current));
    };
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, []);

  const toggleAt = (clientX: number, clientY: number) => {
    const p = local(clientX, clientY);
    setView((v) => (v.s > MIN ? FIT : zoomAt(v, DOUBLE, p.x, p.y)));
  };

  const down = (e: ReactPointerEvent<HTMLDivElement>) => {
    besidePicture.current = e.target === e.currentTarget;
    e.currentTarget.setPointerCapture?.(e.pointerId);
    pointers.current.set(e.pointerId, { x: e.clientX, y: e.clientY });
    moved.current = false;
    setGesturing(true);
    const pts = [...pointers.current.values()];
    if (pts.length === 2) {
      const [a, b] = pts;
      const m = local((a.x + b.x) / 2, (a.y + b.y) / 2);
      pinch.current = { d: Math.hypot(a.x - b.x, a.y - b.y) || 1, mx: m.x, my: m.y, v: viewRef.current };
      pan.current = null;
    } else if (pts.length === 1) {
      pan.current = { x: e.clientX, y: e.clientY, v: viewRef.current };
    }
  };

  const move = (e: ReactPointerEvent<HTMLDivElement>) => {
    if (!pointers.current.has(e.pointerId)) return;
    pointers.current.set(e.pointerId, { x: e.clientX, y: e.clientY });
    const pts = [...pointers.current.values()];
    if (pinch.current && pts.length >= 2) {
      const [a, b] = pts;
      const p = pinch.current;
      const s = clamp(p.v.s * (Math.hypot(a.x - b.x, a.y - b.y) / p.d));
      const m = local((a.x + b.x) / 2, (a.y + b.y) / 2);
      moved.current = true;
      // The picture's point that was under the fingers' midpoint stays under it.
      setView(s === MIN ? FIT : { s, x: m.x - (p.mx - p.v.x) * (s / p.v.s), y: m.y - (p.my - p.v.y) * (s / p.v.s) });
    } else if (pan.current) {
      const dx = e.clientX - pan.current.x;
      const dy = e.clientY - pan.current.y;
      if (Math.hypot(dx, dy) > TAP_SLOP) moved.current = true;
      if (pan.current.v.s > MIN) setView({ ...pan.current.v, x: pan.current.v.x + dx, y: pan.current.v.y + dy });
    }
  };

  const up = (e: ReactPointerEvent<HTMLDivElement>) => {
    const was = pointers.current.size;
    pointers.current.delete(e.pointerId);
    if (pointers.current.size < 2) pinch.current = null;
    if (pointers.current.size === 1) {
      // One finger left after a pinch: it pans from here.
      const [p] = [...pointers.current.values()];
      pan.current = { x: p.x, y: p.y, v: viewRef.current };
      return;
    }
    pan.current = null;
    setGesturing(false);
    if (was !== 1 || moved.current || e.pointerType === "mouse") return;
    // Touch: a second tap close to the first, soon after, toggles the zoom.
    const now = Date.now();
    const last = lastTap.current;
    if (last && now - last.t < TAP_MS && Math.hypot(e.clientX - last.x, e.clientY - last.y) < TAP_SLOP * 3) {
      lastTap.current = null;
      toggleAt(e.clientX, e.clientY);
    } else {
      lastTap.current = { t: now, x: e.clientX, y: e.clientY };
    }
  };

  return (
    <div
      ref={box}
      className={cn("relative flex size-full touch-none select-none items-center justify-center overflow-hidden", className)}
      data-testid="zoomable-image"
      data-zoom={view.s.toFixed(2)}
      data-rotation={rotation}
      onPointerDown={down}
      onPointerMove={move}
      onPointerUp={up}
      onPointerCancel={up}
      onDoubleClick={(e) => toggleAt(e.clientX, e.clientY)}
      onClick={() => {
        if (besidePicture.current && view.s === MIN && !moved.current) onBackgroundClick?.();
      }}
    >
      {/* eslint-disable-next-line @next/next/no-img-element -- served by the API or a blob URL, not a static asset */}
      <img
        src={src}
        alt={alt}
        draggable={false}
        onLoad={(e) => {
          const img = e.currentTarget;
          if (img.naturalWidth && img.naturalHeight) setNatural({ w: img.naturalWidth, h: img.naturalHeight });
          if (box.current) setBoxSize({ w: box.current.clientWidth, h: box.current.clientHeight });
        }}
        className={cn("object-contain", !(natural && fitScale) && "max-h-full max-w-full", view.s > MIN ? "cursor-grab" : "cursor-zoom-in")}
        style={{
          // Sized to fit as turned: the box of a turned picture is its height wide.
          ...(natural && fitScale ? { width: natural.w * fitScale, height: natural.h * fitScale, maxWidth: "none", maxHeight: "none" } : {}),
          transform: `translate(${view.x}px, ${view.y}px) scale(${view.s})${rotation ? ` rotate(${rotation}deg)` : ""}`,
          transition: gesturing ? "none" : "transform 120ms ease-out",
        }}
      />
    </div>
  );
}

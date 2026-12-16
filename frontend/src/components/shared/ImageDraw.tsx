"use client";

import { useEffect, useRef, useState, type MutableRefObject, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import { flushSync } from "react-dom";
import { Brush, Check, Circle, Grid2x2, MoveUpRight, Redo2, Square, Type, Undo2, X } from "lucide-react";
import {
  DRAW_COLORS,
  DRAW_TOOLS,
  MARK_SIZES,
  MAX_TEXT,
  TOOL_KEYS,
  drawMarks,
  isMark,
  textFont,
  textHeight,
  type DrawTool,
  type Mark,
  type MarkSize,
  type Point,
} from "@/lib/imageDraw";
import { loadImage } from "@/lib/imageEdit";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";

/** The pen's next point is kept when it moved this far (a fraction of the picture). */
const PEN_STEP = 0.0015;

/**
 * The picture with the marks drawn on it, on a canvas that fills the space
 * (fractions of the picture, so they are the same on the full picture). A
 * mouse, pen or finger draws with the tool; the text tool opens a field
 * where pressed (Enter, or a press elsewhere, keeps the text).
 */
const COLOR_KEYS = {
  red: "colorRed",
  yellow: "colorYellow",
  green: "colorGreen",
  blue: "colorBlue",
  black: "colorBlack",
  white: "colorWhite",
} as const;

export function DrawBox({
  src,
  marks,
  tool,
  color,
  size,
  onAdd,
  escapeRef,
}: {
  /** Set here to what Escape does first: drop the text being typed (true), or nothing to drop (false). */
  escapeRef?: MutableRefObject<(() => boolean) | null>;
  /** The picture as the steps before make it (null: still being drawn). */
  src: string | null;
  marks: Mark[];
  tool: DrawTool;
  color: string;
  size: MarkSize;
  onAdd: (m: Mark) => void;
}) {
  const t = useTranslations("reader.image");
  const wrap = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const input = useRef<HTMLInputElement>(null);
  const [img, setImg] = useState<HTMLImageElement | null>(null);
  const [space, setSpace] = useState<{ width: number; height: number } | null>(null);
  const [draft, setDraft] = useState<Mark | null>(null);
  const [text, setText] = useState<{ at: Point; value: string } | null>(null);

  useEffect(() => {
    if (!src) return;
    let gone = false;
    loadImage(src).then(
      (i) => !gone && setImg(i),
      () => !gone && setImg(null),
    );
    return () => {
      gone = true;
    };
  }, [src]);

  useEffect(() => {
    const el = wrap.current;
    if (!el) return;
    const measure = () => setSpace({ width: el.clientWidth, height: el.clientHeight });
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);

  // The picture fitted to the space (larger too: a small picture is drawn on comfortably).
  const fit =
    img && img.naturalWidth && img.naturalHeight && space && space.width > 0 && space.height > 0
      ? (() => {
          const k = Math.min(space.width / img.naturalWidth, space.height / img.naturalHeight);
          return { width: Math.max(1, Math.floor(img.naturalWidth * k)), height: Math.max(1, Math.floor(img.naturalHeight * k)) };
        })()
      : null;

  useEffect(() => {
    const c = canvas.current;
    if (!c || !img || !fit) return;
    const dpr = typeof window !== "undefined" ? Math.min(window.devicePixelRatio || 1, 3) : 1;
    const w = Math.round(fit.width * dpr);
    const h = Math.round(fit.height * dpr);
    if (c.width !== w) c.width = w;
    if (c.height !== h) c.height = h;
    const ctx = c.getContext("2d", { willReadFrequently: true });
    if (!ctx) return;
    ctx.clearRect(0, 0, w, h);
    ctx.drawImage(img, 0, 0, w, h);
    drawMarks(ctx, w, h, draft ? [...marks, draft] : marks, { pixelate: true });
  });

  /** A pointer as fractions of the picture. */
  const at = (e: { clientX: number; clientY: number }): Point => {
    const r = canvas.current?.getBoundingClientRect();
    if (!r || !r.width || !r.height) return { x: 0, y: 0 };
    return { x: clamp01((e.clientX - r.left) / r.width), y: clamp01((e.clientY - r.top) / r.height) };
  };

  // The text being typed, read by its one keeper (Enter, a blur and a press can all come at once).
  const typing = useRef(text);
  useEffect(() => {
    typing.current = text;
  }, [text]);
  const keepText = () => {
    const open = typing.current;
    typing.current = null;
    if (open && open.value.trim()) onAdd({ tool: "text", color, size, at: open.at, text: open.value.slice(0, MAX_TEXT) });
    if (open) setText(null);
  };

  useEffect(() => {
    if (!escapeRef) return;
    escapeRef.current = () => {
      if (!typing.current) return false;
      typing.current = null;
      setText(null);
      return true;
    };
    return () => {
      escapeRef.current = null;
    };
  }, [escapeRef]);

  const down = (e: ReactPointerEvent<HTMLCanvasElement>) => {
    if (e.pointerType === "mouse" && e.button !== 0) return;
    // No focus change and no mouse events after a touch: the text field keeps its focus.
    e.preventDefault();
    keepText();
    const p = at(e);
    if (tool === "text") {
      // Focused within the press, so that a phone opens its keyboard.
      flushSync(() => setText({ at: p, value: "" }));
      typing.current = { at: p, value: "" };
      input.current?.focus();
      return;
    }
    e.currentTarget.setPointerCapture?.(e.pointerId);
    setDraft(
      tool === "pen"
        ? { tool, color, size, points: [p] }
        : tool === "blur"
          ? { tool, from: p, to: p }
          : { tool, color, size, from: p, to: p },
    );
  };
  const move = (e: ReactPointerEvent<HTMLCanvasElement>) => {
    if (!draft) return;
    const p = at(e);
    if (draft.tool === "pen") {
      const last = draft.points[draft.points.length - 1];
      if (Math.hypot(p.x - last.x, p.y - last.y) >= PEN_STEP) setDraft({ ...draft, points: [...draft.points, p] });
    } else if (draft.tool !== "text") {
      setDraft({ ...draft, to: p });
    }
  };
  const up = () => {
    if (draft && isMark(draft)) onAdd(draft);
    setDraft(null);
  };

  const fontPx = fit ? textHeight(size, fit.width, fit.height) : 16;
  return (
    <div ref={wrap} className="relative flex size-full items-center justify-center overflow-hidden" data-testid="image-draw-box">
      {fit && (
        <div className="relative" style={{ width: fit.width, height: fit.height }}>
          <canvas
            ref={canvas}
            role="img"
            aria-label={t("drawArea")}
            className={cn("block size-full touch-none select-none", tool === "text" ? "cursor-text" : "cursor-crosshair")}
            onPointerDown={down}
            onPointerMove={move}
            onPointerUp={up}
            onPointerCancel={() => setDraft(null)}
            data-testid="image-draw-canvas"
          />
          {text && (
            <input
              ref={input}
              value={text.value}
              maxLength={MAX_TEXT}
              aria-label={t("textLabel")}
              placeholder={t("textPlaceholder")}
              onChange={(e) => {
                const next = { ...text, value: e.target.value };
                typing.current = next;
                setText(next);
              }}
              onKeyDown={(e) => {
                if (e.key === "Enter") {
                  e.preventDefault();
                  keepText();
                }
              }}
              onBlur={keepText}
              className="absolute min-w-24 border-0 border-b border-dashed border-current bg-transparent p-0 outline-none placeholder:text-current placeholder:opacity-60"
              style={{
                left: text.at.x * fit.width,
                top: text.at.y * fit.height,
                font: textFont(fontPx),
                lineHeight: 1,
                color,
                width: Math.max(96, fit.width - text.at.x * fit.width),
                textShadow: "0 0 3px rgba(0,0,0,0.6)",
              }}
              data-testid="image-draw-text-field"
            />
          )}
        </div>
      )}
    </div>
  );
}

const clamp01 = (v: number) => Math.min(1, Math.max(0, v));

const BAR = "flex max-w-full items-center gap-0.5 overflow-x-auto rounded-lg border border-border bg-background/95 p-1 shadow-sm";
/** Larger on a phone, for fingers. */
const TOOL =
  "inline-flex h-10 min-w-10 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-40 md:h-8 md:min-w-8";

const TOOL_ICONS: Record<DrawTool, ReactNode> = {
  pen: <Brush className="size-4" />,
  arrow: <MoveUpRight className="size-4" />,
  ellipse: <Circle className="size-4" />,
  rect: <Square className="size-4" />,
  text: <Type className="size-4" />,
  blur: <Grid2x2 className="size-4" />,
};

const TOOL_LABELS = { pen: "pen", arrow: "arrow", ellipse: "ellipse", rect: "rectangle", text: "text", blur: "blur" } as const satisfies Record<DrawTool, string>;
const SIZE_LABELS = { 1: "sizeThin", 2: "sizeMedium", 3: "sizeThick" } as const satisfies Record<MarkSize, string>;
const DOT: Record<MarkSize, string> = { 1: "size-1", 2: "size-2", 3: "size-3" };

/** The drawing's bars: tools, undo and redo; colour, size, Cancel and Done. */
export function DrawBars({
  tool,
  onTool,
  color,
  onColor,
  size,
  onSize,
  canUndo,
  canRedo,
  onUndo,
  onRedo,
  onCancel,
  onDone,
}: {
  tool: DrawTool;
  onTool: (t: DrawTool) => void;
  color: string;
  onColor: (c: string) => void;
  size: MarkSize;
  onSize: (s: MarkSize) => void;
  canUndo: boolean;
  canRedo: boolean;
  onUndo: () => void;
  onRedo: () => void;
  onCancel: () => void;
  onDone: () => void;
}) {
  const t = useTranslations("reader.image");
  const styled = tool !== "blur";
  return (
    <div className="flex max-w-full flex-wrap items-center justify-center gap-2" data-testid="image-draw-bars">
      <div role="toolbar" aria-label={t("drawBar")} className={BAR}>
        {DRAW_TOOLS.map((d) => {
          const label = `${t(TOOL_LABELS[d])} (${TOOL_KEYS[d].toUpperCase()})`;
          return (
            <button
              key={d}
              type="button"
              onClick={() => onTool(d)}
              aria-pressed={tool === d}
              aria-label={label}
              title={label}
              className={cn(TOOL, tool === d && "bg-accent text-foreground")}
              data-testid={`image-draw-${d}`}
            >
              {TOOL_ICONS[d]}
            </button>
          );
        })}
        <span aria-hidden className="mx-1 h-5 w-px shrink-0 bg-border" />
        <button type="button" onClick={onUndo} disabled={!canUndo} aria-label={`${t("undo")} (Ctrl+Z)`} title={`${t("undo")} (Ctrl+Z)`} className={TOOL} data-testid="image-draw-undo">
          <Undo2 className="size-4" />
        </button>
        <button type="button" onClick={onRedo} disabled={!canRedo} aria-label={`${t("redo")} (Ctrl+Shift+Z)`} title={`${t("redo")} (Ctrl+Shift+Z)`} className={TOOL} data-testid="image-draw-redo">
          <Redo2 className="size-4" />
        </button>
      </div>
      <div role="toolbar" aria-label={t("drawStyle")} className={BAR}>
        <div role="radiogroup" aria-label={t("color")} className="flex items-center">
          {DRAW_COLORS.map((c) => {
            const label = t(COLOR_KEYS[c.id]);
            return (
              <button
                key={c.id}
                type="button"
                role="radio"
                aria-checked={color === c.value}
                aria-label={label}
                title={label}
                disabled={!styled}
                onClick={() => onColor(c.value)}
                className={cn(TOOL, "min-w-9 md:min-w-7")}
                data-testid={`image-draw-color-${c.id}`}
              >
                <span
                  className={cn("size-5 rounded-full border border-black/30 dark:border-white/40 md:size-4", color === c.value && "ring-2 ring-primary ring-offset-2 ring-offset-background")}
                  style={{ background: c.value }}
                />
              </button>
            );
          })}
        </div>
        <span aria-hidden className="mx-1 h-5 w-px shrink-0 bg-border" />
        <div role="radiogroup" aria-label={`${t("lineSize")} ([ ])`} className="flex items-center">
          {MARK_SIZES.map((s) => (
            <button
              key={s}
              type="button"
              role="radio"
              aria-checked={size === s}
              aria-label={t(SIZE_LABELS[s])}
              title={t(SIZE_LABELS[s])}
              disabled={!styled}
              onClick={() => onSize(s)}
              className={cn(TOOL, size === s && "bg-accent text-foreground")}
              data-testid={`image-draw-size-${s}`}
            >
              <span className={cn("rounded-full bg-current", DOT[s])} />
            </button>
          ))}
        </div>
      </div>
      {/* Its own group: on a phone it wraps to a line of its own instead of scrolling out of sight. */}
      <div className="flex items-center gap-2">
        <button type="button" onClick={onCancel} className={cn(TOOL, "gap-1.5 border border-border bg-background/95 px-2.5")} data-testid="image-draw-cancel">
          <X className="size-4" />
          <span className="text-sm">{t("cancelDraw")}</span>
        </button>
        <button
          type="button"
          onClick={onDone}
          title={`${t("doneDraw")} (Enter)`}
          className={cn(TOOL, "gap-1.5 bg-primary px-2.5 text-primary-foreground hover:bg-primary/90 hover:text-primary-foreground")}
          data-testid="image-draw-done"
        >
          <Check className="size-4" />
          <span className="text-sm">{t("doneDraw")}</span>
        </button>
      </div>
    </div>
  );
}

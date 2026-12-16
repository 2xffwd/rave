"use client";

import { useCallback, useEffect, useRef, useState, type PointerEvent as ReactPointerEvent, type ReactNode } from "react";
import { toast } from "sonner";
import {
  Brush,
  Check,
  Crop,
  FlipHorizontal2,
  FlipVertical2,
  Maximize,
  Pencil,
  RotateCcw,
  RotateCw,
  Scaling,
  Undo2,
  X,
  ZoomIn,
  ZoomOut,
} from "lucide-react";
import { ZoomableImage, type ZoomHandle } from "@/components/shared/ZoomableImage";
import { isTypingTarget } from "@/lib/shortcuts/engine";
import { MAIL_SIDE, loadImage, opsForRotation, renderPreview, resultSize, toServerOps, type DrawOp, type EditOp, type ImageOp } from "@/lib/imageEdit";
import { DRAW_COLORS, DRAW_TOOLS, TOOL_KEYS, addMark, emptyHistory, redoMark, undoMark, type DrawHistory, type DrawTool, type Mark, type MarkSize } from "@/lib/imageDraw";
import { DrawBars, DrawBox } from "@/components/shared/ImageDraw";
import { AlertDialog } from "@/components/ui/AlertDialog";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";

/** Where an edit of the picture goes (#107). */
export interface ImageEditTarget {
  /** `version`: Save makes a new version of the file; `copy`: Save asks where in Files to keep the edited copy. */
  kind: "version" | "copy";
  /** Save the steps: true when saved (the edit bar closes), false when not (cancelled or failed: it stays open). */
  save: (ops: ImageOp[]) => Promise<boolean>;
}

interface Rect {
  x: number;
  y: number;
  width: number;
  height: number;
}

const FULL_CROP: Rect = { x: 0.1, y: 0.1, width: 0.8, height: 0.8 };
const MIN_CROP = 0.02;

/**
 * A picture in the attachment and file preview: zoom (buttons, + and -, 0
 * to fit, 1 for 100 %, the wheel, a pinch), pan by dragging when zoomed,
 * and the view turned a quarter (R, Shift+R) for a photo that lies on its
 * side; none of it changes the file. With `edit`, *Edit* opens quick edits
 * done on the server: turn, flip, resize and crop, previewed here first,
 * undone step by step, and saved as a new version or a copy in Files.
 * *Draw* (#121) marks the picture (pen, arrow, circle, rectangle, text, a
 * pixelated box), each mark undone and redone; the marks stay editable
 * (Draw again) until Save.
 */
export function ImagePreview({
  src,
  alt,
  edit,
  isTop = () => true,
  onEditingChange,
}: {
  src: string;
  alt: string;
  edit?: ImageEditTarget | null;
  /** Whether this preview has the keys (the topmost of the previews open). */
  isTop?: () => boolean;
  /** The edit bar opened or closed (the preview does not step to another file while it is open). */
  onEditingChange?: (editing: boolean) => void;
}) {
  const t = useTranslations("reader.image");
  const zoom = useRef<ZoomHandle>(null);
  const [rotation, setRotation] = useState(0);
  const [percent, setPercent] = useState<number | null>(null);
  const [editing, setEditing] = useState(false);
  const [ops, setOps] = useState<EditOp[]>([]);
  /** Drawing open: its marks (with those undone). */
  const [drawing, setDrawing] = useState<DrawHistory | null>(null);
  /** The drawing reopened from the last step, put back on Cancel. */
  const reopened = useRef<DrawOp | null>(null);
  const [tool, setTool] = useState<DrawTool>("pen");
  const [color, setColor] = useState<string>(DRAW_COLORS[0].value);
  const [markSize, setMarkSize] = useState<MarkSize>(2);
  /** Escape asked whether to throw away the marks drawn. */
  const [askDiscard, setAskDiscard] = useState(false);
  /** The draw box's Escape: drops the text being typed. */
  const drawEscape = useRef<(() => boolean) | null>(null);
  const [cropping, setCropping] = useState(false);
  const [crop, setCrop] = useState<Rect>(FULL_CROP);
  const [resizeOpen, setResizeOpen] = useState(false);
  const [saving, setSaving] = useState(false);
  const [original, setOriginal] = useState<HTMLImageElement | null>(null);
  /** The steps drawn here, for the steps they were drawn for. */
  const [preview, setPreview] = useState<{ ops: EditOp[]; url: string | null } | null>(null);

  const setEditingTo = useCallback(
    (on: boolean) => {
      setEditing(on);
      onEditingChange?.(on);
    },
    [onEditingChange],
  );
  // Gone (another file, or this one's new version): no edit is open any more.
  const editingChange = useRef(onEditingChange);
  useEffect(() => {
    editingChange.current = onEditingChange;
  }, [onEditingChange]);
  useEffect(() => () => editingChange.current?.(false), []);

  // The picture as the steps make it, drawn here (the server makes the real
  // one). The last drawing stays shown until the next is ready.
  const drawn = useRef<string | null>(null);
  useEffect(() => {
    if (!editing || !original || ops.length === 0) return;
    let gone = false;
    renderPreview(original, ops)
      .then((url) => {
        if (gone) {
          if (url) URL.revokeObjectURL(url);
          return;
        }
        if (drawn.current) URL.revokeObjectURL(drawn.current);
        drawn.current = url;
        setPreview({ ops, url });
      })
      .catch(() => !gone && setPreview({ ops, url: null }));
    return () => {
      gone = true;
    };
  }, [editing, original, ops]);
  useEffect(
    () => () => {
      if (drawn.current) URL.revokeObjectURL(drawn.current);
    },
    [],
  );

  const startEdit = () => {
    // A view turned to stand the photo up is where the edit starts.
    setOps(opsForRotation(rotation));
    setRotation(0);
    setEditingTo(true);
    loadImage(src).then(setOriginal, () => setOriginal(null));
  };
  const stopEdit = () => {
    setEditingTo(false);
    setOps([]);
    setPreview(null);
    setCropping(false);
    setResizeOpen(false);
    setDrawing(null);
    reopened.current = null;
  };
  const add = (op: EditOp) => {
    setOps((o) => [...o, op]);
    setResizeOpen(false);
  };
  const undo = () => (drawing ? setDrawing(undoMark(drawing)) : cropping ? setCropping(false) : setOps((o) => o.slice(0, -1)));
  const redo = () => drawing && setDrawing(redoMark(drawing));
  // Drawing again right after a drawing reopens its marks.
  const startDraw = () => {
    const last = ops[ops.length - 1];
    setResizeOpen(false);
    if (last?.op === "draw") {
      reopened.current = last;
      setOps((o) => o.slice(0, -1));
      setDrawing(emptyHistory(last.marks));
    } else {
      reopened.current = null;
      setDrawing(emptyHistory());
    }
  };
  const cancelDraw = () => {
    const back = reopened.current;
    reopened.current = null;
    if (back) setOps((o) => [...o, back]);
    setDrawing(null);
  };
  const finishDraw = () => {
    if (!drawing) return;
    reopened.current = null;
    if (drawing.marks.length > 0) setOps((o) => [...o, { op: "draw", marks: drawing.marks }]);
    setDrawing(null);
  };
  // Escape while drawing: the text being typed first, then the drawing
  // (asked when marks would be lost), never the whole preview. Caught on the
  // window before the dialog's own listener (on the document) sees it.
  const escapeDraw = useRef<() => void>(() => {});
  useEffect(() => {
    escapeDraw.current = () => {
      if (!drawing || drawEscape.current?.()) return;
      const reopenedMarks = reopened.current?.marks;
      if (drawing.marks.length > 0 && drawing.marks !== reopenedMarks) setAskDiscard(true);
      else cancelDraw();
    };
  });
  const isDrawing = !!drawing;
  useEffect(() => {
    if (!isDrawing || askDiscard) return;
    const onEscape = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || !isTop()) return;
      e.preventDefault();
      e.stopPropagation();
      escapeDraw.current();
    };
    window.addEventListener("keydown", onEscape, { capture: true });
    return () => window.removeEventListener("keydown", onEscape, { capture: true });
  }, [isDrawing, askDiscard, isTop]);
  const addDrawn = (m: Mark) => setDrawing((h) => (h ? addMark(h, m) : h));
  const applyCrop = () => {
    const r = crop;
    setCropping(false);
    if (r.x <= 0.001 && r.y <= 0.001 && r.width >= 0.999 && r.height >= 0.999) return;
    // Rounded so that the frame never ends past the picture's edge.
    const x = round(r.x);
    const y = round(r.y);
    add({ op: "crop", x, y, width: roundDown(Math.min(r.width, 1 - x)), height: roundDown(Math.min(r.height, 1 - y)) });
  };
  const save = async () => {
    if (!edit || ops.length === 0 || saving) return;
    setSaving(true);
    try {
      let steps: ImageOp[];
      try {
        // Without a drawing the steps go as they are (no wait before Save to Files opens).
        const plain = ops.filter((o): o is ImageOp => o.op !== "draw");
        steps = original && plain.length < ops.length ? await toServerOps(ops, original.naturalWidth, original.naturalHeight) : plain;
      } catch {
        toast.error(t("drawFailed"));
        return;
      }
      if (await edit.save(steps)) stopEdit();
    } finally {
      setSaving(false);
    }
  };

  // What the keys do now (the listener stays the same).
  const keys = useRef<{
    editing: boolean;
    cropping: boolean;
    drawing: boolean;
    rotate: (d: number) => void;
    undo: () => void;
    redo: () => void;
    applyCrop: () => void;
    tool: (t: DrawTool) => void;
    size: (d: number) => void;
    finishDraw: () => void;
    startDraw: () => void;
  } | null>(null);
  useEffect(() => {
    keys.current = {
      editing,
      cropping,
      drawing: !!drawing,
      redo,
      tool: (d: DrawTool) => setTool(d),
      size: (d: number) => setMarkSize((s) => Math.min(3, Math.max(1, s + d)) as MarkSize),
      finishDraw,
      startDraw: () => original && startDraw(),
      rotate: (d: number) => (editing ? add({ op: d > 0 ? "rotate_right" : "rotate_left" }) : setRotation((r) => (r + d + 360) % 360)),
      undo,
      applyCrop,
    };
  });
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!isTop() || e.defaultPrevented || isTypingTarget(document.activeElement)) return;
      const k = keys.current;
      if (!k) return;
      if (k.drawing) {
        const mod = e.ctrlKey || e.metaKey;
        const key = e.key.toLowerCase();
        if (mod && !e.altKey && (key === "z" || key === "y")) {
          e.preventDefault();
          if (key === "y" || e.shiftKey) k.redo();
          else k.undo();
          return;
        }
        if (mod || e.altKey) return;
        const tool = e.shiftKey ? undefined : DRAW_TOOLS.find((d) => TOOL_KEYS[d] === e.key);
        if (tool) k.tool(tool);
        else if (e.key === "[") k.size(-1);
        else if (e.key === "]") k.size(1);
        else if (e.key === "Enter") k.finishDraw();
        else return;
        e.preventDefault();
        return;
      }
      if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === "z" && k.editing) {
        e.preventDefault();
        k.undo();
        return;
      }
      if (e.ctrlKey || e.metaKey || e.altKey) return;
      if (k.cropping) {
        if (e.key === "Enter") {
          e.preventDefault();
          k.applyCrop();
        }
        return;
      }
      switch (e.key) {
        case "+":
        case "=":
          zoom.current?.zoomIn();
          break;
        case "-":
        case "_":
          zoom.current?.zoomOut();
          break;
        case "0":
          zoom.current?.fit();
          break;
        case "1":
          zoom.current?.actual();
          break;
        case "r":
          k.rotate(90);
          break;
        case "R":
          k.rotate(-90);
          break;
        case "d":
          if (!k.editing) return;
          k.startDraw();
          break;
        default:
          return;
      }
      e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [isTop]);

  const shown = (editing && ops.length > 0 && preview?.url) || src;
  // What a drawing is drawn on: the picture as the steps so far make it (not a preview of other steps).
  const drawBase = ops.length === 0 ? src : preview?.ops === ops ? (preview.url ?? src) : null;
  const size = original ? { width: original.naturalWidth, height: original.naturalHeight } : null;
  const resized = size && ops.length > 0 ? resultSize(size.width, size.height, ops) : null;
  // A drawing alone does not change the size: no arrow then.
  const after = resized && size && (resized.width !== size.width || resized.height !== size.height || ops.some((o) => o.op !== "draw")) ? resized : null;

  return (
    <div className="flex size-full min-h-0 flex-col" data-testid="image-preview">
      <div className="relative min-h-0 flex-1">
        {drawing ? (
          <DrawBox src={drawBase} marks={drawing.marks} tool={tool} color={color} size={markSize} onAdd={addDrawn} escapeRef={drawEscape} />
        ) : cropping ? (
          <CropBox src={shown} alt={alt} rect={crop} onChange={setCrop} />
        ) : (
          <ZoomableImage ref={zoom} src={shown} alt={alt} rotation={editing ? 0 : rotation} onZoomChange={setPercent} />
        )}
      </div>
      <div className="flex shrink-0 justify-center pt-3">
        {!editing ? (
          <div role="toolbar" aria-label={t("viewBar")} className={BAR}>
            <Tool label={`${t("zoomOut")} (-)`} onClick={() => zoom.current?.zoomOut()} testId="image-zoom-out">
              <ZoomOut className="size-4" />
            </Tool>
            <span className="min-w-12 text-center text-xs tabular-nums text-muted-foreground" data-testid="image-zoom-percent">
              {percent !== null ? `${percent} %` : ""}
            </span>
            <Tool label={`${t("zoomIn")} (+)`} onClick={() => zoom.current?.zoomIn()} testId="image-zoom-in">
              <ZoomIn className="size-4" />
            </Tool>
            <Tool label={`${t("fit")} (0)`} onClick={() => zoom.current?.fit()} testId="image-fit">
              <Maximize className="size-4" />
            </Tool>
            <Tool label={`${t("actualSize")} (1)`} onClick={() => zoom.current?.actual()} testId="image-actual">
              <span className="text-xs font-semibold">1:1</span>
            </Tool>
            <Sep />
            <Tool label={`${t("turnViewLeft")} (Shift+R)`} onClick={() => setRotation((r) => (r + 270) % 360)} testId="image-view-left">
              <RotateCcw className="size-4" />
            </Tool>
            <Tool label={`${t("turnViewRight")} (R)`} onClick={() => setRotation((r) => (r + 90) % 360)} testId="image-view-right">
              <RotateCw className="size-4" />
            </Tool>
            {edit && (
              <>
                <Sep />
                <button type="button" onClick={startEdit} className={cn(TOOL, "gap-1.5 px-2.5")} title={edit.kind === "copy" ? t("editCopyHint") : t("editHint")} data-testid="image-edit">
                  <Pencil className="size-4" />
                  <span className="text-sm">{t("edit")}</span>
                </button>
              </>
            )}
          </div>
        ) : drawing ? (
          <DrawBars
            tool={tool}
            onTool={setTool}
            color={color}
            onColor={setColor}
            size={markSize}
            onSize={setMarkSize}
            canUndo={drawing.marks.length > 0}
            canRedo={drawing.undone.length > 0}
            onUndo={undo}
            onRedo={redo}
            onCancel={cancelDraw}
            onDone={finishDraw}
          />
        ) : cropping ? (
          <div role="toolbar" aria-label={t("crop")} className={BAR}>
            <span className="px-2 text-xs text-muted-foreground">{t("cropHint")}</span>
            <button type="button" onClick={() => setCropping(false)} className={cn(TOOL, "gap-1.5 px-2.5")} data-testid="image-crop-cancel">
              <X className="size-4" />
              <span className="text-sm">{t("cancelCrop")}</span>
            </button>
            <button type="button" onClick={applyCrop} className={cn(TOOL, "gap-1.5 bg-primary px-2.5 text-primary-foreground hover:bg-primary/90 hover:text-primary-foreground")} data-testid="image-crop-apply">
              <Check className="size-4" />
              <span className="text-sm">{t("applyCrop")}</span>
            </button>
          </div>
        ) : (
          // The resize menu sits beside the bar, not in it: the bar scrolls sideways and would clip it.
          <div className="relative max-w-full">
          <div role="toolbar" aria-label={t("editBar")} className={BAR} data-testid="image-edit-bar">
            <Tool label={`${t("rotateLeft")} (Shift+R)`} onClick={() => add({ op: "rotate_left" })} testId="image-rotate-left">
              <RotateCcw className="size-4" />
            </Tool>
            <Tool label={`${t("rotateRight")} (R)`} onClick={() => add({ op: "rotate_right" })} testId="image-rotate-right">
              <RotateCw className="size-4" />
            </Tool>
            <Tool label={t("flipHorizontal")} onClick={() => add({ op: "flip_horizontal" })} testId="image-flip-h">
              <FlipHorizontal2 className="size-4" />
            </Tool>
            <Tool label={t("flipVertical")} onClick={() => add({ op: "flip_vertical" })} testId="image-flip-v">
              <FlipVertical2 className="size-4" />
            </Tool>
            <Tool label={t("resize")} onClick={() => setResizeOpen((o) => !o)} pressed={resizeOpen} testId="image-resize">
              <Scaling className="size-4" />
            </Tool>
            <Tool
              label={t("crop")}
              onClick={() => {
                setCrop(FULL_CROP);
                setResizeOpen(false);
                setCropping(true);
              }}
              testId="image-crop"
            >
              <Crop className="size-4" />
            </Tool>
            <Tool label={`${t("draw")} (D)`} onClick={startDraw} disabled={!original} testId="image-draw">
              <Brush className="size-4" />
            </Tool>
            <Tool label={`${t("undo")} (Ctrl+Z)`} onClick={undo} disabled={ops.length === 0} testId="image-undo">
              <Undo2 className="size-4" />
            </Tool>
            <Sep />
            <span className="px-1 text-xs tabular-nums text-muted-foreground" data-testid="image-edit-size">
              {size && (after ? t("newSize", { width: size.width, height: size.height, newWidth: after.width, newHeight: after.height }) : t("size", { width: size.width, height: size.height }))}
            </span>
            <button type="button" onClick={stopEdit} className={cn(TOOL, "px-2.5")} data-testid="image-edit-cancel">
              <span className="text-sm">{t("cancel")}</span>
            </button>
            <button
              type="button"
              onClick={() => void save()}
              disabled={ops.length === 0 || saving}
              className={cn(TOOL, "bg-primary px-3 text-primary-foreground hover:bg-primary/90 hover:text-primary-foreground disabled:opacity-50")}
              data-testid="image-edit-save"
            >
              <span className="text-sm">{saving ? t("saving") : edit?.kind === "copy" ? t("saveCopy") : t("save")}</span>
            </button>
          </div>
            {resizeOpen && <ResizeMenu size={size && resultSize(size.width, size.height, ops)} onPick={add} onClose={() => setResizeOpen(false)} />}
          </div>
        )}
      </div>
      <AlertDialog
        open={askDiscard}
        onCancel={() => setAskDiscard(false)}
        title={t("discardDrawing")}
        description={t("discardDrawingHint")}
        confirmLabel={t("discard")}
        cancelLabel={t("keepDrawing")}
        destructive
        initialFocus="cancel"
        onConfirm={() => {
          setAskDiscard(false);
          cancelDraw();
        }}
        testId="image-draw-discard"
      />
    </div>
  );
}

const round = (v: number) => Math.round(Math.min(1, Math.max(0, v)) * 10000) / 10000;
const roundDown = (v: number) => Math.floor(Math.min(1, Math.max(0, v)) * 10000 + 1e-6) / 10000;

const BAR = "flex max-w-full items-center gap-0.5 overflow-x-auto rounded-lg border border-border bg-background/95 p-1 shadow-sm";
/** Larger on a phone, for fingers. */
const TOOL =
  "inline-flex h-10 min-w-10 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-40 md:h-8 md:min-w-8";

function Tool({ label, onClick, children, disabled, pressed, testId }: { label: string; onClick: () => void; children: ReactNode; disabled?: boolean; pressed?: boolean; testId?: string }) {
  return (
    <button
      type="button"
      onClick={onClick}
      disabled={disabled}
      aria-pressed={pressed}
      title={label}
      aria-label={label}
      data-testid={testId}
      className={cn(TOOL, pressed && "bg-accent text-foreground")}
    >
      {children}
    </button>
  );
}

function Sep() {
  return <span aria-hidden className="mx-1 h-5 w-px shrink-0 bg-border" />;
}

/** *Resize*: for mail, half, or a long side typed in pixels. Never larger than it is. */
function ResizeMenu({ size, onPick, onClose }: { size: { width: number; height: number } | null; onPick: (op: ImageOp) => void; onClose: () => void }) {
  const t = useTranslations("reader.image");
  const [side, setSide] = useState(() => String(size ? Math.max(size.width, size.height) : MAIL_SIDE));
  const n = Number.parseInt(side, 10);
  const valid = Number.isFinite(n) && n >= 1;
  const item = "flex w-full items-center rounded-md px-3 py-2.5 text-left text-sm hover:bg-accent md:py-1.5";
  return (
    <>
      <button type="button" aria-hidden tabIndex={-1} className="fixed inset-0 z-10 cursor-default" onClick={onClose} />
      <div role="menu" aria-label={t("resize")} className="fixed inset-x-2 bottom-20 z-20 rounded-lg border border-border bg-popover p-1 text-popover-foreground shadow-lg md:absolute md:inset-x-auto md:bottom-full md:left-1/2 md:mb-2 md:w-72 md:-translate-x-1/2" data-testid="image-resize-menu">
        <button type="button" role="menuitem" className={item} onClick={() => onPick({ op: "resize", max_side: MAIL_SIDE })}>
          {t("resizeMail", { side: MAIL_SIDE })}
        </button>
        <button type="button" role="menuitem" className={item} onClick={() => onPick({ op: "resize", percent: 50 })}>
          {t("resizeHalf")}
        </button>
        <form
          className="flex items-center gap-2 px-3 py-2"
          onSubmit={(e) => {
            e.preventDefault();
            if (valid) onPick({ op: "resize", max_side: n });
          }}
        >
          <label htmlFor="image-resize-side" className="text-sm">
            {t("resizeSide")}
          </label>
          <input
            id="image-resize-side"
            type="number"
            min={1}
            inputMode="numeric"
            value={side}
            onChange={(e) => setSide(e.target.value)}
            className="h-9 w-20 rounded-md border border-input bg-background px-2 text-sm"
            data-testid="image-resize-side"
          />
          <span className="text-sm text-muted-foreground">px</span>
          <button type="submit" disabled={!valid} className="ml-auto rounded-md bg-primary px-2.5 py-1.5 text-sm text-primary-foreground disabled:opacity-50">
            {t("apply")}
          </button>
        </form>
      </div>
    </>
  );
}

type Handle = "move" | "nw" | "ne" | "sw" | "se" | "new";

/**
 * The picture with a crop rectangle: drag inside it to move it, a corner to
 * size it, or elsewhere on the picture to draw a new one. Fractions of the
 * picture shown.
 */
function CropBox({ src, alt, rect, onChange }: { src: string; alt: string; rect: Rect; onChange: (r: Rect) => void }) {
  const t = useTranslations("reader.image");
  const img = useRef<HTMLImageElement>(null);
  const [frame, setFrame] = useState<{ left: number; top: number; width: number; height: number } | null>(null);
  const drag = useRef<{ mode: Handle; x: number; y: number; r: Rect } | null>(null);

  useEffect(() => {
    const el = img.current;
    if (!el) return;
    const measure = () => setFrame({ left: el.offsetLeft, top: el.offsetTop, width: el.offsetWidth, height: el.offsetHeight });
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, [src]);

  /** A pointer as fractions of the picture. */
  const at = (e: { clientX: number; clientY: number }) => {
    const r = img.current?.getBoundingClientRect();
    if (!r || !r.width || !r.height) return { x: 0, y: 0 };
    return { x: clamp01((e.clientX - r.left) / r.width), y: clamp01((e.clientY - r.top) / r.height) };
  };

  const down = (e: ReactPointerEvent<HTMLDivElement>) => {
    const handle = (e.target as HTMLElement).closest<HTMLElement>("[data-handle]")?.dataset.handle as Handle | undefined;
    const p = at(e);
    e.currentTarget.setPointerCapture?.(e.pointerId);
    const mode = handle ?? "new";
    drag.current = { mode, x: p.x, y: p.y, r: mode === "new" ? { x: p.x, y: p.y, width: 0, height: 0 } : rect };
  };
  const move = (e: ReactPointerEvent<HTMLDivElement>) => {
    const d = drag.current;
    if (!d) return;
    const p = at(e);
    const r = d.r;
    let next: Rect;
    if (d.mode === "move") {
      next = { ...r, x: clamp(r.x + p.x - d.x, 0, 1 - r.width), y: clamp(r.y + p.y - d.y, 0, 1 - r.height) };
    } else {
      // The corner opposite the one dragged stays; a new one starts where pressed.
      const fixedX = d.mode === "nw" || d.mode === "sw" ? r.x + r.width : d.mode === "new" ? d.x : r.x;
      const fixedY = d.mode === "nw" || d.mode === "ne" ? r.y + r.height : d.mode === "new" ? d.y : r.y;
      next = { x: Math.min(fixedX, p.x), y: Math.min(fixedY, p.y), width: Math.abs(p.x - fixedX), height: Math.abs(p.y - fixedY) };
    }
    if (next.width >= MIN_CROP && next.height >= MIN_CROP) onChange(next);
  };
  const up = () => {
    drag.current = null;
  };

  const corner = "absolute flex size-8 items-center justify-center md:size-5";
  const dot = "size-4 rounded-sm border-2 border-primary bg-white md:size-3";
  return (
    <div className="relative flex size-full items-center justify-center overflow-hidden" data-testid="image-crop-box">
      {/* eslint-disable-next-line @next/next/no-img-element -- served by the API or a blob URL, not a static asset */}
      <img ref={img} src={src} alt={alt} draggable={false} onLoad={() => img.current && setFrame({ left: img.current.offsetLeft, top: img.current.offsetTop, width: img.current.offsetWidth, height: img.current.offsetHeight })} className="max-h-full max-w-full select-none object-contain" />
      <div
        className="absolute touch-none select-none overflow-hidden"
        style={frame ? { left: frame.left, top: frame.top, width: frame.width, height: frame.height } : { inset: 0 }}
        onPointerDown={down}
        onPointerMove={move}
        onPointerUp={up}
        onPointerCancel={up}
        role="group"
        aria-label={t("crop")}
        data-testid="image-crop-area"
      >
        <div
          data-handle="move"
          className="absolute cursor-move border-2 border-white shadow-[0_0_0_9999px_rgba(0,0,0,0.55)]"
          style={{ left: `${rect.x * 100}%`, top: `${rect.y * 100}%`, width: `${rect.width * 100}%`, height: `${rect.height * 100}%` }}
          data-testid="image-crop-rect"
        >
          <span data-handle="nw" className={cn(corner, "left-0 top-0 cursor-nwse-resize")}>
            <span className={dot} />
          </span>
          <span data-handle="ne" className={cn(corner, "right-0 top-0 cursor-nesw-resize")}>
            <span className={dot} />
          </span>
          <span data-handle="sw" className={cn(corner, "bottom-0 left-0 cursor-nesw-resize")}>
            <span className={dot} />
          </span>
          <span data-handle="se" className={cn(corner, "bottom-0 right-0 cursor-nwse-resize")}>
            <span className={dot} />
          </span>
        </div>
      </div>
    </div>
  );
}

const clamp = (v: number, lo: number, hi: number) => Math.min(hi, Math.max(lo, v));
const clamp01 = (v: number) => clamp(v, 0, 1);

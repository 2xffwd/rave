/**
 * Drawing on a picture in Quick edit (#121): the marks (pen, arrow, circle,
 * rectangle, text, a pixelated box), their undo and redo, and how they are
 * drawn on a canvas. Positions and sizes are fractions of the picture, so
 * the same marks draw on the small canvas shown and on the full picture.
 *
 * On Save, the marks are drawn by the browser on a transparent PNG laid over
 * the picture by the server (`overlay`); a pixelated box is the server's
 * (`pixelate`), on the picture's own pixels, so what it hides is gone from
 * the saved file. The preview pixelates the same way.
 */

export type DrawTool = "pen" | "arrow" | "ellipse" | "rect" | "text" | "blur";
export const DRAW_TOOLS: DrawTool[] = ["pen", "arrow", "ellipse", "rect", "text", "blur"];
/** A tool's key while drawing. */
export const TOOL_KEYS: Record<DrawTool, string> = { pen: "p", arrow: "a", ellipse: "e", rect: "r", text: "t", blur: "b" };

/** The colours offered, red first (the default). */
export const DRAW_COLORS = [
  { id: "red", value: "#ef4444" },
  { id: "yellow", value: "#facc15" },
  { id: "green", value: "#22c55e" },
  { id: "blue", value: "#3b82f6" },
  { id: "black", value: "#000000" },
  { id: "white", value: "#ffffff" },
] as const;

export type MarkSize = 1 | 2 | 3;
export const MARK_SIZES: MarkSize[] = [1, 2, 3];
/** A line's width as a fraction of the picture's long side. */
const LINE = { 1: 0.004, 2: 0.008, 3: 0.016 } as const;
/** A text's height as a fraction of the picture's long side. */
const TEXT = { 1: 0.03, 2: 0.045, 3: 0.07 } as const;
/** At most this many characters in a text mark. */
export const MAX_TEXT = 200;

/** A pixelated box's blocks: the long side over this, at least `MIN_BLOCK` px (as the server). */
export const BLOCKS_PER_LONG_SIDE = 64;
export const MIN_BLOCK = 4;

export interface Point {
  x: number;
  y: number;
}

export type Mark =
  | { tool: "pen"; color: string; size: MarkSize; points: Point[] }
  | { tool: "arrow" | "ellipse" | "rect"; color: string; size: MarkSize; from: Point; to: Point }
  | { tool: "text"; color: string; size: MarkSize; at: Point; text: string }
  | { tool: "blur"; from: Point; to: Point };

/** Marks drawn, and those undone that Redo brings back. */
export interface DrawHistory {
  marks: Mark[];
  undone: Mark[];
}

export const emptyHistory = (marks: Mark[] = []): DrawHistory => ({ marks, undone: [] });
/** A new mark: what was undone cannot be redone any more. */
export const addMark = (h: DrawHistory, m: Mark): DrawHistory => ({ marks: [...h.marks, m], undone: [] });
export const undoMark = (h: DrawHistory): DrawHistory =>
  h.marks.length === 0 ? h : { marks: h.marks.slice(0, -1), undone: [...h.undone, h.marks[h.marks.length - 1]] };
export const redoMark = (h: DrawHistory): DrawHistory =>
  h.undone.length === 0 ? h : { marks: [...h.marks, h.undone[h.undone.length - 1]], undone: h.undone.slice(0, -1) };

export interface Box {
  x: number;
  y: number;
  width: number;
  height: number;
}

const clamp01 = (v: number) => Math.min(1, Math.max(0, v));
const r4 = (v: number) => Math.round(v * 10000) / 10000;

/** The box between two points, inside the picture (fractions, 4 decimals, never past its edge). */
export function boxOf(a: Point, b: Point): Box {
  const x = r4(clamp01(Math.min(a.x, b.x)));
  const y = r4(clamp01(Math.min(a.y, b.y)));
  const width = Math.floor(Math.min(clamp01(Math.max(a.x, b.x)) - x, 1 - x) * 10000 + 1e-6) / 10000;
  const height = Math.floor(Math.min(clamp01(Math.max(a.y, b.y)) - y, 1 - y) * 10000 + 1e-6) / 10000;
  return { x, y, width, height };
}

/** Whether a mark just drawn is worth keeping (not a stray tap of a shape). */
export function isMark(m: Mark): boolean {
  switch (m.tool) {
    case "pen":
      return m.points.length > 0;
    case "text":
      return m.text.trim().length > 0;
    case "blur": {
      const b = boxOf(m.from, m.to);
      return b.width >= 0.005 && b.height >= 0.005;
    }
    default:
      return Math.hypot(m.to.x - m.from.x, m.to.y - m.from.y) >= 0.005;
  }
}

/** The marks in the order the server takes them: runs of drawn marks (one overlay each) and pixelated boxes. */
export type Segment = { kind: "marks"; marks: Mark[] } | { kind: "blur"; box: Box };

export function segments(marks: Mark[]): Segment[] {
  const out: Segment[] = [];
  for (const m of marks) {
    if (m.tool === "blur") {
      const box = boxOf(m.from, m.to);
      if (box.width > 0 && box.height > 0) out.push({ kind: "blur", box });
      continue;
    }
    const last = out[out.length - 1];
    if (last?.kind === "marks") last.marks.push(m);
    else out.push({ kind: "marks", marks: [m] });
  }
  return out;
}

export const lineWidth = (size: MarkSize, w: number, h: number) => Math.max(1.5, Math.max(w, h) * LINE[size]);
export const textHeight = (size: MarkSize, w: number, h: number) => Math.max(8, Math.max(w, h) * TEXT[size]);
export const blockSize = (w: number, h: number) => Math.max(MIN_BLOCK, Math.ceil(Math.max(w, h) / BLOCKS_PER_LONG_SIDE));
export const textFont = (px: number) => `600 ${px}px system-ui, -apple-system, "Segoe UI", Roboto, sans-serif`;

/** White text gets a dark edge and dark text a light one, to read on any photo. */
function edgeOf(color: string): string {
  const n = Number.parseInt(color.slice(1), 16);
  const lum = 0.299 * ((n >> 16) & 255) + 0.587 * ((n >> 8) & 255) + 0.114 * (n & 255);
  return lum > 140 ? "rgba(0,0,0,0.7)" : "rgba(255,255,255,0.8)";
}

/**
 * Pixels `left`..`left+width` × `top`..`top+height` of an RGBA buffer
 * `w` pixels wide replaced by blocks of their average, the grid starting at
 * the picture's top left (as the server does). `origin`: where the buffer's
 * top left is on the picture, when it holds only a part of it.
 */
export function pixelate(
  data: Uint8ClampedArray,
  w: number,
  rect: { left: number; top: number; width: number; height: number },
  block: number,
  origin: Point = { x: 0, y: 0 },
) {
  const right = rect.left + rect.width;
  const bottom = rect.top + rect.height;
  for (let by = rect.top - ((rect.top + origin.y) % block); by < bottom; by += block) {
    const y0 = Math.max(by, rect.top);
    const y1 = Math.min(by + block, bottom);
    for (let bx = rect.left - ((rect.left + origin.x) % block); bx < right; bx += block) {
      const x0 = Math.max(bx, rect.left);
      const x1 = Math.min(bx + block, right);
      const sum = [0, 0, 0, 0];
      for (let y = y0; y < y1; y++) {
        for (let x = x0; x < x1; x++) {
          const i = (y * w + x) * 4;
          sum[0] += data[i];
          sum[1] += data[i + 1];
          sum[2] += data[i + 2];
          sum[3] += data[i + 3];
        }
      }
      const n = (x1 - x0) * (y1 - y0);
      const avg = sum.map((s) => Math.floor((s + n / 2) / n));
      for (let y = y0; y < y1; y++) {
        for (let x = x0; x < x1; x++) {
          const i = (y * w + x) * 4;
          data[i] = avg[0];
          data[i + 1] = avg[1];
          data[i + 2] = avg[2];
          data[i + 3] = avg[3];
        }
      }
    }
  }
}

/** The box in whole pixels of a `w`×`h` canvas (as the server rounds a crop). */
export function pixelBox(b: Box, w: number, h: number) {
  const left = Math.min(Math.round(b.x * w), w - 1);
  const top = Math.min(Math.round(b.y * h), h - 1);
  const width = Math.min(Math.max(1, Math.round(b.width * w)), w - left);
  const height = Math.min(Math.max(1, Math.round(b.height * h)), h - top);
  return { left, top, width, height };
}

type Ctx = CanvasRenderingContext2D | OffscreenCanvasRenderingContext2D;

/**
 * The marks drawn in order on a `w`×`h` canvas. Pixelated boxes are done on
 * the canvas's pixels with `pixelate` (the preview), or left out (the
 * overlay saved: the server pixelates the picture itself).
 */
export function drawMarks(ctx: Ctx, w: number, h: number, marks: Mark[], { pixelate: doPixelate }: { pixelate: boolean }) {
  for (const m of marks) {
    if (m.tool === "blur") {
      if (!doPixelate) continue;
      const box = boxOf(m.from, m.to);
      if (box.width <= 0 || box.height <= 0) continue;
      const r = pixelBox(box, w, h);
      const img = ctx.getImageData(r.left, r.top, r.width, r.height);
      // The grid is the whole canvas's: the box's pixels sit at (left, top) on it.
      pixelate(img.data, r.width, { left: 0, top: 0, width: r.width, height: r.height }, blockSize(w, h), { x: r.left, y: r.top });
      ctx.putImageData(img, r.left, r.top);
      continue;
    }
    ctx.save();
    ctx.lineCap = "round";
    ctx.lineJoin = "round";
    if (m.tool === "text") {
      const px = textHeight(m.size, w, h);
      ctx.font = textFont(px);
      ctx.textBaseline = "top";
      const x = m.at.x * w;
      const y = m.at.y * h;
      ctx.strokeStyle = edgeOf(m.color);
      ctx.lineWidth = Math.max(2, px / 7);
      ctx.strokeText(m.text, x, y);
      ctx.fillStyle = m.color;
      ctx.fillText(m.text, x, y);
      ctx.restore();
      continue;
    }
    const lw = lineWidth(m.size, w, h);
    ctx.strokeStyle = m.color;
    ctx.fillStyle = m.color;
    ctx.lineWidth = lw;
    ctx.beginPath();
    if (m.tool === "pen") {
      const [first, ...rest] = m.points;
      if (rest.length === 0) {
        // A dot.
        ctx.arc(first.x * w, first.y * h, lw / 2, 0, Math.PI * 2);
        ctx.fill();
      } else {
        ctx.moveTo(first.x * w, first.y * h);
        for (const p of rest) ctx.lineTo(p.x * w, p.y * h);
        ctx.stroke();
      }
    } else {
      const x1 = m.from.x * w;
      const y1 = m.from.y * h;
      const x2 = m.to.x * w;
      const y2 = m.to.y * h;
      if (m.tool === "rect") {
        ctx.rect(Math.min(x1, x2), Math.min(y1, y2), Math.abs(x2 - x1), Math.abs(y2 - y1));
        ctx.stroke();
      } else if (m.tool === "ellipse") {
        ctx.ellipse((x1 + x2) / 2, (y1 + y2) / 2, Math.abs(x2 - x1) / 2, Math.abs(y2 - y1) / 2, 0, 0, Math.PI * 2);
        ctx.stroke();
      } else {
        // The shaft stops at the head's base, so the round cap does not poke through the point.
        const angle = Math.atan2(y2 - y1, x2 - x1);
        const len = Math.hypot(x2 - x1, y2 - y1);
        const head = Math.min(len * 0.6, Math.max(lw * 4, Math.max(w, h) * 0.02));
        const spread = Math.PI / 7;
        ctx.moveTo(x1, y1);
        ctx.lineTo(x2 - Math.cos(angle) * head * 0.8, y2 - Math.sin(angle) * head * 0.8);
        ctx.stroke();
        ctx.beginPath();
        ctx.moveTo(x2, y2);
        ctx.lineTo(x2 - head * Math.cos(angle - spread), y2 - head * Math.sin(angle - spread));
        ctx.lineTo(x2 - head * Math.cos(angle + spread), y2 - head * Math.sin(angle + spread));
        ctx.closePath();
        ctx.fill();
      }
    }
    ctx.restore();
  }
}

/** The largest canvas drawn for an overlay (Safari's limit is 16.7 megapixels); the server scales it up. */
export const MAX_OVERLAY_PIXELS = 16_000_000;

/** The size an overlay for a `w`×`h` picture is drawn at. */
export function overlaySize(w: number, h: number): { width: number; height: number } {
  if (w * h <= MAX_OVERLAY_PIXELS) return { width: w, height: h };
  const k = Math.sqrt(MAX_OVERLAY_PIXELS / (w * h));
  return { width: Math.max(1, Math.floor(w * k)), height: Math.max(1, Math.floor(h * k)) };
}

/** Marks drawn on a transparent PNG for a `w`×`h` picture, as base64 (the server's `overlay`). */
export async function renderOverlay(marks: Mark[], w: number, h: number): Promise<string> {
  const size = overlaySize(w, h);
  const canvas = document.createElement("canvas");
  canvas.width = size.width;
  canvas.height = size.height;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("canvas");
  drawMarks(ctx, size.width, size.height, marks, { pixelate: false });
  const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/png"));
  if (!blob) throw new Error("canvas");
  return base64(new Uint8Array(await blob.arrayBuffer()));
}

export function base64(bytes: Uint8Array): string {
  let s = "";
  for (let i = 0; i < bytes.length; i += 0x8000) s += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(s);
}

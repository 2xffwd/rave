/**
 * Quick edits of pictures (#107): the steps the server applies
 * (`POST /api/files/{id}/image-edit`, or `image_ops` of Save to Files), their
 * result size, and a preview of them drawn in this browser before Save.
 * Drawing (#121) is a step of its own here (`draw`, its marks editable until
 * Save), made into the server's `overlay` and `pixelate` steps on Save.
 */
import type { ImageOp } from "@/types/generated/ImageOp";
import { drawMarks, renderOverlay, segments, type Mark } from "@/lib/imageDraw";

export type { ImageOp };

/** Marks drawn on the picture as it is at this step. */
export interface DrawOp {
  op: "draw";
  marks: Mark[];
}
/** A step of the edit here: the server's, or marks drawn. */
export type EditOp = ImageOp | DrawOp;

/** The long side of *For mail*. */
export const MAIL_SIDE = 1600;

/** Types the server edits (it reads the content; GIF is saved as PNG). */
const EDITABLE = new Set(["image/jpeg", "image/jpg", "image/pjpeg", "image/png", "image/webp", "image/tiff", "image/gif"]);
const EDITABLE_EXT = /\.(jpe?g|png|webp|tiff?|gif)$/i;

export function isEditableImage(contentType: string, name?: string | null): boolean {
  return EDITABLE.has(contentType.toLowerCase().split(";")[0].trim()) || (!!name && EDITABLE_EXT.test(name));
}

/** The size after the steps, as the server computes it. */
export function resultSize(width: number, height: number, ops: EditOp[]): { width: number; height: number } {
  let w = width;
  let h = height;
  for (const op of ops) {
    switch (op.op) {
      case "rotate_left":
      case "rotate_right":
        [w, h] = [h, w];
        break;
      case "resize": {
        const scale = op.max_side != null ? op.max_side / Math.max(w, h) : (op.percent ?? 100) / 100;
        if (scale < 1) {
          w = Math.max(1, Math.round(w * scale));
          h = Math.max(1, Math.round(h * scale));
        }
        break;
      }
      case "crop": {
        const left = Math.min(Math.round(op.x * w), w - 1);
        const top = Math.min(Math.round(op.y * h), h - 1);
        w = Math.min(Math.max(1, Math.round(op.width * w)), w - left);
        h = Math.min(Math.max(1, Math.round(op.height * h)), h - top);
        break;
      }
      default:
        break;
    }
  }
  return { width: w, height: h };
}

/** The steps that make a view turned by `deg` (90° steps) the picture itself. */
export function opsForRotation(deg: number): ImageOp[] {
  const quarter = (((Math.round(deg / 90) % 4) + 4) % 4) as 0 | 1 | 2 | 3;
  return quarter === 0 ? [] : quarter === 1 ? [{ op: "rotate_right" }] : quarter === 2 ? [{ op: "rotate_right" }, { op: "rotate_right" }] : [{ op: "rotate_left" }];
}

/** The longest side of the preview drawn here (the server works on the full picture). */
const PREVIEW_SIDE = 2048;

/**
 * The steps drawn on a canvas, as an object URL (revoke it), or null where
 * a canvas cannot draw (the original is shown then). Resizes only change
 * the numbers shown, not the preview's pixels.
 */
export async function renderPreview(img: HTMLImageElement, ops: EditOp[]): Promise<string | null> {
  const w0 = img.naturalWidth;
  const h0 = img.naturalHeight;
  if (!w0 || !h0) return null;
  const k = Math.min(1, PREVIEW_SIDE / Math.max(w0, h0));
  let canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(w0 * k));
  canvas.height = Math.max(1, Math.round(h0 * k));
  const ctx = canvas.getContext("2d");
  if (!ctx) return null;
  ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
  for (const op of ops) {
    if (op.op === "resize") continue;
    if (op.op === "draw") {
      const c = canvas.getContext("2d");
      if (!c) return null;
      drawMarks(c, canvas.width, canvas.height, op.marks, { pixelate: true });
      continue;
    }
    // The server's own forms of drawing (made only on Save).
    if (op.op === "pixelate" || op.op === "overlay") continue;
    const src = canvas;
    const next = document.createElement("canvas");
    const c = next.getContext("2d");
    if (!c) return null;
    switch (op.op) {
      case "rotate_left":
      case "rotate_right":
        next.width = src.height;
        next.height = src.width;
        c.translate(next.width / 2, next.height / 2);
        c.rotate(op.op === "rotate_right" ? Math.PI / 2 : -Math.PI / 2);
        c.drawImage(src, -src.width / 2, -src.height / 2);
        break;
      case "flip_horizontal":
      case "flip_vertical":
        next.width = src.width;
        next.height = src.height;
        if (op.op === "flip_horizontal") c.setTransform(-1, 0, 0, 1, src.width, 0);
        else c.setTransform(1, 0, 0, -1, 0, src.height);
        c.drawImage(src, 0, 0);
        break;
      case "crop": {
        const { width, height } = resultSize(src.width, src.height, [op]);
        const left = Math.min(Math.round(op.x * src.width), src.width - 1);
        const top = Math.min(Math.round(op.y * src.height), src.height - 1);
        next.width = width;
        next.height = height;
        c.drawImage(src, left, top, width, height, 0, 0, width, height);
        break;
      }
    }
    canvas = next;
  }
  const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/png"));
  return blob ? URL.createObjectURL(blob) : null;
}

/**
 * The steps as the server takes them, for a `width`×`height` picture:
 * marks drawn become overlays (drawn here at the size of the picture at
 * that step) and pixelated boxes, in the order drawn.
 */
export async function toServerOps(
  ops: EditOp[],
  width: number,
  height: number,
  overlay: (marks: Mark[], w: number, h: number) => Promise<string> = renderOverlay,
): Promise<ImageOp[]> {
  const out: ImageOp[] = [];
  let size = { width, height };
  for (const op of ops) {
    if (op.op !== "draw") {
      out.push(op);
      size = resultSize(size.width, size.height, [op]);
      continue;
    }
    for (const s of segments(op.marks)) {
      if (s.kind === "blur") out.push({ op: "pixelate", ...s.box });
      else out.push({ op: "overlay", png: await overlay(s.marks, size.width, size.height) });
    }
  }
  return out;
}

/** A picture loaded for drawing (same origin or a blob: URL). */
export function loadImage(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.decoding = "async";
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error("image"));
    img.src = src;
  });
}

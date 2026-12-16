import { describe, expect, it, vi } from "vitest";
import {
  addMark,
  base64,
  blockSize,
  boxOf,
  drawMarks,
  emptyHistory,
  isMark,
  overlaySize,
  pixelate,
  redoMark,
  segments,
  undoMark,
  type Mark,
} from "@/lib/imageDraw";
import { resultSize, toServerOps, type EditOp } from "@/lib/imageEdit";

const pen = (x: number): Mark => ({ tool: "pen", color: "#ef4444", size: 2, points: [{ x, y: 0.5 }] });
const blur = (x: number, y: number, w: number, h: number): Mark => ({ tool: "blur", from: { x, y }, to: { x: x + w, y: y + h } });

/** A `w`×`h` RGBA buffer, a one-pixel black and white checkerboard (like small text). */
function checkerboard(w: number, h: number): Uint8ClampedArray {
  const d = new Uint8ClampedArray(w * h * 4);
  for (let y = 0; y < h; y++)
    for (let x = 0; x < w; x++) {
      const v = (x + y) % 2 === 0 ? 0 : 255;
      d.set([v, v, v, 255], (y * w + x) * 4);
    }
  return d;
}
const at = (d: Uint8ClampedArray, w: number, x: number, y: number) => Array.from(d.subarray((y * w + x) * 4, (y * w + x) * 4 + 4));

describe("drawing history", () => {
  it("undoes and redoes marks, and a new mark ends the redo", () => {
    let h = emptyHistory();
    h = addMark(h, pen(0.1));
    h = addMark(h, pen(0.2));
    h = undoMark(h);
    expect(h.marks).toEqual([pen(0.1)]);
    expect(h.undone).toEqual([pen(0.2)]);
    h = redoMark(h);
    expect(h.marks).toEqual([pen(0.1), pen(0.2)]);
    h = undoMark(undoMark(h));
    expect(h.marks).toEqual([]);
    // Redo brings back the last undone first.
    expect(redoMark(h).marks).toEqual([pen(0.1)]);
    h = addMark(h, pen(0.3));
    expect(h.undone).toEqual([]);
    expect(redoMark(h)).toBe(h);
    expect(undoMark(emptyHistory())).toEqual(emptyHistory());
  });

  it("keeps marks that are marks: not a shape from a tap, not empty text", () => {
    expect(isMark(pen(0.1))).toBe(true);
    expect(isMark({ tool: "rect", color: "#000000", size: 1, from: { x: 0.2, y: 0.2 }, to: { x: 0.2, y: 0.201 } })).toBe(false);
    expect(isMark({ tool: "arrow", color: "#000000", size: 1, from: { x: 0.2, y: 0.2 }, to: { x: 0.5, y: 0.5 } })).toBe(true);
    expect(isMark({ tool: "text", color: "#000000", size: 1, at: { x: 0.2, y: 0.2 }, text: "  " })).toBe(false);
    expect(isMark(blur(0.1, 0.1, 0.3, 0.001))).toBe(false);
    expect(isMark(blur(0.1, 0.1, 0.3, 0.2))).toBe(true);
  });
});

describe("boxes and segments", () => {
  it("makes a box from two points in any order, inside the picture", () => {
    expect(boxOf({ x: 0.6, y: 0.7 }, { x: 0.2, y: 0.1 })).toEqual({ x: 0.2, y: 0.1, width: 0.4, height: 0.6 });
    const b = boxOf({ x: -0.5, y: 0.33333 }, { x: 1.5, y: 1.2 });
    expect(b.x).toBe(0);
    expect(b.y + b.height).toBeLessThanOrEqual(1);
    expect(b.width).toBe(1);
  });

  it("splits the marks into overlays and pixelated boxes in the order drawn", () => {
    const s = segments([pen(0.1), pen(0.2), blur(0.1, 0.1, 0.2, 0.2), pen(0.3), blur(0, 0, 0, 0)]);
    expect(s).toEqual([
      { kind: "marks", marks: [pen(0.1), pen(0.2)] },
      { kind: "blur", box: { x: 0.1, y: 0.1, width: 0.2, height: 0.2 } },
      { kind: "marks", marks: [pen(0.3)] },
    ]);
  });
});

describe("pixelate", () => {
  it("leaves only each block's average in the box, nothing outside it", () => {
    const w = 64;
    const h = 32;
    const d = checkerboard(w, h);
    expect(blockSize(w, h)).toBe(4);
    pixelate(d, w, { left: 0, top: 0, width: 32, height: 32 }, 4);
    for (let y = 0; y < h; y++) {
      for (let x = 0; x < 32; x++) expect(at(d, w, x, y)).toEqual([128, 128, 128, 255]);
      for (let x = 32; x < w; x++) expect(at(d, w, x, y)[0]).toBe((x + y) % 2 === 0 ? 0 : 255);
    }
  });

  it("lines the blocks up with the picture's grid when given a part of it", () => {
    // Columns 2..5 of a picture with 4-pixel blocks: 2-3 are one block, 4-5 the next.
    const part = checkerboard(4, 4);
    pixelate(part, 4, { left: 0, top: 0, width: 4, height: 4 }, 4, { x: 2, y: 0 });
    expect(at(part, 4, 0, 0)).toEqual(at(part, 4, 1, 3));
    expect(at(part, 4, 2, 0)).toEqual(at(part, 4, 3, 3));
  });
});

/** A 2D context over a real pixel buffer: what drawMarks reads and writes back. */
function fakeContext(w: number, h: number, data: Uint8ClampedArray) {
  const noop = () => {};
  return {
    getImageData: (x: number, y: number, cw: number, ch: number) => {
      const out = new Uint8ClampedArray(cw * ch * 4);
      for (let r = 0; r < ch; r++) out.set(data.subarray(((y + r) * w + x) * 4, ((y + r) * w + x + cw) * 4), r * cw * 4);
      return { data: out, width: cw, height: ch };
    },
    putImageData: (img: { data: Uint8ClampedArray; width: number; height: number }, x: number, y: number) => {
      for (let r = 0; r < img.height; r++) data.set(img.data.subarray(r * img.width * 4, (r + 1) * img.width * 4), ((y + r) * w + x) * 4);
    },
    save: noop,
    restore: noop,
    beginPath: noop,
    moveTo: noop,
    lineTo: vi.fn(),
    stroke: vi.fn(),
    fill: noop,
    arc: noop,
    rect: vi.fn(),
    ellipse: noop,
    closePath: noop,
    strokeText: noop,
    fillText: vi.fn(),
  };
}

describe("drawMarks", () => {
  it("pixelates a blurred box on the canvas's own pixels in the preview, and leaves it to the server in the overlay", () => {
    const w = 64;
    const h = 32;
    const data = checkerboard(w, h);
    const ctx = fakeContext(w, h, data);
    const marks: Mark[] = [{ tool: "rect", color: "#ef4444", size: 1, from: { x: 0.5, y: 0.5 }, to: { x: 0.9, y: 0.9 } }, blur(0.25, 0.25, 0.25, 0.5)];

    // The overlay: the rectangle only, no pixels touched.
    drawMarks(ctx as unknown as CanvasRenderingContext2D, w, h, marks, { pixelate: false });
    expect(ctx.rect).toHaveBeenCalledWith(32, 16, expect.closeTo(25.6, 3), expect.closeTo(12.8, 3));
    expect(data).toEqual(checkerboard(w, h));

    // The preview: x 16..32, y 8..24 are block averages, the rest untouched.
    drawMarks(ctx as unknown as CanvasRenderingContext2D, w, h, marks, { pixelate: true });
    for (let y = 0; y < h; y++)
      for (let x = 0; x < w; x++) {
        const inBox = x >= 16 && x < 32 && y >= 8 && y < 24;
        expect(at(data, w, x, y)[0], `(${x},${y})`).toBe(inBox ? 128 : (x + y) % 2 === 0 ? 0 : 255);
      }
  });

  it("draws text with the colour chosen", () => {
    const ctx = fakeContext(10, 10, new Uint8ClampedArray(400));
    drawMarks(ctx as unknown as CanvasRenderingContext2D, 1000, 500, [{ tool: "text", color: "#3b82f6", size: 2, at: { x: 0.1, y: 0.2 }, text: "Here" }], { pixelate: true });
    expect(ctx.fillText).toHaveBeenCalledWith("Here", 100, 100);
  });
});

describe("toServerOps", () => {
  it("turns drawings into overlays at the size of the picture at that step, and pixelated boxes, in order", async () => {
    const overlay = vi.fn(async (marks: Mark[], w: number, h: number) => `png:${marks.length}:${w}x${h}`);
    const ops: EditOp[] = [
      { op: "rotate_right" },
      { op: "draw", marks: [pen(0.1), blur(0.1, 0.2, 0.3, 0.4), pen(0.2), pen(0.3)] },
      { op: "crop", x: 0, y: 0, width: 0.5, height: 0.5 },
      { op: "draw", marks: [pen(0.4)] },
    ];
    const out = await toServerOps(ops, 4000, 3000, overlay);
    expect(out).toEqual([
      { op: "rotate_right" },
      { op: "overlay", png: "png:1:3000x4000" },
      { op: "pixelate", x: 0.1, y: 0.2, width: 0.3, height: 0.4 },
      { op: "overlay", png: "png:2:3000x4000" },
      { op: "crop", x: 0, y: 0, width: 0.5, height: 0.5 },
      { op: "overlay", png: "png:1:1500x2000" },
    ]);
    // A drawing does not change the size.
    expect(resultSize(4000, 3000, ops)).toEqual({ width: 1500, height: 2000 });
  });

  it("leaves steps without drawings as they are", async () => {
    const overlay = vi.fn();
    expect(await toServerOps([{ op: "flip_vertical" }], 10, 10, overlay)).toEqual([{ op: "flip_vertical" }]);
    expect(overlay).not.toHaveBeenCalled();
  });
});

describe("overlay size and encoding", () => {
  it("draws an overlay of a huge picture smaller (the server scales it up)", () => {
    expect(overlaySize(4000, 3000)).toEqual({ width: 4000, height: 3000 });
    const s = overlaySize(8000, 6000);
    expect(s.width * s.height).toBeLessThanOrEqual(16_000_000);
    expect(s.width / s.height).toBeCloseTo(4 / 3, 2);
  });

  it("encodes bytes as base64, large ones too", () => {
    expect(base64(new Uint8Array([137, 80, 78, 71]))).toBe("iVBORw==");
    const big = new Uint8Array(100_000).fill(65);
    expect(atob(base64(big)).length).toBe(100_000);
  });
});

import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ImagePreview } from "../ImagePreview";
import { renderOverlay } from "@/lib/imageDraw";

// The canvas drawing is the browser's: here the preview is a fixed URL.
vi.mock("@/lib/imageEdit", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/imageEdit")>()),
  loadImage: vi.fn(async () => ({ naturalWidth: 4000, naturalHeight: 3000 }) as HTMLImageElement),
  renderPreview: vi.fn(async () => "blob:edited"),
}));
vi.mock("@/lib/imageDraw", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/imageDraw")>()),
  renderOverlay: vi.fn(async () => "PNG"),
}));

const zoomBox = () => screen.getByTestId("zoomable-image");
const zoom = () => Number(zoomBox().getAttribute("data-zoom"));
const rotation = () => Number(zoomBox().getAttribute("data-rotation"));
const key = (k: string, init: KeyboardEventInit = {}) => fireEvent.keyDown(window, { key: k, ...init });

/** A box 800×600 and a picture 4000×3000: fitted at 20 %. */
function sized() {
  const box = zoomBox();
  Object.defineProperty(box, "clientWidth", { configurable: true, value: 800 });
  Object.defineProperty(box, "clientHeight", { configurable: true, value: 600 });
  const img = within(box).getByRole("img");
  Object.defineProperty(img, "naturalWidth", { configurable: true, value: 4000 });
  Object.defineProperty(img, "naturalHeight", { configurable: true, value: 3000 });
  fireEvent.load(img);
}

describe("ImagePreview: the view", () => {
  it("zooms with the buttons and + / -, back to fit with 0", () => {
    render(<ImagePreview src="/a.jpg" alt="a" />);
    fireEvent.click(screen.getByRole("button", { name: "Zoom in (+)" }));
    expect(zoom()).toBe(1.25);
    key("+");
    expect(zoom()).toBeCloseTo(1.56, 2);
    key("-");
    expect(zoom()).toBe(1.25);
    fireEvent.click(screen.getByRole("button", { name: "Zoom out (-)" }));
    expect(zoom()).toBe(1);
    key("=");
    key("0");
    expect(zoom()).toBe(1);
  });

  it("shows the size in percent of the picture's own and goes to 100 % with 1 or 1:1", async () => {
    render(<ImagePreview src="/a.jpg" alt="a" />);
    sized();
    await waitFor(() => expect(screen.getByTestId("image-zoom-percent").textContent).not.toBe(""));
    const fitted = Number.parseInt(screen.getByTestId("image-zoom-percent").textContent ?? "", 10);
    key("1");
    expect(screen.getByTestId("image-zoom-percent").textContent).toBe("100 %");
    expect(zoom()).toBeCloseTo(100 / fitted, 1);
    fireEvent.click(screen.getByRole("button", { name: "Fit (0)" }));
    expect(zoom()).toBe(1);
    fireEvent.click(screen.getByRole("button", { name: "Actual size (100 %) (1)" }));
    expect(screen.getByTestId("image-zoom-percent").textContent).toBe("100 %");
  });

  it("turns the view with R and Shift+R and the buttons, without changing the file", () => {
    const save = vi.fn();
    render(<ImagePreview src="/a.jpg" alt="a" edit={{ kind: "version", save }} />);
    key("r");
    expect(rotation()).toBe(90);
    key("R", { shiftKey: true });
    key("R", { shiftKey: true });
    expect(rotation()).toBe(270);
    fireEvent.click(screen.getByRole("button", { name: "Turn the view right (R)" }));
    expect(rotation()).toBe(0);
    fireEvent.click(screen.getByRole("button", { name: "Turn the view left (Shift+R)" }));
    expect(rotation()).toBe(270);
    expect(save).not.toHaveBeenCalled();
  });

  it("leaves the keys alone when another preview is on top", () => {
    render(<ImagePreview src="/a.jpg" alt="a" isTop={() => false} />);
    key("+");
    key("r");
    expect(zoom()).toBe(1);
    expect(rotation()).toBe(0);
  });

  it("offers no edit without a place to save it", () => {
    render(<ImagePreview src="/a.jpg" alt="a" />);
    expect(screen.queryByTestId("image-edit")).toBeNull();
  });
});

describe("ImagePreview: quick edits", () => {
  beforeEach(() => vi.clearAllMocks());
  afterEach(() => vi.useRealTimers());

  it("collects the steps with a preview and the new size, undoes them, and saves them", async () => {
    const save = vi.fn(async () => true);
    const editing = vi.fn();
    render(<ImagePreview src="/photo.jpg" alt="photo" edit={{ kind: "version", save }} onEditingChange={editing} />);
    fireEvent.click(screen.getByRole("button", { name: "Quick edit" }));
    expect(editing).toHaveBeenLastCalledWith(true);
    const bar = await screen.findByRole("toolbar", { name: "Edit picture" });
    await waitFor(() => expect(screen.getByTestId("image-edit-size").textContent).toBe("4000 × 3000"));
    expect((within(bar).getByTestId("image-edit-save") as HTMLButtonElement).disabled).toBe(true);

    fireEvent.click(within(bar).getByRole("button", { name: "Rotate right (R)" }));
    fireEvent.click(within(bar).getByRole("button", { name: "Flip horizontally" }));
    fireEvent.click(within(bar).getByRole("button", { name: "Flip vertically" }));
    await waitFor(() => expect(within(zoomBox()).getByRole("img").getAttribute("src")).toBe("blob:edited"));
    expect(screen.getByTestId("image-edit-size").textContent).toBe("4000 × 3000 → 3000 × 4000");
    // Undo takes the last step back.
    fireEvent.click(within(bar).getByRole("button", { name: "Undo (Ctrl+Z)" }));

    fireEvent.click(within(bar).getByRole("button", { name: "Resize" }));
    fireEvent.click(within(screen.getByRole("menu", { name: "Resize" })).getByRole("menuitem", { name: "For mail (1600 px long side)" }));
    expect(screen.getByTestId("image-edit-size").textContent).toBe("4000 × 3000 → 1200 × 1600");
    fireEvent.click(within(bar).getByRole("button", { name: "Resize" }));
    const side = screen.getByTestId("image-resize-side") as HTMLInputElement;
    expect(side.value).toBe("1600");
    fireEvent.change(side, { target: { value: "800" } });
    fireEvent.click(within(screen.getByRole("menu", { name: "Resize" })).getByRole("button", { name: "Apply" }));
    expect(screen.getByTestId("image-edit-size").textContent).toBe("4000 × 3000 → 600 × 800");

    // Crop: the frame as it starts (10 % in from each side), applied.
    fireEvent.click(within(bar).getByRole("button", { name: "Crop" }));
    expect(screen.getByTestId("image-crop-rect")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Apply crop" }));
    expect(screen.getByTestId("image-edit-size").textContent).toBe("4000 × 3000 → 480 × 640");

    fireEvent.click(screen.getByTestId("image-edit-save"));
    await waitFor(() => expect(save).toHaveBeenCalledTimes(1));
    expect(save).toHaveBeenCalledWith([
      { op: "rotate_right" },
      { op: "flip_horizontal" },
      { op: "resize", max_side: 1600 },
      { op: "resize", max_side: 800 },
      { op: "crop", x: 0.1, y: 0.1, width: 0.8, height: 0.8 },
    ]);
    // Saved: back to the view.
    await waitFor(() => expect(screen.queryByTestId("image-edit-bar")).toBeNull());
    expect(editing).toHaveBeenLastCalledWith(false);
  });

  it("moves the crop frame by dragging it", async () => {
    const save = vi.fn(async () => true);
    render(<ImagePreview src="/photo.jpg" alt="photo" edit={{ kind: "version", save }} />);
    fireEvent.click(screen.getByRole("button", { name: "Quick edit" }));
    fireEvent.click(await screen.findByRole("button", { name: "Crop" }));
    const img = within(screen.getByTestId("image-crop-box")).getByRole("img");
    img.getBoundingClientRect = () => ({ left: 0, top: 0, width: 100, height: 100, right: 100, bottom: 100, x: 0, y: 0, toJSON: () => ({}) });
    const area = screen.getByTestId("image-crop-area");
    // A new frame drawn from (20, 30) to (60, 70), then moved 10 to the right.
    fireEvent.pointerDown(area, { pointerId: 1, clientX: 20, clientY: 30 });
    fireEvent.pointerMove(area, { pointerId: 1, clientX: 60, clientY: 70 });
    fireEvent.pointerUp(area, { pointerId: 1 });
    fireEvent.pointerDown(screen.getByTestId("image-crop-rect"), { pointerId: 2, clientX: 40, clientY: 50 });
    fireEvent.pointerMove(area, { pointerId: 2, clientX: 50, clientY: 50 });
    fireEvent.pointerUp(area, { pointerId: 2 });
    key("Enter");
    fireEvent.click(screen.getByTestId("image-edit-save"));
    await waitFor(() => expect(save).toHaveBeenCalledWith([{ op: "crop", x: 0.3, y: 0.3, width: 0.4, height: 0.4 }]));
  });

  it("starts from the view as turned, and R and Ctrl+Z edit with the keys", async () => {
    const save = vi.fn(async () => false);
    render(<ImagePreview src="/photo.jpg" alt="photo" edit={{ kind: "version", save }} />);
    key("r");
    fireEvent.click(screen.getByRole("button", { name: "Quick edit" }));
    await screen.findByTestId("image-edit-bar");
    expect(rotation()).toBe(0);
    key("R", { shiftKey: true });
    key("r");
    key("z", { ctrlKey: true });
    fireEvent.click(screen.getByTestId("image-edit-save"));
    await waitFor(() => expect(save).toHaveBeenCalledWith([{ op: "rotate_right" }, { op: "rotate_left" }]));
    // Not saved: the edit stays open with its steps.
    expect(screen.getByTestId("image-edit-bar")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(screen.queryByTestId("image-edit-bar")).toBeNull();
    expect(screen.getByRole("toolbar", { name: "Picture view" })).toBeTruthy();
  });

  it("says Save to Files for a copy", async () => {
    let finish: (v: boolean) => void = () => {};
    const save = vi.fn(() => new Promise<boolean>((r) => (finish = r)));
    render(<ImagePreview src="/photo.jpg" alt="photo" edit={{ kind: "copy", save }} />);
    expect(screen.getByRole("button", { name: "Quick edit" }).getAttribute("title")).toBe("Rotate, flip, resize, crop or draw; saved as a copy in Files");
    fireEvent.click(screen.getByRole("button", { name: "Quick edit" }));
    fireEvent.click(await screen.findByRole("button", { name: "Flip vertically" }));
    fireEvent.click(screen.getByRole("button", { name: "Save to Files…" }));
    expect(screen.getByTestId("image-edit-save").textContent).toBe("Saving…");
    await act(async () => finish(true));
    expect(screen.queryByTestId("image-edit-bar")).toBeNull();
  });
});

describe("ImagePreview: a crop at the edge", () => {
  it("never ends past the picture after rounding", async () => {
    const save = vi.fn(async () => true);
    render(<ImagePreview src="/photo.jpg" alt="photo" edit={{ kind: "version", save }} />);
    fireEvent.click(screen.getByRole("button", { name: "Quick edit" }));
    fireEvent.click(await screen.findByRole("button", { name: "Crop" }));
    const img = within(screen.getByTestId("image-crop-box")).getByRole("img");
    img.getBoundingClientRect = () => ({ left: 0, top: 0, width: 100000, height: 100000, right: 100000, bottom: 100000, x: 0, y: 0, toJSON: () => ({}) });
    const area = screen.getByTestId("image-crop-area");
    fireEvent.pointerDown(area, { pointerId: 1, clientX: 30005, clientY: 30005 });
    fireEvent.pointerMove(area, { pointerId: 1, clientX: 100000, clientY: 100000 });
    fireEvent.pointerUp(area, { pointerId: 1 });
    fireEvent.click(screen.getByRole("button", { name: "Apply crop" }));
    fireEvent.click(screen.getByTestId("image-edit-save"));
    await waitFor(() => expect(save).toHaveBeenCalled());
    const [[ops]] = save.mock.calls as unknown as [[{ x: number; width: number; y: number; height: number }[]]];
    expect(ops[0].x + ops[0].width).toBeLessThanOrEqual(1);
    expect(ops[0].y + ops[0].height).toBeLessThanOrEqual(1);
  });
});

describe("ImagePreview: drawing", () => {
  const size = { clientWidth: 800, clientHeight: 600 };
  const saved: Record<string, PropertyDescriptor | undefined> = {};
  beforeEach(() => {
    vi.clearAllMocks();
    // jsdom lays nothing out: the space to draw in is 800×600 (the picture 4000×3000 fits it).
    for (const [k, v] of Object.entries(size)) {
      saved[k] = Object.getOwnPropertyDescriptor(HTMLElement.prototype, k);
      Object.defineProperty(HTMLElement.prototype, k, { configurable: true, get: () => v });
    }
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(null);
  });
  afterEach(() => {
    for (const k of Object.keys(size)) {
      if (saved[k]) Object.defineProperty(HTMLElement.prototype, k, saved[k]);
      else delete (HTMLElement.prototype as unknown as Record<string, unknown>)[k];
    }
    vi.restoreAllMocks();
  });

  async function openDraw() {
    const save = vi.fn(async () => true);
    render(<ImagePreview src="/photo.jpg" alt="photo" edit={{ kind: "version", save }} />);
    fireEvent.click(screen.getByRole("button", { name: "Quick edit" }));
    await waitFor(() => expect((screen.getByRole("button", { name: "Draw (D)" }) as HTMLButtonElement).disabled).toBe(false));
    fireEvent.click(screen.getByRole("button", { name: "Draw (D)" }));
    const canvas = await screen.findByTestId("image-draw-canvas");
    canvas.getBoundingClientRect = () => ({ left: 0, top: 0, width: 800, height: 600, right: 800, bottom: 600, x: 0, y: 0, toJSON: () => ({}) });
    return { save, canvas };
  }
  const drag = (el: HTMLElement, from: [number, number], to: [number, number]) => {
    fireEvent.pointerDown(el, { pointerId: 1, pointerType: "mouse", button: 0, clientX: from[0], clientY: from[1] });
    fireEvent.pointerMove(el, { pointerId: 1, pointerType: "mouse", clientX: to[0], clientY: to[1] });
    fireEvent.pointerUp(el, { pointerId: 1, pointerType: "mouse" });
  };

  it("labels every tool, colour and size, and picks them with the keys", async () => {
    await openDraw();
    const tools = screen.getByRole("toolbar", { name: "Draw on the picture" });
    for (const name of ["Pen (P)", "Arrow (A)", "Circle (E)", "Rectangle (R)", "Text (T)", "Blur (pixelate) (B)", "Undo (Ctrl+Z)", "Redo (Ctrl+Shift+Z)"]) {
      expect(within(tools).getByRole("button", { name })).toBeTruthy();
    }
    expect(within(tools).getByRole("button", { name: "Pen (P)" }).getAttribute("aria-pressed")).toBe("true");
    const colours = screen.getByRole("radiogroup", { name: "Colour" });
    expect(within(colours).getAllByRole("radio").map((r) => r.getAttribute("aria-label"))).toEqual(["Red", "Yellow", "Green", "Blue", "Black", "White"]);
    expect(within(colours).getByRole("radio", { name: "Red" }).getAttribute("aria-checked")).toBe("true");
    key("a");
    expect(within(tools).getByRole("button", { name: "Arrow (A)" }).getAttribute("aria-pressed")).toBe("true");
    key("]");
    expect(screen.getByRole("radio", { name: "Thick" }).getAttribute("aria-checked")).toBe("true");
    key("[");
    key("[");
    expect(screen.getByRole("radio", { name: "Thin" }).getAttribute("aria-checked")).toBe("true");
  });

  it("draws, undoes and redoes marks, and saves them as an overlay and a pixelated box", async () => {
    const { save, canvas } = await openDraw();
    fireEvent.click(screen.getByRole("radio", { name: "Blue" }));
    key("r");
    drag(canvas, [80, 60], [400, 300]);
    // A tap with a shape tool is no mark.
    drag(canvas, [500, 500], [500, 500]);
    key("b");
    drag(canvas, [400, 300], [800, 600]);
    key("z", { ctrlKey: true });
    expect((screen.getByTestId("image-draw-redo") as HTMLButtonElement).disabled).toBe(false);
    key("z", { ctrlKey: true, shiftKey: true });
    expect((screen.getByTestId("image-draw-redo") as HTMLButtonElement).disabled).toBe(true);
    // Text: typed where pressed, kept with Enter.
    key("t");
    fireEvent.pointerDown(canvas, { pointerId: 2, pointerType: "mouse", button: 0, clientX: 40, clientY: 30 });
    const field = screen.getByTestId("image-draw-text-field");
    fireEvent.change(field, { target: { value: "Here" } });
    fireEvent.keyDown(field, { key: "Enter" });
    expect(screen.queryByTestId("image-draw-text-field")).toBeNull();
    key("Enter");
    expect(screen.queryByTestId("image-draw-bars")).toBeNull();

    fireEvent.click(screen.getByTestId("image-edit-save"));
    await waitFor(() => expect(save).toHaveBeenCalledTimes(1));
    expect(renderOverlay).toHaveBeenCalledTimes(2);
    const [[rect, w, h], [text]] = vi.mocked(renderOverlay).mock.calls;
    expect([w, h]).toEqual([4000, 3000]);
    expect(rect).toEqual([{ tool: "rect", color: "#3b82f6", size: 2, from: { x: 0.1, y: 0.1 }, to: { x: 0.5, y: 0.5 } }]);
    expect(text).toEqual([{ tool: "text", color: "#3b82f6", size: 2, at: { x: 0.05, y: 0.05 }, text: "Here" }]);
    expect(save).toHaveBeenCalledWith([
      { op: "overlay", png: "PNG" },
      { op: "pixelate", x: 0.5, y: 0.5, width: 0.5, height: 0.5 },
      { op: "overlay", png: "PNG" },
    ]);
  });

  it("Escape drops the text being typed, then leaves Draw (asking when marks would be lost), never the dialog's", async () => {
    // What the preview's dialog listens with: the document, in the capture phase.
    const dialogEscape = vi.fn();
    document.addEventListener("keydown", dialogEscape, { capture: true });
    try {
      const { canvas } = await openDraw();
      // A text field open: Escape throws away what was typed, Draw stays open.
      key("t");
      fireEvent.pointerDown(canvas, { pointerId: 2, pointerType: "mouse", button: 0, clientX: 40, clientY: 30 });
      const field = screen.getByTestId("image-draw-text-field");
      fireEvent.change(field, { target: { value: "Secret" } });
      fireEvent.keyDown(field, { key: "Escape" });
      expect(screen.queryByTestId("image-draw-text-field")).toBeNull();
      expect(screen.getByTestId("image-draw-bars")).toBeTruthy();
      expect((screen.getByTestId("image-draw-undo") as HTMLButtonElement).disabled).toBe(true);

      // A mark drawn: Escape asks; keeping it stays in Draw.
      key("r");
      drag(canvas, [80, 60], [400, 300]);
      fireEvent.keyDown(document.body, { key: "Escape" });
      expect(await screen.findByText("Discard the drawing?")).toBeTruthy();
      fireEvent.click(screen.getByRole("button", { name: "Keep drawing" }));
      await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
      expect(screen.getByTestId("image-draw-bars")).toBeTruthy();

      // Asked again and discarded: back on the edit bar with nothing to save.
      fireEvent.keyDown(document.body, { key: "Escape" });
      fireEvent.click(await screen.findByRole("button", { name: "Discard" }));
      await waitFor(() => expect(screen.queryByTestId("image-draw-bars")).toBeNull());
      await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
      expect((screen.getByTestId("image-edit-save") as HTMLButtonElement).disabled).toBe(true);
      // None of those reached the dialog.
      expect(dialogEscape.mock.calls.filter(([e]) => (e as KeyboardEvent).key === "Escape")).toHaveLength(0);
      const before = dialogEscape.mock.calls.length;

      // Draw with no marks: Escape just leaves it.
      key("d");
      await screen.findByTestId("image-draw-bars");
      fireEvent.keyDown(document.body, { key: "Escape" });
      expect(screen.queryByTestId("image-draw-bars")).toBeNull();
      expect(screen.queryByRole("alertdialog")).toBeNull();
      expect(dialogEscape.mock.calls.length).toBe(before);

      // Not drawing: Escape is the dialog's again.
      fireEvent.keyDown(document.body, { key: "Escape" });
      expect(dialogEscape.mock.calls.length).toBe(before + 1);
    } finally {
      document.removeEventListener("keydown", dialogEscape, { capture: true });
    }
  });

  it("reopens the last drawing's marks, and Cancel puts it back as it was", async () => {
    const { canvas } = await openDraw();
    drag(canvas, [80, 60], [400, 300]);
    fireEvent.click(screen.getByTestId("image-draw-done"));
    // Undo of the edit takes the whole drawing back; here it is drawn again instead.
    key("d");
    expect((await screen.findByTestId("image-draw-undo") as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(screen.getByTestId("image-draw-undo"));
    fireEvent.click(screen.getByTestId("image-draw-cancel"));
    expect((screen.getByTestId("image-edit-save") as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(screen.getByRole("button", { name: "Undo (Ctrl+Z)" }));
    expect((screen.getByTestId("image-edit-save") as HTMLButtonElement).disabled).toBe(true);
  });
});

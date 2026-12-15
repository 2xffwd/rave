import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { attachImageMenu, LONG_PRESS_MS, type OpenImageMenu } from "../mailImageMenu";

const KEY = "0123456789abcdef0123456789abcdef";
const INLINE = `${window.location.origin}/api/inline/${KEY}/2/logo.png`;

/** A mail's document (as the iframe's) with the given body. */
function mail(html: string): Document {
  const doc = document.implementation.createHTMLDocument("mail");
  doc.body.innerHTML = html;
  return doc;
}

/** A picture loaded at `w`×`h` (jsdom loads none). */
function loaded(img: HTMLImageElement, w = 200, h = 100) {
  Object.defineProperty(img, "complete", { value: true, configurable: true });
  Object.defineProperty(img, "naturalWidth", { value: w, configurable: true });
  Object.defineProperty(img, "naturalHeight", { value: h, configurable: true });
  img.dispatchEvent(new Event("load"));
}

function touch(target: Element, type: string, points: { x: number; y: number }[]) {
  const e = new Event(type, { bubbles: true, cancelable: true });
  Object.defineProperty(e, "touches", { value: points.map((p) => ({ clientX: p.x, clientY: p.y })) });
  target.dispatchEvent(e);
  return e;
}

let detach: (() => void) | null = null;
afterEach(() => {
  detach?.();
  detach = null;
  vi.useRealTimers();
});

describe("the picture menu of a mail's iframe", () => {
  let open: ReturnType<typeof vi.fn<OpenImageMenu>>;
  beforeEach(() => {
    open = vi.fn<OpenImageMenu>();
  });

  it("opens on a right-click on a picture this page can save, at the pointer, instead of the browser's menu", () => {
    const doc = mail(`<p>Hi</p><img src="${INLINE}" alt="Logo"><img src="https://cdn.example.org/remote.png">`);
    detach = attachImageMenu(doc, open);
    const [inline, remote] = Array.from(doc.querySelectorAll("img"));

    const e = new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 40, clientY: 70 });
    inline.dispatchEvent(e);
    expect(e.defaultPrevented).toBe(true);
    expect(open).toHaveBeenCalledWith(expect.objectContaining({ kind: "inline", part: "2", name: "logo.png" }), { x: 40, y: 70 }, inline);

    // Another site's picture (no image proxy): the browser's own menu, which can save it.
    const r = new MouseEvent("contextmenu", { bubbles: true, cancelable: true, clientX: 1, clientY: 1 });
    remote.dispatchEvent(r);
    expect(r.defaultPrevented).toBe(false);
    // Text: the browser's menu too.
    const t = new MouseEvent("contextmenu", { bubbles: true, cancelable: true });
    doc.querySelector("p")!.dispatchEvent(t);
    expect(t.defaultPrevented).toBe(false);
    expect(open).toHaveBeenCalledTimes(1);
  });

  it("opens for a linked picture (the link's only content)", () => {
    const doc = mail(`<a href="https://example.com"><img src="${INLINE}"></a><a href="https://example.com">Read more <img src="${INLINE}"></a>`);
    detach = attachImageMenu(doc, open);
    const [only, withText] = Array.from(doc.querySelectorAll("a"));
    only.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
    expect(open).toHaveBeenCalledTimes(1);
    withText.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
    expect(open).toHaveBeenCalledTimes(1);
  });

  it("gives larger pictures a tab stop, and opens from the keyboard (Shift+F10, the menu key) by the picture", () => {
    const doc = mail(`<img id="big" src="${INLINE}"><img id="icon" src="${INLINE}"><a href="https://example.com"><img id="linked" src="${INLINE}"></a>`);
    detach = attachImageMenu(doc, open);
    const big = doc.getElementById("big") as HTMLImageElement;
    const icon = doc.getElementById("icon") as HTMLImageElement;
    const linked = doc.getElementById("linked") as HTMLImageElement;
    loaded(big);
    loaded(icon, 16, 16);
    loaded(linked);
    expect(big.tabIndex).toBe(0);
    expect(big.getAttribute("aria-haspopup")).toBe("menu");
    expect(icon.hasAttribute("tabindex")).toBe(false);
    // The link is the tab stop there.
    expect(linked.hasAttribute("tabindex")).toBe(false);

    big.getBoundingClientRect = () => ({ left: 10, top: 20, width: 200, height: 100, right: 210, bottom: 120, x: 10, y: 20, toJSON: () => ({}) });
    Object.defineProperty(doc, "activeElement", { value: big, configurable: true });
    const k = new KeyboardEvent("keydown", { key: "F10", shiftKey: true, bubbles: true, cancelable: true });
    doc.dispatchEvent(k);
    expect(k.defaultPrevented).toBe(true);
    expect(open).toHaveBeenLastCalledWith(expect.objectContaining({ kind: "inline" }), { x: 26, y: 36 }, big);

    // The menu key on the same picture again soon after: once (the browser's contextmenu follows it).
    doc.dispatchEvent(new KeyboardEvent("keydown", { key: "ContextMenu", bubbles: true, cancelable: true }));
    big.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true }));
    expect(open).toHaveBeenCalledTimes(1);

    // Not on a picture: nothing.
    Object.defineProperty(doc, "activeElement", { value: doc.body, configurable: true });
    const other = new KeyboardEvent("keydown", { key: "ContextMenu", bubbles: true, cancelable: true });
    doc.dispatchEvent(other);
    expect(other.defaultPrevented).toBe(false);
  });

  it("opens on a long press on a touch screen, and the tap it ends in opens nothing else", () => {
    vi.useFakeTimers();
    const doc = mail(`<img src="${INLINE}">`);
    const clicked = vi.fn();
    doc.body.addEventListener("click", clicked);
    detach = attachImageMenu(doc, open);
    const img = doc.querySelector("img")!;

    touch(img, "touchstart", [{ x: 50, y: 60 }]);
    vi.advanceTimersByTime(LONG_PRESS_MS - 1);
    expect(open).not.toHaveBeenCalled();
    vi.advanceTimersByTime(1);
    expect(open).toHaveBeenCalledWith(expect.objectContaining({ kind: "inline" }), { x: 50, y: 60 }, img);
    touch(img, "touchend", []);
    const tap = new MouseEvent("click", { bubbles: true, cancelable: true });
    img.dispatchEvent(tap);
    expect(tap.defaultPrevented).toBe(true);
    expect(clicked).not.toHaveBeenCalled();

    // A plain tap later still opens the picture as before.
    touch(img, "touchstart", [{ x: 50, y: 60 }]);
    touch(img, "touchend", []);
    img.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    expect(clicked).toHaveBeenCalledTimes(1);
  });

  it("is no long press when the finger moves (a scroll) or a second one joins (a pinch)", () => {
    vi.useFakeTimers();
    const doc = mail(`<img src="${INLINE}">`);
    detach = attachImageMenu(doc, open);
    const img = doc.querySelector("img")!;
    touch(img, "touchstart", [{ x: 50, y: 60 }]);
    touch(img, "touchmove", [{ x: 50, y: 90 }]);
    vi.advanceTimersByTime(LONG_PRESS_MS * 2);
    touch(img, "touchstart", [{ x: 50, y: 60 }, { x: 90, y: 90 }]);
    vi.advanceTimersByTime(LONG_PRESS_MS * 2);
    expect(open).not.toHaveBeenCalled();
  });

  it("stops listening when detached", () => {
    const doc = mail(`<img src="${INLINE}">`);
    attachImageMenu(doc, open)();
    const e = new MouseEvent("contextmenu", { bubbles: true, cancelable: true });
    doc.querySelector("img")!.dispatchEvent(e);
    expect(e.defaultPrevented).toBe(false);
    expect(open).not.toHaveBeenCalled();
  });
});

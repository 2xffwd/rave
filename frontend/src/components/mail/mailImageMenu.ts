/**
 * The picture menu of an HTML mail (Save to Files, Save as, Copy image, Open
 * in preview), opened from the mail's iframe: a right-click on a picture, a
 * long press on a phone, or Shift+F10 / the context-menu key on a picture
 * that has the focus. Like mailZoomFrame, this listens to the mail's
 * document from Rave's own page (the iframe has `allow-same-origin` but no
 * `allow-scripts`); nothing runs inside the mail and the sandbox and CSP stay
 * as they are. The menu itself is drawn by the page (`open`).
 */
import { bodyImageOf, type BodyImage } from "@/lib/bodyImage";

/** A long press opens the menu after this long without moving. */
export const LONG_PRESS_MS = 500;
/** A touch that moves farther than this is a scroll or a pinch, not a long press. */
const LONG_PRESS_MOVE_PX = 10;
/** Pictures smaller than this (icons, spacers) get no tab stop. */
const MIN_FOCUSABLE = 48;

/** Where the menu opens, in the iframe's viewport (the page adds the iframe's place). */
export interface MenuPoint {
  x: number;
  y: number;
}

export type OpenImageMenu = (image: BodyImage, at: MenuPoint, img: HTMLImageElement) => void;

/** The picture an event is about: an `<img>`, or a link whose only content is one. */
function pictureOf(target: EventTarget | null): HTMLImageElement | null {
  const el = target as Element | null;
  if (!el || typeof el.closest !== "function") return null;
  if (el.tagName === "IMG") return el as HTMLImageElement;
  if (el.tagName === "A" && !el.textContent?.trim()) {
    const imgs = el.querySelectorAll("img");
    if (imgs.length === 1) return imgs[0];
  }
  return null;
}

function imageOf(img: HTMLImageElement): BodyImage | null {
  const src = img.currentSrc || img.getAttribute("src") || "";
  return src ? bodyImageOf(src) : null;
}

/** A tab stop on a picture shown large enough to be one (not one in a link: the link has it). */
function makeFocusable(img: HTMLImageElement): void {
  if (img.closest("a") || img.hasAttribute("tabindex")) return;
  if (!img.complete || img.naturalWidth < MIN_FOCUSABLE || img.naturalHeight < MIN_FOCUSABLE) return;
  if (!imageOf(img)) return;
  img.tabIndex = 0;
  img.setAttribute("aria-haspopup", "menu");
}

/**
 * Listen to the mail's document `doc` for the picture menu; `open` draws it.
 * Returns the function that stops listening.
 */
export function attachImageMenu(doc: Document, open: OpenImageMenu): () => void {
  const off: (() => void)[] = [];
  const listen = <K extends keyof DocumentEventMap>(type: K, fn: (e: DocumentEventMap[K]) => void, opts?: AddEventListenerOptions) => {
    doc.addEventListener(type, fn as EventListener, opts);
    off.push(() => doc.removeEventListener(type, fn as EventListener, opts));
  };
  // A long press and the browser's own contextmenu (Android sends one after
  // a long press too) open the menu once.
  let lastOpen = { img: null as HTMLImageElement | null, at: 0 };
  const show = (img: HTMLImageElement, at: MenuPoint): boolean => {
    const image = imageOf(img);
    if (!image) return false;
    const now = Date.now();
    if (lastOpen.img === img && now - lastOpen.at < 800) return true;
    lastOpen = { img, at: now };
    open(image, at, img);
    return true;
  };
  const besideOf = (el: Element): MenuPoint => {
    const r = el.getBoundingClientRect();
    return { x: r.left + Math.min(16, r.width / 2), y: r.top + Math.min(16, r.height / 2) };
  };

  listen("contextmenu", (e) => {
    const img = pictureOf(e.target);
    if (!img) return;
    // From the keyboard a browser may give no position: by the picture then.
    const at = e.clientX === 0 && e.clientY === 0 ? besideOf(img) : { x: e.clientX, y: e.clientY };
    if (show(img, at)) e.preventDefault();
  });

  listen("keydown", (e) => {
    if (e.key !== "ContextMenu" && !(e.shiftKey && e.key === "F10")) return;
    const img = pictureOf(doc.activeElement);
    if (img && show(img, besideOf(img))) e.preventDefault();
  });

  // A long press on a touch screen (iOS sends no contextmenu; its own
  // callout is off for pictures in the mail's style).
  let press: { img: HTMLImageElement; x: number; y: number; timer: ReturnType<typeof setTimeout> } | null = null;
  let pressed = false;
  const cancel = () => {
    if (press) clearTimeout(press.timer);
    press = null;
  };
  listen(
    "touchstart",
    (e) => {
      cancel();
      pressed = false;
      if (e.touches.length !== 1) return;
      const img = pictureOf(e.target);
      if (!img || !imageOf(img)) return;
      const t = e.touches[0];
      const at = { x: t.clientX, y: t.clientY };
      press = {
        img,
        ...at,
        timer: setTimeout(() => {
          press = null;
          pressed = show(img, at);
        }, LONG_PRESS_MS),
      };
    },
    { passive: true },
  );
  listen(
    "touchmove",
    (e) => {
      const t = e.touches[0];
      if (!press || !t || e.touches.length !== 1 || Math.hypot(t.clientX - press.x, t.clientY - press.y) > LONG_PRESS_MOVE_PX) cancel();
    },
    { passive: true },
  );
  listen("touchend", cancel, { passive: true });
  listen("touchcancel", cancel, { passive: true });
  // The tap a long press ends in opens nothing else (the picture, a link).
  listen(
    "click",
    (e) => {
      if (!pressed) return;
      pressed = false;
      e.preventDefault();
      e.stopPropagation();
    },
    { capture: true },
  );

  // Tab stops on the pictures, as they load.
  doc.querySelectorAll("img").forEach(makeFocusable);
  listen(
    "load",
    (e) => {
      if ((e.target as Element | null)?.tagName === "IMG") makeFocusable(e.target as HTMLImageElement);
    },
    { capture: true },
  );

  return () => {
    cancel();
    off.forEach((f) => f());
  };
}

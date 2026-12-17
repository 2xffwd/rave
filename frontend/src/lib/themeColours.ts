/**
 * "Theme colours": the plain text and background colours of a code editor's
 * or a dark page's theme (Monokai's #f8f8f2, VS Code's #d4d4d4 on #1e1e1e,
 * Dracula's #282a36 ...), copied along when code is pasted from an IDE or a
 * web page. They mean nothing in a note and make its text unreadable in the
 * other light or dark mode, so they are dropped from pasted text (and from
 * imports and imported notes on the server, backend/src/notebook/sanitize.rs,
 * with the same rule).
 *
 * The rule: a colour with (almost) no hue, i.e. a grey, that is also very
 * light or very dark. Real colours (red, yellow, a blue highlight) and mid
 * greys are kept.
 */

/** Chroma (max - min of r, g, b, 0..1) at or below which a colour counts as grey. */
export const THEME_MAX_CHROMA = 0.085;
/** Lightness ((max + min) / 2, 0..1) from which a grey counts as very light. */
export const THEME_MIN_LIGHT = 0.65;
/** Lightness up to which a grey counts as very dark. */
export const THEME_MAX_DARK = 0.25;

/** Grey colour names (the others are kept as real colours). */
const GREY_NAMES: Record<string, string> = {
  white: "#ffffff",
  black: "#000000",
  snow: "#fffafa",
  ghostwhite: "#f8f8ff",
  whitesmoke: "#f5f5f5",
  gainsboro: "#dcdcdc",
  lightgray: "#d3d3d3",
  lightgrey: "#d3d3d3",
  silver: "#c0c0c0",
  darkgray: "#a9a9a9",
  darkgrey: "#a9a9a9",
  gray: "#808080",
  grey: "#808080",
  dimgray: "#696969",
  dimgrey: "#696969",
  ivory: "#fffff0",
  floralwhite: "#fffaf0",
  mintcream: "#f5fffa",
  azure: "#f0ffff",
  aliceblue: "#f0f8ff",
  seashell: "#fff5ee",
  linen: "#faf0e6",
};

/** A CSS colour as r, g, b (0..255) and alpha (0..1), or null when it is no colour we read. */
export function parseColour(value: string): { r: number; g: number; b: number; a: number } | null {
  let v = value.trim().toLowerCase();
  if (!v) return null;
  if (v === "transparent") return { r: 0, g: 0, b: 0, a: 0 };
  if (GREY_NAMES[v]) v = GREY_NAMES[v];
  const hex = /^#([0-9a-f]{3,8})$/.exec(v)?.[1];
  if (hex) {
    if (hex.length === 3 || hex.length === 4) {
      const [r, g, b, a] = [...hex].map((c) => parseInt(c + c, 16));
      return { r, g, b, a: hex.length === 4 ? a / 255 : 1 };
    }
    if (hex.length === 6 || hex.length === 8) {
      const n = (i: number) => parseInt(hex.slice(i, i + 2), 16);
      return { r: n(0), g: n(2), b: n(4), a: hex.length === 8 ? n(6) / 255 : 1 };
    }
    return null;
  }
  const fn = /^(rgba?|hsla?)\(([^)]*)\)$/.exec(v);
  if (!fn) return null;
  const parts = fn[2].split(/[\s,/]+/).filter(Boolean);
  if (parts.length < 3) return null;
  const num = (s: string, scale: number) => (s.endsWith("%") ? (parseFloat(s) / 100) * scale : parseFloat(s));
  const alpha = parts[3] !== undefined ? num(parts[3], 1) : 1;
  if (fn[1].startsWith("rgb")) {
    const [r, g, b] = parts.slice(0, 3).map((p) => num(p, 255));
    if ([r, g, b, alpha].some((x) => Number.isNaN(x))) return null;
    return { r, g, b, a: alpha };
  }
  const h = parseFloat(parts[0]);
  const s = num(parts[1], 1);
  const l = num(parts[2], 1);
  if ([h, s, l, alpha].some((x) => Number.isNaN(x))) return null;
  // HSL to RGB.
  const c = (1 - Math.abs(2 * l - 1)) * s;
  const x = c * (1 - Math.abs((((h / 60) % 2) + 2) % 2 - 1));
  const m = l - c / 2;
  const seg = Math.floor((((h % 360) + 360) % 360) / 60);
  const [r1, g1, b1] = [[c, x, 0], [x, c, 0], [0, c, x], [0, x, c], [x, 0, c], [c, 0, x]][seg] ?? [0, 0, 0];
  return { r: (r1 + m) * 255, g: (g1 + m) * 255, b: (b1 + m) * 255, a: alpha };
}

/** Whether a colour is a theme's plain text or background colour (see the module). */
export function isThemeColour(value: string): boolean {
  const c = parseColour(value);
  if (!c) return false;
  if (c.a === 0) return true;
  const max = Math.max(c.r, c.g, c.b) / 255;
  const min = Math.min(c.r, c.g, c.b) / 255;
  const light = (max + min) / 2;
  return max - min <= THEME_MAX_CHROMA && (light >= THEME_MIN_LIGHT || light <= THEME_MAX_DARK);
}

/** A `style` without theme colours (`color`, `background-color`, `background`); other declarations stay. */
export function stripThemeColoursFromStyle(style: string): string {
  return style
    .split(";")
    .map((d) => d.trim())
    .filter((d) => {
      if (!d) return false;
      const at = d.indexOf(":");
      if (at < 0) return true;
      const prop = d.slice(0, at).trim().toLowerCase();
      if (prop !== "color" && prop !== "background-color" && prop !== "background") return true;
      return !isThemeColour(d.slice(at + 1).replace(/!important/i, ""));
    })
    .join("; ");
}

/**
 * Pasted HTML without theme colours: every `style` loses them (and goes when
 * nothing is left), and so does a `<font color>`.
 */
export function stripThemeColoursFromHtml(html: string): string {
  if (!/style|color/i.test(html)) return html;
  const doc = new DOMParser().parseFromString(html, "text/html");
  for (const el of doc.body.querySelectorAll<HTMLElement>("[style]")) {
    const kept = stripThemeColoursFromStyle(el.getAttribute("style") ?? "");
    if (kept) el.setAttribute("style", kept);
    else el.removeAttribute("style");
  }
  for (const el of doc.body.querySelectorAll("font[color]")) {
    if (isThemeColour(el.getAttribute("color") ?? "")) el.removeAttribute("color");
  }
  return doc.body.innerHTML;
}

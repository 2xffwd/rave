/**
 * Mermaid diagrams in notes, drawn read-only. Mermaid is large, so it is
 * loaded the first time a note has a diagram (its own chunk), never before.
 *
 * Strict security (no click handlers or scripts in a diagram), labels as SVG
 * text rather than HTML, and the SVG made safe once more before it is shown.
 * A diagram may come from a mail, an import or an agent, so it must not load
 * anything from elsewhere either (a tracking pixel, a stylesheet) or navigate
 * the app: such sources are refused, and the SVG is cleaned of what remains.
 */
import DOMPurify, { type DOMPurify as Purifier } from "dompurify";

type Mermaid = (typeof import("mermaid"))["default"];

let loading: Promise<Mermaid> | null = null;

function loadMermaid(): Promise<Mermaid> {
  loading ??= import("mermaid").then((m) => m.default);
  // A failed load (offline) may be tried again on the next diagram.
  loading.catch(() => {
    loading = null;
  });
  return loading;
}

let counter = 0;

/** Whether the app is in dark mode now (the `dark` class on <html>). */
export const isDarkNow = () => typeof document !== "undefined" && document.documentElement.classList.contains("dark");

/**
 * Calls `onChange` when the app switches between light and dark: a diagram is
 * drawn in the theme's colours and must be drawn again. Returns the unsubscribe.
 */
export function onThemeChange(onChange: () => void): () => void {
  if (typeof document === "undefined" || typeof MutationObserver === "undefined") return () => {};
  let dark = isDarkNow();
  const observer = new MutationObserver(() => {
    if (isDarkNow() === dark) return;
    dark = isDarkNow();
    onChange();
  });
  observer.observe(document.documentElement, { attributes: true, attributeFilter: ["class"] });
  return () => observer.disconnect();
}

/**
 * Whether a source asks Mermaid for something outside the note: an image node
 * (`A@{ img: "https://…" }`, which Mermaid even fetches before the SVG is
 * cleaned) or a `url(…)` in its configuration (`themeCSS`, theme variables) in
 * an init directive or the front matter. Such a diagram is not drawn.
 */
export function mermaidLoadsRemote(source: string): boolean {
  // Shape data (`@{ … }`, also over several lines) with an image.
  if (/@\{(?:[^}]*?[,\n])?\s*["']?img["']?\s*:/i.test(source)) return true;
  const config: string[] = [];
  for (const m of source.matchAll(/%%\{[\s\S]*?\}%%/g)) config.push(m[0]);
  const front = /^\s*---\r?\n([\s\S]*?)\r?\n\s*---/.exec(source);
  if (front) config.push(front[1]);
  return config.some((c) => /url\s*\(|@import|image-set\s*\(/i.test(plainCss(c)));
}

/**
 * CSS with its escapes undone (`u\72l(` is `url(`), and any other backslash
 * dropped, so a check for `url(` sees what the browser will see.
 */
function plainCss(css: string): string {
  return css
    .replace(/\\+([0-9a-f]{1,6})\s?/gi, (_, hex: string) => {
      const code = parseInt(hex, 16);
      return code > 0 && code <= 0x10ffff ? String.fromCodePoint(code) : "\ufffd";
    })
    .replace(/\\/g, "");
}

/**
 * CSS with nothing that loads from elsewhere: `url(…)` other than a reference
 * inside the SVG (`url(#arrow)`), `@import` and `image-set(…)` are taken out.
 * Escapes are undone first so an escaped `url` cannot slip through.
 */
export function localCss(css: string): string {
  return plainCss(css)
    .replace(/@import[^;]*;?/gi, "")
    .replace(/url\s*\(\s*(?!['"]?#)[^)]*\)/gi, "none")
    .replace(/(?:-webkit-)?image-set\s*\((?:[^()]|\([^()]*\))*\)/gi, "none");
}

let purifier: Purifier | null = null;

/**
 * A DOMPurify of our own for diagrams: hooks are per instance, and the ones
 * here must not apply to mail or notes.
 */
function diagramPurifier(): Purifier {
  if (purifier) return purifier;
  const p = DOMPurify(window);
  p.addHook("uponSanitizeElement", (node, data) => {
    // A <style> is read here, before its text is checked as markup.
    if (data.tagName === "style" && node.textContent) node.textContent = localCss(node.textContent);
  });
  p.addHook("afterSanitizeAttributes", (node) => {
    const el = node as Element;
    const name = el.nodeName.toLowerCase();
    const href = el.getAttribute("href") ?? el.getAttribute("xlink:href");
    if (name === "a") {
      // A link would open in the Rave tab; a diagram shows no links.
      el.removeAttribute("href");
      el.removeAttribute("xlink:href");
      el.removeAttribute("target");
    } else if (href !== null) {
      const inline = href.trim().toLowerCase().startsWith("data:");
      if ((name === "image" || name === "feimage") && !inline) {
        el.remove();
        return;
      }
      if (!href.trim().startsWith("#") && !inline) {
        el.removeAttribute("href");
        el.removeAttribute("xlink:href");
      }
    }
    for (const attr of Array.from(el.attributes ?? [])) {
      if (attr.name === "style") el.setAttribute("style", localCss(attr.value));
      // A paint or filter from another document (`fill="url(https://…)"`).
      else if (/url\s*\(\s*(?!['"]?#)/i.test(plainCss(attr.value))) el.removeAttribute(attr.name);
    }
  });
  purifier = p;
  return p;
}

/** Mermaid's SVG made safe to show: no scripts, nothing loaded from elsewhere, no links. */
export function sanitizeDiagram(svg: string): string {
  return diagramPurifier().sanitize(svg, { USE_PROFILES: { svg: true, svgFilters: true } });
}

/** A diagram's source as safe SVG markup; throws when Mermaid cannot read it. */
export async function renderMermaid(source: string, dark: boolean): Promise<string> {
  // Refused before Mermaid sees it: it fetches an image node while drawing.
  if (mermaidLoadsRemote(source)) throw new Error("diagram loads remote content");
  const mermaid = await loadMermaid();
  mermaid.initialize({
    startOnLoad: false,
    securityLevel: "strict",
    theme: dark ? "dark" : "default",
    htmlLabels: false,
    flowchart: { htmlLabels: false },
  });
  // Mermaid draws its own "Syntax error" picture into the page for a source
  // it cannot read and leaves it there; parsing first throws without drawing.
  await mermaid.parse(source);
  const id = `note-mermaid-${++counter}`;
  try {
    const { svg } = await mermaid.render(id, source);
    return sanitizeDiagram(svg);
  } finally {
    // What a failed render still left in the page (its work area and error SVG).
    for (const leftover of [`d${id}`, id, `i${id}`]) {
      const el = document.getElementById(leftover);
      if (el && !el.closest(".ProseMirror, .note-mermaid")) el.remove();
    }
  }
}

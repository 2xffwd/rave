/**
 * Mermaid diagrams in notes, drawn read-only. Mermaid is large, so it is
 * loaded the first time a note has a diagram (its own chunk), never before.
 *
 * Strict security (no click handlers or scripts in a diagram), labels as SVG
 * text rather than HTML, and the SVG made safe once more before it is shown.
 */
import DOMPurify from "dompurify";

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

/** A diagram's source as safe SVG markup; throws when Mermaid cannot read it. */
export async function renderMermaid(source: string, dark: boolean): Promise<string> {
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
    return DOMPurify.sanitize(svg, { USE_PROFILES: { svg: true, svgFilters: true } });
  } finally {
    // What a failed render still left in the page (its work area and error SVG).
    for (const leftover of [`d${id}`, id, `i${id}`]) {
      const el = document.getElementById(leftover);
      if (el && !el.closest(".ProseMirror, .note-mermaid")) el.remove();
    }
  }
}

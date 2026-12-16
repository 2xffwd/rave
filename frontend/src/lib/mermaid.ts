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
  const { svg } = await mermaid.render(`note-mermaid-${++counter}`, source);
  return DOMPurify.sanitize(svg, { USE_PROFILES: { svg: true, svgFilters: true } });
}

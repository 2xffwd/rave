"use client";

import { useEffect, useMemo, useState, type MouseEvent } from "react";
import { Loader2 } from "lucide-react";
import { noteBlocks } from "@/lib/notebook";
import { renderMermaid } from "@/lib/mermaid";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";

const isDark = () => typeof document !== "undefined" && document.documentElement.classList.contains("dark");

/** A ```mermaid block drawn as its diagram (read-only); its source while it loads, or when it cannot be read. */
export function MermaidBlock({ source }: { source: string }) {
  const t = useTranslations("notes");
  const [state, setState] = useState<{ source: string; svg?: string; error?: boolean } | null>(null);

  useEffect(() => {
    let live = true;
    renderMermaid(source, isDark()).then(
      (svg) => live && setState({ source, svg }),
      () => live && setState({ source, error: true }),
    );
    return () => {
      live = false;
    };
  }, [source]);

  const done = state?.source === source ? state : null;
  // One object per drawing: React 19 writes the HTML again for a new object, dropping a selection in it.
  const svg = done?.svg;
  const inner = useMemo(() => (svg ? { __html: svg } : null), [svg]);
  if (inner) {
    return (
      <figure
        className="overflow-x-auto rounded-md border border-border bg-background p-2"
        role="img"
        aria-label={t("diagram")}
        data-testid="note-mermaid"
        dangerouslySetInnerHTML={inner}
      />
    );
  }
  return (
    <figure className="rounded-md border border-border" data-testid="note-mermaid-source">
      <figcaption className="flex items-center gap-1.5 border-b border-border px-2 py-1 text-xs text-muted-foreground">
        {done?.error ? t("diagramFailed") : (
          <>
            <Loader2 className="size-3 animate-spin" aria-hidden />
            {t("diagramLoading")}
          </>
        )}
      </figcaption>
      <pre className="m-0 overflow-x-auto rounded-none p-2 text-xs">
        <code>{source}</code>
      </pre>
    </figure>
  );
}

/**
 * A note's text as shown (not edited): its Markdown as safe HTML, Mermaid
 * blocks as diagrams; a link to another note opens it here.
 */
export function NoteBody({ markdown, onOpenNote, className }: { markdown: string; onOpenNote: (id: string) => void; className?: string }) {
  // The HTML objects are made once per text: React 19 writes the HTML again for a new object, which
  // would drop a selection in the note on any re-render.
  const blocks = useMemo(() => noteBlocks(markdown).map((b) => (b.kind === "html" ? { ...b, inner: { __html: b.html } } : b)), [markdown]);
  const onClick = (e: MouseEvent) => {
    const a = (e.target as HTMLElement).closest("a[data-note-link]");
    if (!a) return;
    e.preventDefault();
    onOpenNote(a.getAttribute("data-note-link")!);
  };
  return (
    <div className={cn("note-body text-sm", className)} onClick={onClick} data-testid="note-body">
      {blocks.map((b, i) =>
        b.kind === "html" ? <div key={i} dangerouslySetInnerHTML={b.inner} /> : <MermaidBlock key={i} source={b.source} />,
      )}
    </div>
  );
}

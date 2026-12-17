"use client";

import { useEffect, useMemo, useState, useSyncExternalStore, type MouseEvent } from "react";
import { Loader2 } from "lucide-react";
import { toast } from "sonner";
import { findWikiLinkNote } from "@/hooks/useNotebook";
import { errorMessage } from "@/lib/apiErrors";
import { attachmentIdOfUrl, noteBlocks } from "@/lib/notebook";
import { openMailLink } from "@/lib/notesCapture";
import { isDarkNow, onThemeChange, renderMermaid } from "@/lib/mermaid";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { openHowFromEvent, type OpenHow } from "./noteOpen";
import type { NoteFileTarget } from "./NoteFiles";


/** A ```mermaid block drawn as its diagram (read-only); its source while it loads, or when it cannot be read. */
export function MermaidBlock({ source }: { source: string }) {
  const t = useTranslations("notes");
  const [state, setState] = useState<{ source: string; svg?: string; error?: boolean } | null>(null);
  // Drawn in the theme's colours: drawn again when the app switches light/dark.
  const dark = useSyncExternalStore(onThemeChange, isDarkNow, () => false);

  useEffect(() => {
    let live = true;
    renderMermaid(source, dark).then(
      (svg) => live && setState({ source, svg }),
      () => live && setState({ source, error: true }),
    );
    return () => {
      live = false;
    };
  }, [source, dark]);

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
 * blocks as diagrams; a link to another note opens it here. With
 * `onOpenFile`, a link to an attachment or to a file of My files opens in
 * the app's viewer (without it an attachment opens in a new browser tab).
 */
export function NoteBody({
  markdown,
  onOpenNote,
  onOpenFile,
  className,
}: {
  markdown: string;
  onOpenNote: (id: string, how?: OpenHow) => void;
  onOpenFile?: (target: NoteFileTarget) => void;
  className?: string;
}) {
  // The HTML objects are made once per text: React 19 writes the HTML again for a new object, which
  // would drop a selection in the note on any re-render.
  const blocks = useMemo(() => noteBlocks(markdown).map((b) => (b.kind === "html" ? { ...b, inner: { __html: b.html } } : b)), [markdown]);
  const t = useTranslations("notes");
  // A click opens the note here; Ctrl/⌘+click or a middle click in a new tab.
  const onClick = (e: MouseEvent) => {
    // A mail a note links to (`mid:`): opened in Mail, wherever it is now.
    const mail = (e.target as HTMLElement).closest("a[data-mail-link]");
    if (mail) {
      e.preventDefault();
      void openMailLink(mail.getAttribute("data-mail-link") ?? "");
      return;
    }
    const link = (e.target as HTMLElement).closest("a");
    const file = link?.getAttribute("data-file-link");
    const attachment = attachmentIdOfUrl(link?.getAttribute("href"));
    if (file) {
      e.preventDefault();
      onOpenFile?.({ file: Number(file) });
      return;
    }
    // An attachment: a plain click in the viewer; Ctrl+click or a middle click as the browser does (a new tab).
    if (attachment) {
      if (onOpenFile && e.button === 0 && !e.ctrlKey && !e.metaKey && !e.shiftKey) {
        e.preventDefault();
        onOpenFile({ attachment });
      }
      return;
    }
    const a = (e.target as HTMLElement).closest("a[data-note-link], a[data-note-ref]");
    if (!a) return;
    e.preventDefault();
    const how = openHowFromEvent(e);
    const id = a.getAttribute("data-note-link");
    if (id) {
      onOpenNote(id, how);
      return;
    }
    // [[Title]]: the note of that title, found when clicked.
    const name = a.getAttribute("data-note-ref") ?? "";
    findWikiLinkNote(name).then(
      (found) => (found ? onOpenNote(found, how) : toast.info(t("linkNotFound", { title: name }))),
      (err) => toast.error(errorMessage(err)),
    );
  };
  return (
    <div className={cn("note-body text-sm", className)} onClick={onClick}
      onMouseDown={(e) => {
        if (e.button === 1 && (e.target as HTMLElement).closest("a[data-note-link], a[data-note-ref]")) e.preventDefault();
      }}
      onAuxClick={(e) => e.button === 1 && onClick(e)}
      data-testid="note-body"
    >
      {blocks.map((b, i) =>
        b.kind === "html" ? <div key={i} dangerouslySetInnerHTML={b.inner} /> : <MermaidBlock key={i} source={b.source} />,
      )}
    </div>
  );
}

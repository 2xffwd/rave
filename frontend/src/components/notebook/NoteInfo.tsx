"use client";

import { useEffect, useRef, useState, type ReactNode } from "react";
import { toast } from "sonner";
import { ArrowLeft, Copy, Download, Eye, History, Link2, Loader2, MapPin, Paperclip, Pin, PinOff, RotateCcw, TableOfContents, Trash2, Upload, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { confirmDialog } from "@/components/ui/AlertDialog";
import { fileDate, fileSize } from "@/components/files/parts";
import {
  useDeleteAttachment,
  useNote,
  useNoteBacklinks,
  useNoteRevision,
  useNoteRevisions,
  usePinRevision,
  useRestoreRevision,
  useUploadAttachment,
} from "@/hooks/useNotebook";
import { attachmentUrl } from "@/lib/notebook";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { NoteRevisionEntry } from "@/types/generated/NoteRevisionEntry";
import { NoteBody } from "./NoteBody";
import { useNoteOutline } from "./noteOutline";

function Section({ icon, title, children, aside, name }: { icon: ReactNode; title: string; children: ReactNode; aside?: ReactNode; name?: string }) {
  return (
    <section className="scroll-mt-2 border-b border-border px-4 py-3" data-section={name}>
      <h3 className="mb-2 flex items-center gap-2 text-xs font-semibold uppercase tracking-wide text-muted-foreground">
        {icon}
        <span className="flex-1">{title}</span>
        {aside}
      </h3>
      {children}
    </section>
  );
}

/**
 * Around the open note: its outline (when it has headings), its places,
 * attachments (upload, download, delete), the notes linking to it, and its
 * revisions (look, restore, pin).
 */
export function NoteInfo({
  id,
  onOpenNote,
  onClose,
  focus,
}: {
  id: string;
  onOpenNote: (id: string) => void;
  onClose?: () => void;
  /** A section to scroll to (`attachments`, `revisions`), with a counter so asking again scrolls again. */
  focus?: { section: string; n: number } | null;
}) {
  const rootRef = useRef<HTMLDivElement | null>(null);
  useEffect(() => {
    if (!focus) return;
    const el = rootRef.current?.querySelector(`[data-section="${focus.section}"]`);
    el?.scrollIntoView?.({ block: "start", behavior: "smooth" });
  }, [focus]);
  const t = useTranslations("notes");
  const tc = useTranslations("common");
  const { data: note } = useNote(id);
  const backlinks = useNoteBacklinks(id);
  const revisions = useNoteRevisions(id);
  const upload = useUploadAttachment();
  const delAttachment = useDeleteAttachment();
  const pin = usePinRevision();
  const fileInput = useRef<HTMLInputElement>(null);
  // The revision open in place of the details; another note, or a section asked for
  // (⋯ → Attachments, Revisions), shows the details again.
  const [shown, setShown] = useState<{ rev: NoteRevisionEntry; id: string; focus: typeof focus } | null>(null);
  const viewing = shown && shown.id === id && shown.focus === focus ? shown.rev : null;
  const setViewing = (rev: NoteRevisionEntry | null) => setShown(rev && { rev, id, focus });
  const outline = useNoteOutline(id);

  if (!note) return null;
  if (viewing) return <RevisionView noteId={id} revision={viewing} onOpenNote={onOpenNote} onBack={() => setViewing(null)} />;
  const reasons: Record<string, string> = {
    interval: t("reason.interval"),
    restore: t("reason.restore"),
    agent: t("reason.agent"),
    conflict: t("reason.conflict"),
    import: t("reason.import"),
    colours: t("reason.colours"),
  };

  return (
    <div ref={rootRef} className="flex h-full min-h-0 flex-col overflow-y-auto" data-testid="note-info">
      {onClose && (
        <div className="flex items-center justify-between border-b border-border px-4 py-2">
          <h2 className="text-sm font-semibold">{t("info")}</h2>
          <Button variant="ghost" size="icon-sm" aria-label={tc("close")} onClick={onClose}>
            <X className="size-4" />
          </Button>
        </div>
      )}
      {outline && outline.headings.length > 0 && <OutlineSection headings={outline.headings} onGo={outline.goTo} />}
      {note.places.length > 0 && (
        <Section icon={<MapPin className="size-3.5" />} title={t("places", { count: note.places.length })}>
          <ul className="m-0 list-none space-y-1 p-0 text-sm">
            {note.places.map((p) => (
              <li key={p.entry_id} className="truncate text-muted-foreground">
                {[t("top"), ...p.path.map((c) => c.title)].join(" / ")}
                {p.prefix ? ` (${p.prefix})` : ""}
              </li>
            ))}
          </ul>
        </Section>
      )}

      <Section
        name="attachments"
        icon={<Paperclip className="size-3.5" />}
        title={t("attachments")}
        aside={
          <Button size="xs" variant="ghost" onClick={() => fileInput.current?.click()} disabled={upload.isPending} data-testid="note-attach">
            {upload.isPending ? <Loader2 className="size-3 animate-spin" /> : <Upload className="size-3" />}
            {tc("upload")}
          </Button>
        }
      >
        <input
          ref={fileInput}
          type="file"
          multiple
          className="hidden"
          aria-label={t("attachFiles")}
          onChange={(e) => {
            const files = Array.from(e.target.files ?? []);
            e.target.value = "";
            for (const file of files) upload.mutate({ id, file });
          }}
        />
        {note.attachments.length === 0 ? (
          <p className="text-sm text-muted-foreground">{t("noAttachments")}</p>
        ) : (
          <ul className="m-0 list-none space-y-1 p-0">
            {note.attachments.map((a) => (
              <li key={a.id} className="flex items-center gap-2 text-sm" data-testid="note-attachment">
                <a href={attachmentUrl(a.id)} download={a.name} className="min-w-0 flex-1 truncate text-primary hover:underline">
                  {a.name}
                </a>
                <span className="shrink-0 text-xs text-muted-foreground">{fileSize(a.size)}</span>
                <a href={attachmentUrl(a.id)} download={a.name} className="shrink-0 rounded p-1 text-muted-foreground hover:bg-accent" aria-label={t("downloadName", { name: a.name })}>
                  <Download className="size-3.5" />
                </a>
                <button
                  type="button"
                  className="shrink-0 rounded p-1 text-muted-foreground hover:bg-accent hover:text-destructive"
                  aria-label={t("deleteAttachment", { name: a.name })}
                  onClick={async () => {
                    const ok = await confirmDialog({ message: t("deleteAttachmentMessage", { name: a.name }), confirmLabel: tc("delete"), destructive: true });
                    if (ok) delAttachment.mutate(a.id);
                  }}
                >
                  <Trash2 className="size-3.5" />
                </button>
              </li>
            ))}
          </ul>
        )}
      </Section>

      <Section icon={<Link2 className="size-3.5" />} title={t("backlinks")}>
        {backlinks.isLoading ? (
          <Loader2 className="size-4 animate-spin text-muted-foreground" aria-label={t("loading")} />
        ) : (backlinks.data?.items.length ?? 0) === 0 ? (
          <p className="text-sm text-muted-foreground">{t("noBacklinks")}</p>
        ) : (
          <ul className="m-0 list-none space-y-1 p-0" data-testid="note-backlinks">
            {backlinks.data!.items.map((b) => (
              <li key={b.id}>
                <button type="button" className="w-full truncate text-left text-sm text-primary hover:underline" onClick={() => onOpenNote(b.id)}>
                  {b.title}
                </button>
                {b.path && <p className="truncate text-xs text-muted-foreground">{b.path}</p>}
              </li>
            ))}
          </ul>
        )}
      </Section>

      <Section icon={<History className="size-3.5" />} title={t("revisions")} name="revisions">
        {revisions.isLoading ? (
          <Loader2 className="size-4 animate-spin text-muted-foreground" aria-label={t("loading")} />
        ) : (revisions.data?.length ?? 0) === 0 ? (
          <p className="text-sm text-muted-foreground">{t("noRevisions")}</p>
        ) : (
          <ul className="m-0 list-none space-y-1 p-0" data-testid="note-revisions">
            {revisions.data!.map((r) => (
              <li key={r.id} className="flex items-center gap-1 text-sm" data-testid="note-revision">
                <button type="button" className="min-w-0 flex-1 truncate text-left hover:underline" onClick={() => setViewing(r)}>
                  {fileDate(r.created_at)}
                  <span className="ml-1.5 text-xs text-muted-foreground">{reasons[r.reason] ?? r.reason}</span>
                  {/* Its size, so an empty one (a note cleared, then saved) is told apart before it is opened. */}
                  <span className="ml-1 text-xs text-muted-foreground" data-testid="note-revision-size">
                    · {r.size === 0 ? t("revisionEmpty") : fileSize(r.size)}
                  </span>
                </button>
                <button
                  type="button"
                  className="shrink-0 rounded p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
                  aria-label={r.pinned ? t("unpin") : t("pin")}
                  aria-pressed={r.pinned}
                  title={r.pinned ? t("unpin") : t("pinHint")}
                  onClick={() => pin.mutate({ id, rev: r.id, pinned: !r.pinned })}
                >
                  {r.pinned ? <Pin className="size-3.5 text-primary" /> : <PinOff className="size-3.5" />}
                </button>
                <button type="button" className="shrink-0 rounded p-1 text-muted-foreground hover:bg-accent hover:text-foreground" aria-label={t("viewRevision")} onClick={() => setViewing(r)}>
                  <Eye className="size-3.5" />
                </button>
              </li>
            ))}
          </ul>
        )}
      </Section>
    </div>
  );
}

/** The note's headings (H1–H4), indented by level; a click scrolls the note to one. */
function OutlineSection({ headings, onGo }: { headings: { level: number; text: string }[]; onGo: (index: number) => void }) {
  const t = useTranslations("notes");
  // Indented from the highest level used (a note of H2s only is not pushed in).
  const top = Math.min(...headings.map((h) => h.level));
  return (
    <Section name="outline" icon={<TableOfContents className="size-3.5" />} title={t("outline")}>
      <nav aria-label={t("outline")}>
        <ul className="m-0 list-none space-y-0.5 p-0" data-testid="note-outline">
          {headings.map((h, i) => (
            <li key={i} style={{ paddingLeft: `${(h.level - top) * 0.75}rem` }}>
              <button
                type="button"
                className={cn("w-full truncate rounded px-1 py-0.5 text-left text-sm hover:bg-accent", h.level === top && "font-medium")}
                title={h.text}
                onClick={() => onGo(i)}
                data-level={h.level}
                data-testid="note-outline-item"
              >
                {h.text}
              </button>
            </li>
          ))}
        </ul>
      </nav>
    </Section>
  );
}

/**
 * One revision, read-only, in place of the details (not a dialog: the note
 * stays open for typing beside it, so parts of the old text can be selected
 * and copied over, or all of it with *Copy all*). Looking is the main thing
 * here, so Restore is the secondary button; not offered for an import's
 * original HTML, nor for a revision that is the note as it is now.
 */
function RevisionView({ noteId, revision, onOpenNote, onBack }: { noteId: string; revision: NoteRevisionEntry; onOpenNote: (id: string) => void; onBack: () => void }) {
  const t = useTranslations("notes");
  const tc = useTranslations("common");
  const { data, isLoading } = useNoteRevision(noteId, revision.id);
  const { data: current } = useNote(noteId);
  const restore = useRestoreRevision();
  const html = revision.format === "html";
  const body = data?.body ?? "";
  const same = !!data && !!current && data.title === current.title && body === current.body;
  const copyAll = async () => {
    try {
      await navigator.clipboard.writeText(body);
      toast.success(tc("copied"));
    } catch {
      toast.error(t("copyFailed"));
    }
  };
  return (
    <div className="flex h-full min-h-0 flex-col" data-testid="note-revision-view">
      <div className="flex items-center gap-1 border-b border-border px-2 py-2">
        <Button variant="ghost" size="icon-sm" aria-label={tc("back")} title={tc("back")} onClick={onBack} data-testid="note-revision-back">
          <ArrowLeft className="size-4" />
        </Button>
        <h2 className="min-w-0 flex-1 truncate text-sm font-semibold">{t("revisionTitle", { date: fileDate(revision.created_at) })}</h2>
      </div>
      <div className="flex flex-wrap items-center gap-1 border-b border-border px-4 py-2">
        <Button size="sm" variant="outline" disabled={!data} onClick={() => void copyAll()} data-testid="note-revision-copy">
          <Copy className="size-4" />
          {t("revisionCopyAll")}
        </Button>
        <Button
          size="sm"
          variant="secondary"
          disabled={html || same || !data || restore.isPending}
          title={html ? t("revisionHtml") : same ? t("revisionIsCurrent") : undefined}
          onClick={async () => {
            const ok = await confirmDialog({ message: t("restoreMessage"), confirmLabel: tc("restore") });
            if (ok) restore.mutate({ id: noteId, rev: revision.id }, { onSuccess: () => { toast.success(t("restored")); onBack(); } });
          }}
          data-testid="note-revision-restore"
        >
          <RotateCcw className="size-4" />
          {tc("restore")}
        </Button>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto px-4 py-3 select-text">
        {html && <p className="mb-2 text-xs text-muted-foreground">{t("revisionHtml")}</p>}
        {isLoading || !data ? (
          <Loader2 className="size-5 animate-spin text-muted-foreground" aria-label={t("loading")} />
        ) : html ? (
          // An import's original HTML: its text, never its markup.
          <pre className="overflow-auto whitespace-pre-wrap rounded bg-muted p-2 text-xs">{body}</pre>
        ) : (
          <>
            <p className="mb-2 font-semibold">{data.title}</p>
            {!body.trim() && (
              <p className="text-sm text-muted-foreground" data-testid="note-revision-empty">
                {t("revisionWasEmpty")}
              </p>
            )}
            <NoteBody markdown={body} onOpenNote={onOpenNote} />
          </>
        )}
      </div>
    </div>
  );
}

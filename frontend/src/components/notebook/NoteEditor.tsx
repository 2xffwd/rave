"use client";

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { DropdownMenu } from "radix-ui";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import {
  AlertTriangle,
  Check,
  ChevronRight,
  Code2,
  Download,
  EyeOff,
  Info,
  Loader2,
  MoreHorizontal,
  Pencil,
  Plus,
  Shapes,
  Trash2,
} from "lucide-react";
import type { JSONContent } from "@tiptap/react";
import { Button } from "@/components/ui/button";
import { RichTextEditor, type NotesEditorOptions } from "@/components/mail/RichTextEditor";
import { FileTags, TagMenu } from "@/components/files/parts";
import { confirmDialog } from "@/components/ui/AlertDialog";
import {
  exportNotes,
  noteKey,
  saveNote,
  uploadNoteAttachment,
  useCreateNote,
  useNote,
  useNoteTag,
  useSetNoteHidden,
  useTrashNote,
} from "@/hooks/useNotebook";
import { apiGet } from "@/lib/api";
import { ApiRequestError, errorMessage } from "@/lib/apiErrors";
import { attachmentUrl, isUnrenderedType } from "@/lib/notebook";
import { canEditFormatted, isAllowedNoteUri, noteEditorExtensions, NoteText, noteToEditorHtml } from "@/lib/notebookMarkdown";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { NoteDetail } from "@/types/generated/NoteDetail";
import { NoteBody } from "./NoteBody";

/** How long typing rests before the note is saved. */
export const SAVE_DELAY_MS = 1000;

type Mode = "view" | "formatted" | "markdown";

/** The note open: loading, gone, or its editor. */
export function NotePane({
  id,
  onOpenNote,
  infoOpen,
  onToggleInfo,
  startEditing = false,
}: {
  id: string;
  onOpenNote: (id: string) => void;
  infoOpen: boolean;
  onToggleInfo: () => void;
  /** A note just made: its title is selected and its text open for typing. */
  startEditing?: boolean;
}) {
  const t = useTranslations("notes");
  const { data: note, error, isLoading } = useNote(id);
  if (isLoading) {
    return (
      <div className="flex flex-1 items-center justify-center" aria-busy="true">
        <Loader2 className="size-5 animate-spin text-muted-foreground" aria-label={t("loading")} />
      </div>
    );
  }
  if (!note) {
    const gone = error instanceof ApiRequestError && error.code === "NOTEBOOK_NOT_FOUND";
    return <p className="p-6 text-sm text-muted-foreground">{gone ? t("noteGone") : errorMessage(error)}</p>;
  }
  return <NoteEditor key={id} note={note} onOpenNote={onOpenNote} infoOpen={infoOpen} onToggleInfo={onToggleInfo} startEditing={startEditing} />;
}

/** The mode a note's text is edited in: code as text, else formatted when the editor can hold it. */
function editMode(note: { kind: string }, body: string): Mode {
  if (note.kind === "code") return "markdown";
  return canEditFormatted(body) ? "formatted" : "markdown";
}

/**
 * A note: its title, tags and text, shown or edited. Changes are saved a
 * moment after typing stops (and when the note is left), with the etag the
 * note was read at: when it changed elsewhere meanwhile, the server keeps
 * what was sent as a revision and answers 409; the conflict notice then
 * offers the newer version, or a copy of this text as a new note.
 */
export function NoteEditor({
  note,
  onOpenNote,
  infoOpen,
  onToggleInfo,
  startEditing = false,
}: {
  note: NoteDetail;
  onOpenNote: (id: string) => void;
  infoOpen: boolean;
  onToggleInfo: () => void;
  startEditing?: boolean;
}) {
  const t = useTranslations("notes");
  const qc = useQueryClient();
  const id = note.id;
  const unrendered = isUnrenderedType(note.source_type);

  const [title, setTitle] = useState(note.title);
  const [body, setBody] = useState(note.body);
  const [mode, setMode] = useState<Mode>(() => (startEditing && !unrendered ? editMode(note, note.body) : "view"));
  // The formatted editor: the text it opens with (a new editor, by generation, when the text is
  // replaced from outside: a newer version, a cleaned save) and what each change makes of it.
  const [generation, setGeneration] = useState(0);
  const [editorHtml, setEditorHtml] = useState(() => (mode === "formatted" ? noteToEditorHtml(note.body) : ""));
  const noteText = useRef<NoteText | null>(null);
  const seedEditor = useCallback((text: string) => {
    noteText.current = new NoteText(text);
    setEditorHtml(noteToEditorHtml(text));
    setGeneration((g) => g + 1);
  }, []);
  const [conflict, setConflict] = useState<{ revision: string | null } | null>(null);
  const [phase, setPhase] = useState<"idle" | "saving" | "error">("idle");

  // What the server has (as last read or saved; a ref for the saves, state for what is shown),
  // the etag of that, and the latest typed text.
  const [savedText, setSavedText] = useState({ title: note.title, body: note.body });
  const saved = useRef(savedText);
  const etag = useRef(note.etag);
  const latest = useRef({ title: note.title, body: note.body });
  const saving = useRef(false);
  const conflictRef = useRef(false);
  useEffect(() => {
    latest.current = { title, body };
  });
  const dirty = title.trim() !== savedText.title || body !== savedText.body;

  /** A change typed: after a failed save it may be saved again. */
  const typed = useCallback(() => setPhase((p) => (p === "error" ? "idle" : p)), []);

  const markSaved = useCallback((v: { title: string; body: string }) => {
    saved.current = v;
    setSavedText(v);
  }, []);

  /** The server's text replaces ours (a newer version, or the cleaned save). */
  const adopt = useCallback(
    (d: NoteDetail) => {
      markSaved({ title: d.title, body: d.body });
      etag.current = d.etag;
      latest.current = { title: d.title, body: d.body };
      setTitle(d.title);
      setBody(d.body);
      seedEditor(d.body);
    },
    [markSaved, seedEditor],
  );

  const save = useCallback(async () => {
    if (saving.current || conflictRef.current) return;
    const { title: typedTitle, body: typedBody } = latest.current;
    const nextTitle = typedTitle.trim();
    const patch: { title?: string; body?: string } = {};
    if (nextTitle && nextTitle !== saved.current.title) patch.title = nextTitle;
    if (typedBody !== saved.current.body) patch.body = typedBody;
    if (patch.title === undefined && patch.body === undefined) return;
    saving.current = true;
    setPhase("saving");
    try {
      const d = await saveNote(id, patch, etag.current);
      markSaved({ title: d.title, body: patch.body !== undefined && !d.sanitized ? typedBody : d.body });
      etag.current = d.etag;
      qc.setQueryData(noteKey(id), d);
      void qc.invalidateQueries({ queryKey: ["notebook", "tree"] });
      if (d.sanitized) {
        // Some HTML was made text: what is stored is shown, not what was typed.
        adopt(d);
        toast.info(t("sanitized"));
      }
      setPhase("idle");
    } catch (e) {
      if (e instanceof ApiRequestError && e.code === "NOTEBOOK_CONFLICT") {
        conflictRef.current = true;
        setConflict({ revision: e.detail ?? null });
        setPhase("idle");
      } else {
        setPhase("error");
        toast.error(errorMessage(e));
      }
    } finally {
      saving.current = false;
    }
  }, [adopt, id, markSaved, qc, t]);

  // Saved a moment after typing stops (and again after a save, for what was typed meanwhile).
  useEffect(() => {
    // After a failed save, the next change tries again (not a retry every second).
    if (!dirty || conflict || phase !== "idle") return;
    const timer = setTimeout(() => void save(), SAVE_DELAY_MS);
    return () => clearTimeout(timer);
  }, [title, body, dirty, conflict, phase, save]);

  // Leaving the note (another note, another view) or the page going away saves what is not saved yet.
  useEffect(() => {
    const flush = () => {
      if (document.visibilityState === "hidden") void save();
    };
    document.addEventListener("visibilitychange", flush);
    return () => {
      document.removeEventListener("visibilitychange", flush);
      void save();
    };
  }, [save]);

  // A newer version from elsewhere (another device, an agent, a restored revision): shown at once
  // when nothing here is waiting to be saved; otherwise the save finds the conflict.
  useEffect(() => {
    if (note.etag === etag.current || saving.current) return;
    const { title: typedTitle, body: typedBody } = latest.current;
    if (typedTitle.trim() !== saved.current.title || typedBody !== saved.current.body) return;
    adopt(note);
  }, [note, adopt]);

  /** Conflict: the newer version replaces this text (which the server kept as a revision). */
  const loadNewer = async () => {
    try {
      const d = await apiGet<NoteDetail>(`/notebook/notes/${encodeURIComponent(id)}`);
      qc.setQueryData(noteKey(id), d);
      adopt(d);
      conflictRef.current = false;
      setConflict(null);
      setPhase("idle");
    } catch (e) {
      toast.error(errorMessage(e));
    }
  };

  const create = useCreateNote();
  /** Conflict: this text as a new note beside this one; this one shows the newer version. */
  const keepCopy = () => {
    const { title: typedTitle, body: typedBody } = latest.current;
    create.mutate(
      { parent_id: note.places[0]?.parent_id ?? undefined, title: t("copyTitle", { title: typedTitle.trim() || note.title }), body: typedBody, kind: note.kind },
      {
        onSuccess: (copy) => {
          void loadNewer().then(() => onOpenNote(copy.id));
          toast.success(t("copyMade"));
        },
      },
    );
  };

  const notesOptions: NotesEditorOptions = useMemo(
    () => ({
      extensions: noteEditorExtensions(),
      isAllowedUri: isAllowedNoteUri,
      onDoc: (doc: JSONContent) => {
        // The editor opened with the note as read (a note just made) has no seed yet.
        noteText.current ??= new NoteText(note.body);
        setBody(noteText.current.next(doc));
        typed();
      },
    }),
    [typed, note.body],
  );
  const uploadImage = useCallback(
    async (file: File) => {
      try {
        const a = await uploadNoteAttachment(id, file);
        void qc.invalidateQueries({ queryKey: noteKey(id) });
        return attachmentUrl(a.id);
      } catch (e) {
        toast.error(errorMessage(e));
        return null;
      }
    },
    [id, qc],
  );

  const startEdit = () => {
    const next = editMode(note, body);
    if (next === "formatted") seedEditor(body);
    setMode(next);
  };
  const formattedOk = note.kind !== "code" && canEditFormatted(body);
  const toggleMarkdown = () => {
    if (mode === "markdown") {
      if (formattedOk) {
        seedEditor(body);
        setMode("formatted");
      }
      else toast.info(t("markdownOnly"));
    } else {
      setMode("markdown");
    }
  };

  const tag = useNoteTag();
  const hide = useSetNoteHidden();
  const trash = useTrashNote();
  const del = async () => {
    const ok = await confirmDialog({
      title: t("deleteTitle", { title: note.title }),
      message: t("deleteMessage"),
      confirmLabel: t("delete"),
      destructive: true,
    });
    if (ok) trash.mutate(id, { onSuccess: () => toast.success(t("deleted", { title: note.title })) });
  };

  const path = note.places[0]?.path ?? [];
  const statusText = phase === "saving" ? t("saving") : phase === "error" ? t("saveFailed") : dirty ? t("unsaved") : t("saved");

  return (
    <article className="flex min-h-0 min-w-0 flex-1 flex-col" aria-label={note.title} data-testid="note-editor">
      {conflict && (
        <div role="alert" className="flex flex-wrap items-center gap-2 border-b border-amber-500/40 bg-amber-500/10 px-4 py-2 text-sm" data-testid="note-conflict">
          <AlertTriangle className="size-4 shrink-0 text-amber-600" aria-hidden />
          <p className="min-w-0 flex-1">{t("conflict")}</p>
          <Button size="sm" variant="outline" onClick={() => void loadNewer()} data-testid="note-conflict-reload">
            {t("conflictReload")}
          </Button>
          <Button size="sm" onClick={keepCopy} disabled={create.isPending} data-testid="note-conflict-copy">
            {t("conflictCopy")}
          </Button>
        </div>
      )}
      {note.trashed_at !== null && (
        <p role="status" className="border-b border-border bg-muted px-4 py-2 text-sm">
          {t("inTrash")}
        </p>
      )}
      <header className="flex flex-col gap-1 border-b border-border px-4 py-2">
        {path.length > 0 && (
          <nav aria-label={t("path")} className="flex min-w-0 flex-wrap items-center gap-0.5 text-xs text-muted-foreground">
            {path.map((c, i) => (
              <span key={c.id} className="flex min-w-0 items-center gap-0.5">
                {i > 0 && <ChevronRight className="size-3 shrink-0" aria-hidden />}
                <button type="button" className="truncate rounded px-1 hover:bg-accent hover:text-foreground" onClick={() => onOpenNote(c.id)}>
                  {c.title}
                </button>
              </span>
            ))}
          </nav>
        )}
        <div className="flex items-center gap-1">
          <input
            aria-label={t("noteTitle")}
            className="min-w-0 flex-1 bg-transparent text-lg font-semibold outline-none"
            value={title}
            maxLength={500}
            autoFocus={startEditing}
            onFocus={(e) => startEditing && e.currentTarget.select()}
            onChange={(e) => {
              setTitle(e.target.value);
              typed();
            }}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                void save();
              }
            }}
            readOnly={note.trashed_at !== null}
            data-testid="note-title"
          />
          <span className="shrink-0 text-xs text-muted-foreground" aria-live="polite" data-testid="note-status">
            {statusText}
          </span>
          {!unrendered && note.trashed_at === null && (
            mode === "view" ? (
              <Button size="sm" variant="ghost" onClick={startEdit} data-testid="note-edit">
                <Pencil className="size-4" />
                <span className="hidden sm:inline">{t("edit")}</span>
              </Button>
            ) : (
              <>
                {note.kind !== "code" && (
                  <Button
                    size="sm"
                    variant="ghost"
                    aria-pressed={mode === "markdown"}
                    title={formattedOk || mode !== "markdown" ? t("markdownHint") : t("markdownOnly")}
                    onClick={toggleMarkdown}
                    data-testid="note-markdown"
                  >
                    <Code2 className="size-4" />
                    <span className="hidden sm:inline">{t("markdown")}</span>
                  </Button>
                )}
                <Button size="sm" variant="ghost" onClick={() => { void save(); setMode("view"); }} data-testid="note-done">
                  <Check className="size-4" />
                  <span className="hidden sm:inline">{t("done")}</span>
                </Button>
              </>
            )
          )}
          <Button size="icon-sm" variant={infoOpen ? "secondary" : "ghost"} aria-pressed={infoOpen} aria-label={t("info")} title={t("info")} onClick={onToggleInfo} data-testid="note-info-toggle">
            <Info className="size-4" />
          </Button>
          <DropdownMenu.Root>
            <DropdownMenu.Trigger asChild>
              <Button size="icon-sm" variant="ghost" aria-label={t("more")} data-testid="note-more">
                <MoreHorizontal className="size-4" />
              </Button>
            </DropdownMenu.Trigger>
            <DropdownMenu.Portal>
              <DropdownMenu.Content align="end" sideOffset={4} className="z-50 min-w-52 rounded-md border border-border bg-popover p-1 shadow-md">
                <DropdownMenu.Item className={menuItem} onSelect={() => exportNotes(id, `${note.title}.zip`)}>
                  <Download className="size-4" />
                  {t("export")}
                </DropdownMenu.Item>
                <DropdownMenu.CheckboxItem className={menuItem} checked={note.hidden} onCheckedChange={(on) => hide.mutate({ id, hidden: on === true })}>
                  <EyeOff className="size-4" />
                  <span className="flex-1">{t("hiddenFromAgents")}</span>
                  <DropdownMenu.ItemIndicator>
                    <Check className="size-4" />
                  </DropdownMenu.ItemIndicator>
                </DropdownMenu.CheckboxItem>
                {note.trashed_at === null && (
                  <DropdownMenu.Item className={cn(menuItem, "text-destructive")} onSelect={() => void del()}>
                    <Trash2 className="size-4" />
                    {t("delete")}
                  </DropdownMenu.Item>
                )}
              </DropdownMenu.Content>
            </DropdownMenu.Portal>
          </DropdownMenu.Root>
        </div>
        <div className="flex min-h-6 flex-wrap items-center gap-1">
          <FileTags tags={note.tags} onRemove={(tg) => tag.mutate({ id, tag: tg.id, on: false })} />
          <TagMenu
            applied={new Set(note.tags.map((tg) => tg.id))}
            onToggle={(tg, on) => tag.mutate({ id, tag: tg.id, on })}
            trigger={
              <Button size="xs" variant="ghost" className="text-muted-foreground" data-testid="note-add-tag">
                <Plus className="size-3" />
                {t("addTag")}
              </Button>
            }
          />
          {note.hidden && (
            <span className="flex items-center gap-1 text-xs text-muted-foreground">
              <EyeOff className="size-3" aria-hidden />
              {t("hiddenFromAgents")}
            </span>
          )}
        </div>
      </header>
      {unrendered && (
        <p className="flex items-center gap-2 border-b border-border bg-muted/50 px-4 py-2 text-sm text-muted-foreground" data-testid="note-unrendered">
          <Shapes className="size-4 shrink-0" aria-hidden />
          {t("unrendered", { type: note.source_type })}
        </p>
      )}
      <div className="min-h-0 flex-1 overflow-y-auto">
        {mode === "view" ? (
          note.kind === "code" ? (
            <pre className="m-4 overflow-x-auto rounded-md bg-muted p-3 text-xs" data-testid="note-code">
              <code>{body}</code>
            </pre>
          ) : body.trim() ? (
            <NoteBody markdown={body} onOpenNote={onOpenNote} className="px-4 py-3" />
          ) : (
            <button type="button" className="w-full px-4 py-3 text-left text-sm text-muted-foreground" onClick={startEdit} disabled={unrendered}>
              {t("empty")}
            </button>
          )
        ) : mode === "formatted" ? (
          <RichTextEditor
            key={generation}
            content={editorHtml}
            onChange={noop}
            notes={notesOptions}
            onImageUpload={uploadImage}
            placeholder={t("placeholder")}
            className="h-full"
          />
        ) : (
          <textarea
            aria-label={note.kind === "code" ? t("code") : t("markdownText")}
            className="block h-full min-h-64 w-full resize-none bg-transparent px-4 py-3 font-mono text-[13px] outline-none"
            value={body}
            spellCheck={note.kind !== "code"}
            onChange={(e) => {
              setBody(e.target.value);
              typed();
            }}
            data-testid="note-markdown-text"
          />
        )}
      </div>
    </article>
  );
}

const noop = () => {};

export const menuItem =
  "flex cursor-pointer items-center gap-2 rounded px-2 py-1.5 text-sm outline-none data-[highlighted]:bg-accent data-[disabled]:pointer-events-none data-[disabled]:opacity-50";

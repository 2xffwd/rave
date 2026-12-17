"use client";

import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent } from "react";
import { DropdownMenu } from "radix-ui";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import {
  AlertTriangle,
  CalendarCheck,
  CalendarDays,
  Check,
  ChevronDown,
  ChevronRight,
  ChevronUp,
  Code2,
  Download,
  EyeOff,
  History,
  Home,
  Info,
  LayoutTemplate,
  Loader2,
  MoreHorizontal,
  NotebookText,
  PanelRight,
  Paperclip,
  Plus,
  Printer,
  Search,
  Shapes,
  SmilePlus,
  Tags,
  Trash2,
  X,
} from "lucide-react";
import type { Editor, JSONContent } from "@tiptap/react";
import { Button } from "@/components/ui/button";
import { RichTextEditor, type NotesEditorOptions } from "@/components/mail/RichTextEditor";
import { FileTags, TagMenu } from "@/components/files/parts";
import {
  exportNotes,
  findWikiLinkNote,
  noteKey,
  saveNote,
  uploadNoteAttachment,
  useCreateNote,
  useNote,
  useNoteChildren,
  useNoteTitles,
  useNoteTag,
  useRestoreNote,
  useSetNoteHidden,
  useSetNoteIcon,
  useSetNoteTemplate,
  useTrashNote,
} from "@/hooks/useNotebook";
import { apiGet } from "@/lib/api";
import { ApiRequestError, errorMessage } from "@/lib/apiErrors";
import { appLocale } from "@/lib/dateLocale";
import { attachmentUrl, isUnrenderedType, safeNoteHref } from "@/lib/notebook";
import { NOTE_INSERT_EVENT, openDayInCalendar, type NoteInsertDetail } from "@/lib/dayAgenda";
import { openMailLink } from "@/lib/notesCapture";
import { canEditFormatted, docToNote, isAllowedNoteUri, noteEditorExtensions, notePastedHtml, NoteText, noteToEditorHtml } from "@/lib/notebookMarkdown";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { NoteDetail } from "@/types/generated/NoteDetail";
import { NoteBody } from "./NoteBody";
import { NoteIcon, NoteIconPicker, noteKindIcon } from "./NoteIcon";
import { NoteToolbar } from "./NoteToolbar";
import { fileTargetOf, NoteFileViewer, useNoteFileInsert, type NoteFileTarget } from "./NoteFiles";
import { linkTargetAt, MermaidCodeBlock, NoteFind, NoteLinks, NoteTopEdge, OPEN_LINK_EVENT, setFind, type LinkTarget, type OpenLinkDetail } from "./noteEditorExtras";
import { openNoteProps, type OpenHow } from "./noteOpen";
import { NoteJumpDialog } from "./NoteJump";
import { outlineFromDoc, outlineFromMarkdown, useNoteOutlineStore } from "./noteOutline";
import { NoteSlash, SlashMenu, useSlashItems } from "./noteSlashMenu";

/** How long typing rests before the note is saved. */
export const SAVE_DELAY_MS = 1000;

/** How long typing rests before the outline in the details panel follows. */
export const OUTLINE_DELAY_MS = 300;

/** How long to wait before trying a failed save again, one step longer for each failure in a row. */
export const RETRY_MS = [2000, 5000, 15000, 30000, 60000];

/**
 * The largest save sent with `keepalive` (so that it outlives the page): browsers allow 64 KiB
 * for all such requests on their way together.
 */
export const KEEPALIVE_MAX = 60 * 1024;

/** Whether a save is small enough to send with `keepalive`. */
function fitsKeepalive(patch: object): boolean {
  return new TextEncoder().encode(JSON.stringify(patch)).length <= KEEPALIVE_MAX;
}

type Mode = "view" | "formatted" | "markdown";

/** Which part of the details panel to show. */
export type InfoSection = "attachments" | "revisions";

/** The note open: loading, gone, or its editor. */
export function NotePane({
  id,
  onOpenNote,
  onHome,
  infoOpen,
  onToggleInfo,
  onShowInfo,
  sidePanelOpen = false,
  onToggleSidePanel,
  startEditing = false,
}: {
  id: string;
  /** Open a note: here, or in a new tab (Ctrl/⌘+click, a middle click). */
  onOpenNote: (id: string, how?: OpenHow) => void;
  /** The notebook's top (the path bar's first part). */
  onHome?: () => void;
  infoOpen: boolean;
  onToggleInfo: () => void;
  /** Opens the details panel at a section. */
  onShowInfo?: (section: InfoSection) => void;
  /** The side panel (the day-note calendar) beside the note, and its toggle. */
  sidePanelOpen?: boolean;
  onToggleSidePanel?: () => void;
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
  return (
    <NoteEditor
      key={id}
      note={note}
      onOpenNote={onOpenNote}
      onHome={onHome}
      infoOpen={infoOpen}
      onToggleInfo={onToggleInfo}
      onShowInfo={onShowInfo}
      sidePanelOpen={sidePanelOpen}
      onToggleSidePanel={onToggleSidePanel}
      startEditing={startEditing}
    />
  );
}

/** The mode a note opens in: code as text, else formatted when the editor can hold it, else Markdown text. */
function editMode(note: { kind: string }, body: string): Mode {
  if (note.kind === "code") return "markdown";
  return canEditFormatted(body) ? "formatted" : "markdown";
}

/** A date in the path bar: "16 Dec" this year, "16 Dec 2025" before. */
export function shortDate(secs: number, now = new Date()): string {
  const d = new Date(secs * 1000);
  const sameYear = d.getFullYear() === now.getFullYear();
  return d.toLocaleDateString(appLocale(), sameYear ? { month: "short", day: "numeric" } : { year: "numeric", month: "short", day: "numeric" });
}

/** The date and time in full (the path bar's tooltip). */
export function fullDateTime(secs: number): string {
  return new Date(secs * 1000).toLocaleString(appLocale(), { dateStyle: "full", timeStyle: "short" });
}

/**
 * A note, open for writing as in Trilium: its title at the top of the
 * text, the text in the formatted editor (or as Markdown text when the
 * editor cannot hold all of it), the path at the bottom. Changes are saved
 * a moment after typing stops (and when the note is left), with the etag
 * the note was read at: when it changed elsewhere meanwhile, the server
 * keeps what was sent as a revision and answers 409; the conflict notice
 * then offers the newer version, or a copy of this text as a new note.
 * Opening a note never saves it: only a change does.
 *
 * Notes that cannot be edited here (a Trilium type Rave does not show, a
 * note in the trash) are shown read-only.
 */
export function NoteEditor({
  note,
  onOpenNote,
  onHome,
  infoOpen,
  onToggleInfo,
  onShowInfo,
  sidePanelOpen = false,
  onToggleSidePanel,
  startEditing = false,
}: {
  note: NoteDetail;
  onOpenNote: (id: string, how?: OpenHow) => void;
  onHome?: () => void;
  infoOpen: boolean;
  onToggleInfo: () => void;
  onShowInfo?: (section: InfoSection) => void;
  sidePanelOpen?: boolean;
  onToggleSidePanel?: () => void;
  startEditing?: boolean;
}) {
  const t = useTranslations("notes");
  const qc = useQueryClient();
  const id = note.id;
  const unrendered = isUnrenderedType(note.source_type);
  const readOnly = unrendered || note.trashed_at !== null;

  const [title, setTitle] = useState(note.title);
  const [body, setBody] = useState(note.body);
  const [mode, setMode] = useState<Mode>(() => (readOnly ? "view" : editMode(note, note.body)));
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
  const editorRef = useRef<Editor | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const titleRef = useRef<HTMLInputElement | null>(null);
  const files = useNoteFileInsert(id, editorRef);
  // An attachment or a file of My files a link points at, open in the viewer.
  const [viewing, setViewing] = useState<NoteFileTarget | null>(null);
  const closeViewer = useCallback(() => setViewing(null), []);

  // What the server has (as last read or saved; a ref for the saves, state for what is shown),
  // the etag of that, and the latest typed text.
  const [savedText, setSavedText] = useState({ title: note.title, body: note.body });
  const saved = useRef(savedText);
  const etag = useRef(note.etag);
  const latest = useRef({ title: note.title, body: note.body });
  // The save on its way (one at a time), and whether another is wanted when it is back.
  const inFlight = useRef<Promise<void> | null>(null);
  const sending = useRef<{ title: string; body: string } | null>(null);
  const again = useRef(false);
  const conflictRef = useRef(false);
  // What the server kept as a revision when the conflict was found (text typed after it is sent too).
  const conflictSent = useRef<{ title: string; body: string } | null>(null);
  // Failed saves in a row (for the retry's backoff), and whether trying again can help.
  const failures = useRef(0);
  const retryable = useRef(false);
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  useEffect(() => {
    latest.current = { title, body };
  });
  const dirty = title.trim() !== savedText.title || body !== savedText.body;
  const modeRef = useRef(mode);
  useEffect(() => {
    modeRef.current = mode;
  });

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
      // The newer text may hold what the formatted editor cannot (a picture from elsewhere, a
      // checklist beside plain items): then it is edited as Markdown, or the next keystroke
      // would write it back without them.
      if (modeRef.current === "formatted" && editMode(d, d.body) !== "formatted") {
        modeRef.current = "markdown";
        setMode("markdown");
      }
      seedEditor(d.body);
    },
    [markSaved, seedEditor],
  );

  /** What is typed and not saved yet, as the change to send; null when there is none. */
  const unsaved = useCallback((): { title?: string; body?: string } | null => {
    const nextTitle = latest.current.title.trim();
    const patch: { title?: string; body?: string } = {};
    if (nextTitle && nextTitle !== saved.current.title) patch.title = nextTitle;
    if (latest.current.body !== saved.current.body) patch.body = latest.current.body;
    return patch.title === undefined && patch.body === undefined ? null : patch;
  }, []);

  /** One save of what is typed; false when it failed or found a conflict. */
  const saveOnce = useCallback(async (): Promise<boolean> => {
    const patch = unsaved();
    if (!patch) return true;
    const typedBody = latest.current.body;
    sending.current = { title: latest.current.title, body: typedBody };
    setPhase("saving");
    try {
      // Sent so that it outlives the page (a tab closed while it is on its way), when small enough.
      const d = await saveNote(id, patch, etag.current, { keepalive: fitsKeepalive(patch) });
      failures.current = 0;
      markSaved({ title: d.title, body: patch.body !== undefined && !d.sanitized ? typedBody : d.body });
      etag.current = d.etag;
      qc.setQueryData(noteKey(id), d);
      void qc.invalidateQueries({ queryKey: ["notebook", "tree"] });
      if (d.sanitized) {
        // Some HTML was made text: what is stored is shown, not what was typed; unless more was
        // typed meanwhile, which is kept (and cleaned by its own save).
        if (mounted.current && latest.current.body === typedBody) adopt(d);
        toast.info(t("sanitized"));
      }
      setPhase("idle");
      return true;
    } catch (e) {
      if (e instanceof ApiRequestError && e.code === "NOTEBOOK_CONFLICT") {
        conflictRef.current = true;
        conflictSent.current = sending.current;
        setConflict({ revision: e.detail ?? null });
        setPhase("idle");
      } else {
        failures.current += 1;
        // Offline, a timeout, the server busy or down: tried again. A refused save waits for typing.
        retryable.current = !(e instanceof ApiRequestError) || !e.status || e.status >= 500 || e.status === 408 || e.status === 429;
        setPhase("error");
        // Said once, not on every retry.
        if (failures.current === 1) toast.error(errorMessage(e));
      }
      return false;
    } finally {
      sending.current = null;
    }
  }, [adopt, id, markSaved, qc, t, unsaved]);

  /**
   * Saves what is typed. While a save is on its way this one waits for it and then saves what
   * was typed meanwhile, also when the note was left in between (the editor gone).
   */
  const save = useCallback((): Promise<void> => {
    if (inFlight.current) {
      again.current = true;
      return inFlight.current;
    }
    if (conflictRef.current) return Promise.resolve();
    const run = (async () => {
      try {
        let ok = await saveOnce();
        while (ok && again.current && !conflictRef.current) {
          again.current = false;
          ok = await saveOnce();
        }
      } finally {
        again.current = false;
        inFlight.current = null;
      }
    })();
    inFlight.current = run;
    return run;
  }, [saveOnce]);

  /**
   * During a conflict, what was typed after it was found goes to the server once more with the
   * old etag: the server keeps it as another conflict revision (the note is not changed), so
   * leaving or taking the newer version never loses it.
   */
  const keepTypedInConflict = useCallback(
    (keepalive: boolean) => {
      const sent = conflictSent.current;
      if (!conflictRef.current || !sent) return Promise.resolve();
      const now = latest.current;
      if (now.title === sent.title && now.body === sent.body) return Promise.resolve();
      conflictSent.current = { ...now };
      const patch = { ...(now.title.trim() ? { title: now.title.trim() } : {}), body: now.body };
      return saveNote(id, patch, etag.current, { keepalive: keepalive && fitsKeepalive(patch) }).then(
        () => undefined,
        () => undefined,
      );
    },
    [id],
  );

  // Saved a moment after typing stops (and again after a save, for what was typed meanwhile).
  useEffect(() => {
    if (!dirty || conflict || phase !== "idle") return;
    const timer = setTimeout(() => void save(), SAVE_DELAY_MS);
    return () => clearTimeout(timer);
  }, [title, body, dirty, conflict, phase, save]);

  // A failed save is tried again, less often each time, and at once when the device is back online.
  useEffect(() => {
    if (phase !== "error" || conflict || !retryable.current) return;
    const delay = RETRY_MS[Math.min(failures.current, RETRY_MS.length) - 1] ?? RETRY_MS[0];
    const timer = setTimeout(() => void save(), delay);
    const online = () => void save();
    window.addEventListener("online", online);
    return () => {
      clearTimeout(timer);
      window.removeEventListener("online", online);
    };
  }, [phase, conflict, save]);

  // Leaving the note (another note, another view) or the page going away saves what is not saved yet.
  useEffect(() => {
    const flush = () => {
      if (document.visibilityState === "hidden") {
        void save();
        void keepTypedInConflict(true);
      }
    };
    // The page closing: a save already on its way outlives it (keepalive), but what was typed
    // after it was sent is sent now too, as the page will not be there to send it later.
    const pageHide = () => {
      const s = sending.current;
      const now = latest.current;
      const patch = unsaved();
      if (s && patch && (s.title !== now.title || s.body !== now.body)) {
        void saveNote(id, patch, etag.current, { keepalive: fitsKeepalive(patch) }).catch(() => undefined);
      } else void save();
      void keepTypedInConflict(true);
    };
    // Too much to send as the page closes: the browser asks first.
    const beforeUnload = (e: BeforeUnloadEvent) => {
      const patch = unsaved();
      if (patch && !fitsKeepalive(patch)) {
        e.preventDefault();
        e.returnValue = "";
      }
    };
    document.addEventListener("visibilitychange", flush);
    window.addEventListener("pagehide", pageHide);
    window.addEventListener("beforeunload", beforeUnload);
    return () => {
      document.removeEventListener("visibilitychange", flush);
      window.removeEventListener("pagehide", pageHide);
      window.removeEventListener("beforeunload", beforeUnload);
      void save();
      void keepTypedInConflict(false);
    };
  }, [save, keepTypedInConflict, unsaved, id]);

  // A newer version from elsewhere (another device, an agent, a restored revision): shown at once
  // when nothing here is waiting to be saved; otherwise the save finds the conflict.
  useEffect(() => {
    if (note.etag === etag.current || inFlight.current) return;
    if (unsaved()) return;
    adopt(note); // eslint-disable-line react-hooks/set-state-in-effect -- follows the query cache (another device, an agent)
  }, [note, adopt, unsaved]);

  /** Conflict: the newer version replaces this text (which the server kept as a revision). */
  const loadNewer = async (keepTyped = true) => {
    try {
      if (keepTyped) await keepTypedInConflict(false);
      const d = await apiGet<NoteDetail>(`/notebook/notes/${encodeURIComponent(id)}`);
      qc.setQueryData(noteKey(id), d);
      conflictRef.current = false;
      conflictSent.current = null;
      adopt(d);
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
          void loadNewer(false).then(() => onOpenNote(copy.id));
          toast.success(t("copyMade"));
        },
      },
    );
  };

  /** A link in the note opened: another note (here, or in a new tab), an attachment or a web address in a new browser tab. */
  const openTarget = useCallback(
    (target: LinkTarget, how: OpenHow = "here") => {
      if ("wiki" in target) {
        findWikiLinkNote(target.wiki).then(
          (found) => (found ? onOpenNote(found, how) : toast.info(t("linkNotFound", { title: target.wiki }))),
          (err) => toast.error(errorMessage(err)),
        );
        return;
      }
      const href = target.href;
      const file = fileTargetOf(href);
      if (href.startsWith("note:")) onOpenNote(href.slice(5), how);
      else if (file) setViewing(file);
      else if (href.startsWith("mid:")) void openMailLink(href);
      else if (href.startsWith("#")) return;
      else {
        // Only an address a note may link to (the web, mail): never javascript: or data:.
        const safe = safeNoteHref(href);
        if (safe) window.open(safe, "_blank", "noopener,noreferrer");
      }
    },
    [onOpenNote, t],
  );
  // Ctrl/Cmd+click or a middle click on a link in the editor: a note in a new tab (the toolbar's Open: here).
  const articleRef = useRef<HTMLElement | null>(null);
  useEffect(() => {
    const el = articleRef.current;
    if (!el) return;
    const onOpen = (e: Event) => {
      const { target, shift } = (e as CustomEvent<OpenLinkDetail>).detail;
      openTarget(target, shift ? "tab" : "background");
    };
    el.addEventListener(OPEN_LINK_EVENT, onOpen);
    return () => el.removeEventListener(OPEN_LINK_EVENT, onOpen);
  }, [openTarget]);

  // Insert agenda (the day note's agenda beside it): at the cursor in the editor, at the end of Markdown text.
  useEffect(() => {
    const onInsert = (e: Event) => {
      const { noteId, content } = (e as CustomEvent<NoteInsertDetail>).detail;
      if (noteId !== id || readOnly) return;
      if (mode === "formatted" && editorRef.current) {
        editorRef.current.chain().focus().insertContent(content).run();
      } else if (mode === "markdown" && note.kind !== "code") {
        const text = docToNote({ type: "doc", content: [content] });
        setBody((b) => (b.trimEnd() ? `${b.trimEnd()}\n\n${text}\n` : `${text}\n`));
        typed();
      }
    };
    window.addEventListener(NOTE_INSERT_EVENT, onInsert);
    return () => window.removeEventListener(NOTE_INSERT_EVENT, onInsert);
  }, [id, mode, readOnly, note.kind, typed]);

  const notesOptions: NotesEditorOptions = useMemo(
    () => ({
      extensions: [
        ...noteEditorExtensions(
          MermaidCodeBlock.configure({
            labels: { editSource: t("editDiagram"), hideSource: t("hideDiagramSource"), failed: t("diagramFailed"), diagram: t("diagram") },
          } as never),
        ),
        NoteLinks,
        NoteFind,
        NoteTopEdge,
        NoteSlash,
      ],
      isAllowedUri: isAllowedNoteUri,
      pasteHtml: notePastedHtml,
      onEditor: (e) => {
        editorRef.current = e;
      },
      onDoc: (doc: JSONContent) => {
        // The editor opened with the note as read (a note just made) has no seed yet.
        noteText.current ??= new NoteText(note.body);
        setBody(noteText.current.next(doc));
        typed();
      },
      toolbar: (editor, parts) => <NoteToolbarWithLink editor={editor} parts={parts} onOpen={openTarget} onInsertFile={files.insertFromFiles} />,
    }),
    [typed, note.body, t, openTarget, files.insertFromFiles],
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

  const toggleMarkdown = () => {
    if (mode === "markdown") {
      if (note.kind !== "code" && canEditFormatted(body)) {
        seedEditor(body);
        setMode("formatted");
      } else toast.info(t("markdownOnly"));
    } else {
      setMode("markdown");
    }
  };

  /** Enter in the title: on into the text. */
  const focusBody = () => {
    if (mode === "formatted") editorRef.current?.chain().focus("start").run();
    else textareaRef.current?.focus();
  };

  // Find in the note (Ctrl+F while in it).
  const [find, setFindState] = useState<{ query: string; current: number; count: number } | null>(null);
  const findInput = useRef<HTMLInputElement | null>(null);
  const runFind = (query: string, current: number) => {
    if (mode === "formatted" && editorRef.current) {
      const r = setFind(editorRef.current.view, query, current);
      setFindState({ query, current: r.current, count: r.count });
      return;
    }
    const text = mode === "markdown" ? body : "";
    const hits: number[] = [];
    const q = query.toLocaleLowerCase();
    if (q) for (let at = text.toLocaleLowerCase().indexOf(q); at >= 0; at = text.toLocaleLowerCase().indexOf(q, at + q.length)) hits.push(at);
    const cur = hits.length ? ((current % hits.length) + hits.length) % hits.length : 0;
    setFindState({ query, current: cur, count: hits.length });
    const ta = textareaRef.current;
    if (ta && hits.length) {
      ta.setSelectionRange(hits[cur], hits[cur] + q.length);
      const line = text.slice(0, hits[cur]).split("\n").length;
      ta.scrollTop = Math.max(0, (line - 5) * 20);
    }
  };
  const openFind = () => {
    setFindState((f) => f ?? { query: "", current: 0, count: 0 });
    setTimeout(() => findInput.current?.select(), 0);
  };
  const closeFind = () => {
    if (editorRef.current) setFind(editorRef.current.view, "", 0);
    setFindState(null);
  };
  const onArticleKey = (e: ReactKeyboardEvent) => {
    if ((e.ctrlKey || e.metaKey) && !e.shiftKey && !e.altKey && e.key.toLowerCase() === "f") {
      e.preventDefault();
      openFind();
    }
  };

  // The outline in the details panel: the headings, a moment after typing rests, and a way to each.
  const goToHeading = useCallback((index: number) => {
    const ed = editorRef.current;
    if (modeRef.current === "formatted" && ed && !ed.isDestroyed) {
      const h = outlineFromDoc(ed.state.doc)[index];
      if (!h) return;
      // The cursor at the heading's start, and the heading at the top of the view.
      ed.chain().focus(undefined, { scrollIntoView: false }).setTextSelection(h.pos + 1).run();
      (ed.view.nodeDOM(h.pos) as HTMLElement | null)?.scrollIntoView?.({ block: "start", behavior: "smooth" });
    } else if (modeRef.current === "markdown") {
      const ta = textareaRef.current;
      const h = ta && outlineFromMarkdown(ta.value)[index];
      if (!ta || !h) return;
      const at = ta.value.split("\n").slice(0, h.line).reduce((n, l) => n + l.length + 1, 0);
      ta.focus();
      ta.setSelectionRange(at, at);
      // The text field grows with its text: the pane around it scrolls.
      const lineHeight = parseFloat(getComputedStyle(ta).lineHeight) || 20;
      const scroller = ta.closest<HTMLElement>("[data-note-scroller]");
      if (scroller) {
        const top = scroller.scrollTop + ta.getBoundingClientRect().top - scroller.getBoundingClientRect().top;
        scroller.scrollTo?.({ top: top + h.line * lineHeight - 8, behavior: "smooth" });
      }
    } else {
      const shown = [...(articleRef.current?.querySelectorAll<HTMLElement>("[data-testid='note-body'] :is(h1, h2, h3, h4)") ?? [])].filter((el) => el.textContent?.trim());
      shown[index]?.scrollIntoView?.({ block: "start", behavior: "smooth" });
    }
  }, []);
  useEffect(() => {
    const timer = setTimeout(() => {
      const ed = editorRef.current;
      const headings =
        note.kind === "code" ? [] : mode === "formatted" && ed && !ed.isDestroyed ? outlineFromDoc(ed.state.doc) : outlineFromMarkdown(body);
      useNoteOutlineStore.getState().set(id, { headings: headings.map(({ level, text }) => ({ level, text })), goTo: goToHeading });
    }, OUTLINE_DELAY_MS);
    return () => clearTimeout(timer);
  }, [id, body, mode, generation, note.kind, goToHeading]);
  useEffect(() => () => useNoteOutlineStore.getState().set(id, null), [id]);

  const tag = useNoteTag();
  const hide = useSetNoteHidden();
  const setIcon = useSetNoteIcon();
  const setTemplate = useSetNoteTemplate();
  // The icon picker, open beside the title's icon (or the header's ⋯ when the note has none).
  const [iconPicker, setIconPicker] = useState<HTMLElement | null>(null);
  const iconButton = useRef<HTMLButtonElement>(null);
  const moreButton = useRef<HTMLButtonElement>(null);
  const pickerOpening = useRef(false);
  const trash = useTrashNote();
  const restore = useRestoreNote();
  const tCommon = useTranslations("common");
  /** Delete: to the trash at once, with Undo (a restore) in the notice. */
  const del = async () => {
    const name = title.trim() || note.title;
    // The last change saved first, so the trash holds it (and a save never lands on a trashed note).
    await save();
    trash.mutate(id, {
      onSuccess: () =>
        toast.success(t("deleted", { title: name }), {
          action: { label: tCommon("undo"), onClick: () => restore.mutate(id, { onSuccess: () => onOpenNote(id, "tab") }) },
        }),
    });
  };

  // A note with nothing written in it (a day note, a folder): the notes inside it, to open.
  const showChildren = !body.trim() && mode !== "markdown";
  const { data: children } = useNoteChildren(id, showChildren);

  /** Print (or save as PDF) the note: its title and text as shown, in the browser's print dialog. */
  const printNote = () => {
    const source = articleRef.current?.querySelector(".ProseMirror, [data-testid='note-body'], [data-testid='note-code'], textarea");
    const frame = document.createElement("iframe");
    frame.style.position = "fixed";
    frame.style.width = "0";
    frame.style.height = "0";
    frame.style.border = "0";
    document.body.appendChild(frame);
    const doc = frame.contentDocument;
    if (!doc || !frame.contentWindow) return;
    for (const link of document.querySelectorAll<HTMLLinkElement>('link[rel="stylesheet"]')) {
      const l = doc.createElement("link");
      l.rel = "stylesheet";
      l.href = link.href;
      doc.head.appendChild(l);
    }
    doc.title = title.trim() || note.title;
    const h = doc.createElement("h1");
    h.textContent = doc.title;
    h.style.cssText = "font-size:1.6em;font-weight:600;margin:0 0 1em";
    const wrap = doc.createElement("div");
    wrap.className = "note-body";
    wrap.style.cssText = "font-size:12pt";
    if (source instanceof HTMLTextAreaElement) {
      const pre = doc.createElement("pre");
      pre.textContent = source.value;
      wrap.appendChild(pre);
    } else if (source) {
      wrap.innerHTML = source.innerHTML;
      wrap.querySelectorAll("[contenteditable]").forEach((el) => el.removeAttribute("contenteditable"));
      wrap.querySelectorAll(".note-mermaid-bar").forEach((el) => el.remove());
    }
    doc.body.style.cssText = "margin:2cm;background:#fff;color:#000";
    doc.body.append(h, wrap);
    const go = () => {
      frame.contentWindow?.focus();
      frame.contentWindow?.print();
      setTimeout(() => frame.remove(), 1000);
    };
    // The styles load first (or give up after a moment).
    setTimeout(go, 400);
  };

  const [placeIndex, setPlaceIndex] = useState(0);
  const place = note.places[Math.min(placeIndex, Math.max(0, note.places.length - 1))];
  const path = place?.path ?? [];
  const statusText = phase === "saving" ? t("saving") : phase === "error" ? t("saveFailed") : dirty ? t("unsaved") : t("saved");
  const column = "w-full";

  // The title alone at the top of the text; its dates are in the path bar.
  const titleBlock = (
    <div className="flex items-center gap-2 px-4 pt-3 pb-1" data-testid="note-title-block">
      {note.icon && (
        <button
          ref={iconButton}
          type="button"
          className="shrink-0 rounded-md p-0.5 text-2xl leading-none hover:bg-accent disabled:hover:bg-transparent"
          aria-label={t("changeIcon")}
          title={t("changeIcon")}
          disabled={note.trashed_at !== null}
          onClick={(e) => setIconPicker(e.currentTarget)}
          data-testid="note-title-icon"
        >
          {note.icon}
        </button>
      )}
      <input
        ref={titleRef}
        aria-label={t("noteTitle")}
        className="min-w-0 flex-1 bg-transparent text-2xl font-semibold outline-none placeholder:text-muted-foreground/60"
        value={title}
        placeholder={t("untitled")}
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
            if (!readOnly) focusBody();
          }
        }}
        readOnly={note.trashed_at !== null}
        data-testid="note-title"
      />
    </div>
  );

  return (
    <article ref={articleRef} className="@container/note flex min-h-0 min-w-0 flex-1 flex-col" aria-label={note.title} data-testid="note-editor" onKeyDown={onArticleKey}>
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
      <header className="flex min-h-10 items-center gap-1 border-b border-border px-3 py-1">
        <div className="flex min-w-0 flex-1 flex-wrap items-center gap-1">
          <FileTags tags={note.tags} onRemove={(tg) => tag.mutate({ id, tag: tg.id, on: false })} />
          <TagMenu
            applied={new Set(note.tags.map((tg) => tg.id))}
            onToggle={(tg, on) => tag.mutate({ id, tag: tg.id, on })}
            trigger={
              <Button size="xs" variant="ghost" className="text-muted-foreground" data-testid="note-add-tag">
                <Plus className="size-3" />
                <span className="hidden @sm/note:inline">{t("addTag")}</span>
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
        <span className="hidden shrink-0 text-xs text-muted-foreground @xs/note:inline" aria-live="polite" data-testid="note-status">
          {statusText}
        </span>
        {!readOnly && note.kind !== "code" && (
          <Button size="sm" variant="ghost" aria-pressed={mode === "markdown"} title={t("markdownHint")} onClick={toggleMarkdown} data-testid="note-markdown">
            <Code2 className="size-4" />
            <span className="hidden @md/note:inline">{t("markdown")}</span>
          </Button>
        )}
        {onToggleSidePanel && (
          <Button
            size="icon-sm"
            variant={sidePanelOpen ? "secondary" : "ghost"}
            aria-pressed={sidePanelOpen}
            aria-label={t("sidePanel")}
            title={t("sidePanel")}
            onClick={onToggleSidePanel}
            className="hidden md:inline-flex"
            data-testid="note-side-panel-toggle"
          >
            <PanelRight className="size-4" />
          </Button>
        )}
        <DropdownMenu.Root>
          <DropdownMenu.Trigger asChild>
            <Button ref={moreButton} size="icon-sm" variant="ghost" aria-label={t("more")} title={t("more")} data-testid="note-more">
              <MoreHorizontal className="size-4" />
            </Button>
          </DropdownMenu.Trigger>
          <DropdownMenu.Portal>
            <DropdownMenu.Content
              align="end"
              sideOffset={4}
              className="z-50 min-w-56 rounded-md border border-border bg-popover p-1 shadow-md"
              onCloseAutoFocus={(e) => {
                // The icon picker takes the focus, not the ⋯ button.
                if (!pickerOpening.current) return;
                pickerOpening.current = false;
                e.preventDefault();
              }}
            >
              <DropdownMenu.Item className={menuItem} onSelect={openFind} data-testid="note-find-open">
                <Search className="size-4" />
                <span className="flex-1">{t("findInNote")}</span>
                <kbd className="text-xs text-muted-foreground">Ctrl+F</kbd>
              </DropdownMenu.Item>
              {note.day && (
                <DropdownMenu.Item className={menuItem} onSelect={() => openDayInCalendar(note.day!)} data-testid="note-open-in-calendar">
                  <CalendarDays className="size-4" />
                  {t("openInCalendar")}
                </DropdownMenu.Item>
              )}
              <DropdownMenu.Item className={menuItem} onSelect={() => onShowInfo?.("attachments")}>
                <Paperclip className="size-4" />
                {t("attachments")}
              </DropdownMenu.Item>
              <DropdownMenu.Item className={menuItem} onSelect={() => onShowInfo?.("revisions")}>
                <History className="size-4" />
                {t("revisions")}
              </DropdownMenu.Item>
              <DropdownMenu.Separator className="my-1 h-px bg-border" />
              <DropdownMenu.Item className={menuItem} onSelect={() => exportNotes(id, `${note.title}.zip`)}>
                <Download className="size-4" />
                {t("export")}
              </DropdownMenu.Item>
              <DropdownMenu.Item className={menuItem} onSelect={printNote} data-testid="note-print">
                <Printer className="size-4" />
                {t("print")}
              </DropdownMenu.Item>
              <DropdownMenu.CheckboxItem className={menuItem} checked={note.hidden} onCheckedChange={(on) => hide.mutate({ id, hidden: on === true })}>
                <EyeOff className="size-4" />
                <span className="flex-1">{t("hiddenFromAgents")}</span>
                <DropdownMenu.ItemIndicator>
                  <Check className="size-4" />
                </DropdownMenu.ItemIndicator>
              </DropdownMenu.CheckboxItem>
              {note.trashed_at === null && (
                <>
                  <DropdownMenu.Separator className="my-1 h-px bg-border" />
                  <DropdownMenu.Item
                    className={menuItem}
                    onSelect={() => {
                      pickerOpening.current = true;
                      setIconPicker(iconButton.current ?? moreButton.current);
                    }}
                    data-testid="note-set-icon"
                  >
                    <SmilePlus className="size-4" />
                    {note.icon ? t("changeIcon") : t("setIcon")}
                  </DropdownMenu.Item>
                  {note.icon && (
                    <DropdownMenu.Item className={menuItem} onSelect={() => setIcon.mutate({ id, icon: null })} data-testid="note-remove-icon">
                      <X className="size-4" />
                      {t("removeIcon")}
                    </DropdownMenu.Item>
                  )}
                  <DropdownMenu.CheckboxItem
                    className={menuItem}
                    checked={note.template}
                    onCheckedChange={(on) => setTemplate.mutate({ id, template: on === true })}
                    data-testid="note-template"
                  >
                    <LayoutTemplate className="size-4" />
                    <span className="flex-1">{t("useAsTemplate")}</span>
                    <DropdownMenu.ItemIndicator>
                      <Check className="size-4" />
                    </DropdownMenu.ItemIndicator>
                  </DropdownMenu.CheckboxItem>
                  {note.template && (
                    <DropdownMenu.CheckboxItem
                      className={menuItem}
                      checked={note.day_template}
                      onCheckedChange={(on) => setTemplate.mutate({ id, day: on === true })}
                      title={t("dayTemplateHint")}
                      data-testid="note-day-template"
                    >
                      <CalendarCheck className="size-4" />
                      <span className="flex-1">{t("dayTemplate")}</span>
                      <DropdownMenu.ItemIndicator>
                        <Check className="size-4" />
                      </DropdownMenu.ItemIndicator>
                    </DropdownMenu.CheckboxItem>
                  )}
                </>
              )}
              {note.trashed_at === null && (
                <>
                  <DropdownMenu.Separator className="my-1 h-px bg-border" />
                  <DropdownMenu.Item className={cn(menuItem, "text-destructive")} onSelect={() => void del()} data-testid="note-delete">
                    <Trash2 className="size-4" />
                    {t("delete")}
                  </DropdownMenu.Item>
                </>
              )}
            </DropdownMenu.Content>
          </DropdownMenu.Portal>
        </DropdownMenu.Root>
      </header>
      {find && (
        <div className="flex items-center gap-1 border-b border-border px-3 py-1" role="search" data-testid="note-find">
          <Search className="size-4 shrink-0 text-muted-foreground" aria-hidden />
          <input
            ref={findInput}
            className="h-7 min-w-0 flex-1 bg-transparent text-sm outline-none"
            placeholder={t("findInNote")}
            aria-label={t("findInNote")}
            value={find.query}
            onChange={(e) => runFind(e.target.value, 0)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                e.preventDefault();
                runFind(find.query, find.current + (e.shiftKey ? -1 : 1));
              } else if (e.key === "Escape") {
                e.preventDefault();
                closeFind();
              }
            }}
            data-testid="note-find-input"
          />
          <span className="shrink-0 text-xs text-muted-foreground" data-testid="note-find-count">
            {find.query ? t("findCount", { current: find.count ? find.current + 1 : 0, count: find.count }) : ""}
          </span>
          <Button size="icon-sm" variant="ghost" aria-label={t("findPrevious")} onClick={() => runFind(find.query, find.current - 1)} disabled={!find.count}>
            <ChevronUp className="size-4" />
          </Button>
          <Button size="icon-sm" variant="ghost" aria-label={t("findNext")} onClick={() => runFind(find.query, find.current + 1)} disabled={!find.count}>
            <ChevronDown className="size-4" />
          </Button>
          <Button size="icon-sm" variant="ghost" aria-label={t("findClose")} onClick={closeFind}>
            <X className="size-4" />
          </Button>
        </div>
      )}
      {unrendered && (
        <p className="flex items-center gap-2 border-b border-border bg-muted/50 px-4 py-2 text-sm text-muted-foreground" data-testid="note-unrendered">
          <Shapes className="size-4 shrink-0" aria-hidden />
          {t("unrendered", { type: note.source_type })}
        </p>
      )}
      <div className="flex min-h-0 flex-1 flex-col">
        {mode === "formatted" ? (
          <RichTextEditor
            key={generation}
            content={editorHtml}
            onChange={noop}
            notes={notesOptions}
            onImageUpload={uploadImage}
            imageSources={files.imageSources}
            pickedImage={files.pickedImage}
            placeholder={t("placeholder")}
            className="min-h-0 flex-1"
            header={titleBlock}
            bodyClassName={cn(column, "pb-16")}
          />
        ) : (
          <div className="min-h-0 flex-1 overflow-y-auto" data-note-scroller>
            <div className={cn(column, "flex min-h-full flex-col pb-8")}>
              {titleBlock}
              {mode === "markdown" ? (
                <textarea
                  ref={textareaRef}
                  aria-label={note.kind === "code" ? t("code") : t("markdownText")}
                  className="block min-h-64 w-full flex-1 resize-none bg-transparent px-4 py-3 font-mono text-[13px] outline-none"
                  value={body}
                  spellCheck={note.kind !== "code"}
                  onChange={(e) => {
                    setBody(e.target.value);
                    typed();
                  }}
                  data-testid="note-markdown-text"
                />
              ) : note.kind === "code" ? (
                <pre className="m-4 overflow-x-auto rounded-md bg-muted p-3 text-xs" data-testid="note-code">
                  <code>{body}</code>
                </pre>
              ) : (
                <NoteBody markdown={body} onOpenNote={onOpenNote} onOpenFile={setViewing} className="px-4 py-3" />
              )}
            </div>
          </div>
        )}
      </div>
      {showChildren && children && children.length > 0 && (
        <nav className="max-h-[40%] shrink-0 overflow-y-auto border-t border-border px-4 py-2" aria-label={t("notesInside")} data-testid="note-children">
          <h3 className="mb-1 text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("notesInside")}</h3>
          <ul className="m-0 flex list-none flex-wrap gap-1.5 p-0">
            {children.map((c) => (
              <li key={c.entry_id}>
                <button
                  type="button"
                  className="flex max-w-64 items-center gap-1.5 rounded-md border border-border px-2 py-1 text-sm hover:bg-accent"
                  {...openNoteProps((how) => onOpenNote(c.note_id, how))}
                  data-testid="note-child"
                >
                  <NoteIcon icon={c.icon} fallback={NotebookText} className="size-3.5" />
                  <span className="truncate">{c.prefix ? `${c.prefix} ${c.title}` : c.title}</span>
                </button>
              </li>
            ))}
          </ul>
        </nav>
      )}
      <footer className="flex min-h-9 items-center gap-1 border-t border-border px-2 text-xs text-muted-foreground" data-testid="note-path-bar">
        <nav aria-label={t("path")} className="flex min-w-0 flex-1 items-center gap-0.5 overflow-hidden">
          <button type="button" className="shrink-0 rounded p-1 hover:bg-accent hover:text-foreground" onClick={onHome} aria-label={t("top")} title={t("top")} data-testid="note-path-home">
            <Home className="size-3.5" />
          </button>
          {path.map((c) => (
            <span key={c.id} className="flex min-w-0 items-center gap-0.5">
              <ChevronRight className="size-3 shrink-0" aria-hidden />
              <button type="button" className="flex min-w-0 items-center gap-1 rounded px-1 hover:bg-accent hover:text-foreground" onClick={() => onOpenNote(c.id)} data-testid="note-path-crumb">
                {c.icon && <NoteIcon icon={c.icon} className="size-3.5" />}
                <span className="truncate">{c.title}</span>
              </button>
            </span>
          ))}
          <ChevronRight className="size-3 shrink-0" aria-hidden />
          <span className="flex min-w-0 items-center gap-1 px-1 font-medium text-foreground" aria-current="page">
            <NoteIcon icon={note.icon} fallback={noteKindIcon(note)} className="size-3.5" />
            <span className="truncate">{title.trim() || note.title}</span>
          </span>
        </nav>
        {note.places.length > 1 && (
          <DropdownMenu.Root>
            <DropdownMenu.Trigger asChild>
              <button type="button" className="flex shrink-0 items-center gap-1 rounded px-1.5 py-1 hover:bg-accent hover:text-foreground" data-testid="note-paths">
                {t("pathCount", { count: note.places.length })}
                <ChevronDown className="size-3" />
              </button>
            </DropdownMenu.Trigger>
            <DropdownMenu.Portal>
              <DropdownMenu.Content align="end" sideOffset={4} className="z-50 max-w-96 rounded-md border border-border bg-popover p-1 shadow-md">
                {note.places.map((p, i) => (
                  <DropdownMenu.Item key={p.entry_id} className={cn(menuItem, i === placeIndex && "font-semibold")} onSelect={() => setPlaceIndex(i)}>
                    <span className="truncate">{[t("top"), ...p.path.map((c) => c.title)].join(" › ")}</span>
                  </DropdownMenu.Item>
                ))}
              </DropdownMenu.Content>
            </DropdownMenu.Portal>
          </DropdownMenu.Root>
        )}
        {/* When it was made and changed: short, the full date and time as a tooltip; on a phone the bar has no room. */}
        <span className="hidden shrink-0 items-center gap-1 px-1 @lg/note:flex" data-testid="note-dates">
          <span className="hidden @3xl/note:inline" title={fullDateTime(note.created_at)} data-testid="note-created">
            {t("createdOn", { date: shortDate(note.created_at) })}
          </span>
          <span className="hidden @3xl/note:inline" aria-hidden>
            ·
          </span>
          <span title={fullDateTime(note.modified_at)} data-testid="note-modified">
            {t("modifiedOn", { date: shortDate(note.modified_at) })}
          </span>
        </span>
        <button type="button" className="flex shrink-0 items-center gap-1 rounded px-1.5 py-1 hover:bg-accent hover:text-foreground" onClick={onToggleInfo} data-testid="note-tag-count">
          <Tags className="size-3.5" aria-hidden />
          <span className="hidden @md/note:inline">{t("tagAttributeCount", { tags: note.tags.length, attributes: note.attributes.length })}</span>
        </button>
        <Button size="icon-sm" variant={infoOpen ? "secondary" : "ghost"} aria-pressed={infoOpen} aria-label={t("info")} title={t("info")} onClick={onToggleInfo} data-testid="note-info-toggle">
          <Info className="size-4" />
        </Button>
      </footer>
      {files.dialog}
      {viewing && <NoteFileViewer target={viewing} attachments={note.attachments} onClose={closeViewer} />}
      {iconPicker && <NoteIconPicker anchor={iconPicker} onPick={(icon) => setIcon.mutate({ id, icon })} onClose={() => setIconPicker(null)} />}
    </article>
  );
}

/**
 * The toolbar with the "open" chip for the link the cursor is in, and the
 * slash menu (with its Link to a note picker).
 */
function NoteToolbarWithLink({
  editor,
  parts,
  onOpen,
  onInsertFile,
}: {
  editor: Editor;
  parts: Parameters<NonNullable<NotesEditorOptions["toolbar"]>>[1];
  onOpen: (t: LinkTarget) => void;
  onInsertFile: (() => void) | null;
}) {
  const t = useTranslations("notes.editor");
  const tc = useTranslations("notes.capture");
  const [target, setTarget] = useState<LinkTarget | null>(null);
  const [linking, setLinking] = useState(false);
  const titles = useNoteTitles(linking).data;
  const onLinkNote = useCallback(() => setLinking(true), []);
  const slashItems = useSlashItems({ onLinkNote, onImage: parts.pickImage });
  /** The note picked goes in as `[[Title]]`; by its id when another note has that title (case aside). */
  const insertLink = (id: string) => {
    setLinking(false);
    const note = titles?.find((n) => n.id === id);
    if (!note || editor.isDestroyed) return;
    const lower = note.title.toLocaleLowerCase();
    const clash = titles!.some((n) => n.id !== id && n.title.toLocaleLowerCase() === lower);
    const label = note.title.replace(/[[\]|\n]/g, " ").trim();
    const text = clash || !label ? `[[${id}|${label || id}]]` : `[[${label}]]`;
    editor.chain().focus().insertContent({ type: "text", text }).run();
  };
  useEffect(() => {
    const update = () => {
      const { selection } = editor.state;
      setTarget(selection.empty ? linkTargetAt(editor.state, selection.from) : null);
    };
    editor.on("selectionUpdate", update);
    editor.on("update", update);
    return () => {
      editor.off("selectionUpdate", update);
      editor.off("update", update);
    };
  }, [editor]);
  const label = !target
    ? ""
    : "wiki" in target
      ? t("openNamed", { name: target.wiki })
      : target.href.startsWith("note:")
        ? t("openNote")
        : target.href.startsWith("attachment:")
          ? t("openAttachment")
          : target.href.startsWith("files:")
            ? t("openFile")
            : target.href.startsWith("mid:")
              ? tc("openEmail")
              : t("openNamed", { name: target.href.replace(/^(https?:\/\/|mailto:)/, "").slice(0, 40) });
  return (
    <>
      <NoteToolbar editor={editor} parts={parts} openLink={target ? { label, open: () => onOpen(target) } : null} onInsertFile={onInsertFile} />
      <SlashMenu editor={editor} items={slashItems} />
      {linking && (
        <NoteJumpDialog
          purpose="link"
          onOpen={insertLink}
          onClose={() => {
            setLinking(false);
            editor.commands.focus();
          }}
        />
      )}
    </>
  );
}

const noop = () => {};

export const menuItem =
  "flex cursor-pointer items-center gap-2 rounded px-2 py-1.5 text-sm outline-none data-[highlighted]:bg-accent data-[disabled]:pointer-events-none data-[disabled]:opacity-50";

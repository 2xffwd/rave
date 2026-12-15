"use client";

/**
 * The document editor of Files (issue #79, beta): ArtCraft's apps in a
 * frame from their own origin (OFFICE_EDITOR_URL, the rave-office image),
 * behind its bridge page (deploy/office/bridge.html). Rave and the bridge
 * talk with postMessage, the origin checked both ways:
 *
 *   bridge -> Rave  ready {formats} | loaded | dirty {dirty} | save {bytes, name} | failed {reason} | blocked {url}
 *   Rave -> bridge  open {name, bytes, readOnly, format} | save | saved {etag} | conflict | theme {theme}
 *
 * A file of My files is saved as a new version with If-Match (the version
 * opened); a save based on an older version is kept by the server as a
 * conflict version (412) and the user chooses what is current. Unsaved
 * changes are saved every 30 s and on close, and with Cmd/Ctrl+S; the
 * autosaves of one session take each other's place (one version for the
 * session, not one every 30 s), a save the user asks for is kept. Saves run
 * one at a time, the latest bytes waiting while one is on its way. A file
 * the editor saves in another format (.doc as .docx, a GIF as PNG) goes
 * to a new file next to the original, which then takes the later saves;
 * the original is never overwritten with bytes of another format. `format`
 * (lib/editors.ts, from deploy/office/formats.json) tells the bridge which
 * format to save in; the status line says beforehand when that is another
 * one. A format the editor cannot write back opens read-only.
 *
 * A mail attachment opens as a temporary copy: Save asks where it goes,
 * My files (then later saves are versions of that file) or a new draft.
 */

import { useCallback, useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { AlertTriangle, Download, Loader2, Lock, Save, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useDemo } from "@/components/shared/DemoLocked";
import { choose } from "@/components/ui/AlertDialog";
import { fileForEditing, invalidateFiles, saveFileVersion, uploadFileTo } from "@/hooks/useFiles";
import { apiBytes, apiGet } from "@/lib/api";
import { errorMessage } from "@/lib/apiErrors";
import { AUTOSAVE_MS, SAVE_TIMEOUT_MS, extOf, isExperimental, needsFormatsBridge, saveFormatOf, savedAs } from "@/lib/editors";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { attachSharedFiles } from "@/hooks/useShareLaunch";
import { useComposeStore } from "@/stores/useComposeStore";
import { sourceName, useEditorStore, type EditorSession } from "@/stores/useEditorStore";
import { useUiStore } from "@/stores/useUiStore";
import type { FileDetailResponse, FileEntry } from "@/types/files";
import type { Identity } from "@/types/identity";
import { SaveEditedDialog } from "./SaveEditedDialog";

type Status = "starting" | "loading" | "ready" | "saving" | "error";

/**
 * What the editor handed over: the bytes, the bridge's name for them, and
 * how many `dirty` signals had come when they left (a later one: changes the
 * bytes do not hold).
 */
type Saved = { bytes: ArrayBuffer; name?: string; seq: number };

type StoreResult = "saved" | "conflict" | "failed";

/** What started a close: the Close button, or opening another file in its place (useEditFile). */
type CloseVia = "close-button" | "open-other";
type StoreOptions = { over?: string; autosave?: boolean };

/** The file of My files that saves go to (changes when a save made a new file). */
type Target = { id: number; etag: string; name: string; mime: string; parentId: number | null; original: boolean };

const targetOf = (f: FileEntry, original: boolean): Target => ({ id: f.id, etag: f.etag, name: f.name, mime: f.mime, parentId: f.parent_id, original });

function originOf(url: string): string {
  try {
    return new URL(url).origin;
  } catch {
    return "";
  }
}

/** An ArrayBuffer (from any realm: posted messages are cloned into this one, test doubles may not be). */
const isBuffer = (x: unknown): x is ArrayBuffer => Object.prototype.toString.call(x) === "[object ArrayBuffer]";

const themeNow = () => (typeof document !== "undefined" && document.documentElement.classList.contains("dark") ? "dark" : "light");

export function EditorFrame({
  session,
  editorUrl,
  inline,
  hidden = false,
}: {
  session: EditorSession;
  editorUrl: string;
  /** Fill the content area beside the rail (desktop) instead of the whole screen. */
  inline: boolean;
  /** Another view is shown: kept running (autosave too), out of sight. */
  hidden?: boolean;
}) {
  const t = useTranslations("files.editor");
  const tc = useTranslations("common");
  const qc = useQueryClient();
  const { source, editor } = session;
  const origin = originOf(editorUrl);
  const name = sourceName(source);
  // The format it is saved in (null: the editor cannot write it, read-only).
  const saveFormat = saveFormatOf(name);
  // The public demo opens every file read-only (its server refuses the
  // saves too: the apps themselves may ignore `readOnly`).
  const demo = useDemo();
  const readOnly = saveFormat === null || demo;
  // For the bridge's messages (their handler is made once per session).
  const readOnlyRef = useRef(readOnly);
  useEffect(() => {
    readOnlyRef.current = readOnly;
  }, [readOnly]);

  const frame = useRef<HTMLIFrameElement>(null);
  const [status, setStatus] = useState<Status>("starting");
  const [error, setError] = useState<string | null>(null);
  const [dirty, setDirtyState] = useState(false);
  const [savedAt, setSavedAt] = useState<number | null>(null);
  const [conflict, setConflictState] = useState<{ etag: string } | null>(null);
  const [savingCopy, setSavingCopy] = useState<File | null>(null);
  // Saves go to this file; an attachment has none until it is saved to Files.
  const [target, setTargetState] = useState<Target | null>(source.kind === "file" ? targetOf(source.file, true) : null);

  // The message handler and the timers read these.
  const targetRef = useRef(target);
  const dirtyRef = useRef(false);
  const conflictRef = useRef<{ etag: string } | null>(null);
  const statusRef = useRef<Status>("starting");
  const busy = useRef(false);
  const waiting = useRef<((s: Saved) => void) | null>(null);
  const asked = useRef<Promise<Saved> | null>(null);
  // Changes signalled so far, and how many there were at the conflict.
  const dirtySeq = useRef(0);
  const conflictSeq = useRef(0);
  // The etag of this session's own last autosave: the next save may take its place.
  const replaceable = useRef<string | null>(null);
  // The save on its way, and the one waiting for it (latest bytes win).
  const running = useRef<Promise<StoreResult> | null>(null);
  const queued = useRef<{ saved: Saved; opts: StoreOptions; promise: Promise<StoreResult> } | null>(null);
  const inflight = useRef<Promise<boolean> | null>(null);
  // The close flow running (a second Close joins it instead of asking again).
  const closing = useRef<Promise<boolean> | null>(null);
  // The questions this editor asks are withdrawn when it goes away, so none
  // is left on screen (or answered later) for an editor that has closed.
  const questionsRef = useRef<AbortController>(new AbortController());
  useEffect(() => {
    // Made here (not once): a remount in development runs this again.
    const c = new AbortController();
    questionsRef.current = c;
    return () => c.abort();
  }, []);
  const setTarget = (v: Target | null) => {
    targetRef.current = v;
    setTargetState(v);
  };
  const setDirty = (v: boolean) => {
    dirtyRef.current = v;
    setDirtyState(v);
  };
  const setConflict = (v: { etag: string } | null) => {
    conflictRef.current = v;
    setConflictState(v);
  };
  const setStatusBoth = (s: Status) => {
    statusRef.current = s;
    setStatus(s);
  };

  /**
   * Diagnostics in the console (no file names or content): which control or
   * code path saved or started closing, to find why the close question once
   * came up on Save (PhotoCraft, 2026-12-15).
   */
  const trace = (what: string, via: string, ev?: React.MouseEvent) => {
    if (process.env.NODE_ENV === "test") return;
    const click = ev ? { trusted: ev.isTrusted, clicks: ev.detail, button: ev.button, pointer: (ev.nativeEvent as PointerEvent).pointerType ?? "", target: (ev.target as Element | null)?.closest?.("[data-testid]")?.getAttribute("data-testid") ?? "" } : undefined;
    const state = { app: editor.app, status: statusRef.current, dirty: dirtyRef.current, conflict: !!conflictRef.current, closing: !!closing.current, saving: !!inflight.current, msSinceSave: lastSave.current ? Math.round(performance.now() - lastSave.current) : null };
    if (what === "save") lastSave.current = performance.now();
    // One line of JSON, easy to copy from the console; the caller's stack where another file was opened.
    const stack = via === "open-other" ? ` ${new Error("close caller").stack ?? ""}` : "";
    console.info(`[editor] ${what} via ${via} ${JSON.stringify({ ...state, ...(click ? { click } : {}) })}${stack}`);
  };
  const lastSave = useRef(0);

  const post = useCallback((msg: Record<string, unknown>, transfer: Transferable[] = []) => {
    frame.current?.contentWindow?.postMessage(msg, origin, transfer);
  }, [origin]);

  /** Ask the editor for the document as it is now (one request at a time). */
  const requestBytes = useCallback((): Promise<Saved> => {
    if (asked.current) return asked.current;
    const p = new Promise<Saved>((resolve, reject) => {
      const timer = setTimeout(() => {
        waiting.current = null;
        reject(new Error(t("noAnswer")));
      }, SAVE_TIMEOUT_MS);
      waiting.current = (s) => {
        clearTimeout(timer);
        resolve(s);
      };
      post({ rave: "save" });
    });
    asked.current = p;
    const done = () => {
      if (asked.current === p) asked.current = null;
    };
    p.then(done, done);
    return p;
  }, [post, t]);

  /** Store bytes in My files: a version of the target, or a new file when the format changed. */
  const storeOnce = useCallback(
    async (saved: Saved, { over, autosave = false }: StoreOptions): Promise<StoreResult> => {
      const to = targetRef.current;
      if (!to) return "failed";
      const out = savedAs(to.name, to.mime, saved.name);
      busy.current = true;
      setStatusBoth("saving");
      try {
        if (out.changed && to.original) {
          // Never the .doc's bytes replaced with a .docx: a new file beside it.
          const f = await uploadFileTo(to.parentId, new File([saved.bytes], out.filename, { type: out.contentType }));
          setTarget(targetOf(f, false));
          replaceable.current = null;
          toast.success(t("savedAsNew", { name: f.name }));
        } else {
          const base = over ?? to.etag;
          // In place of this session's previous autosave (the server checks it still may).
          const replace = over === undefined && replaceable.current !== null && replaceable.current === base;
          const r = await saveFileVersion(to.id, base, new Blob([saved.bytes], { type: to.mime || out.contentType }), { replace });
          if (!r.ok) {
            // Kept by the server as a conflict version; nothing was overwritten.
            conflictSeq.current = saved.seq;
            replaceable.current = null;
            setConflict({ etag: r.conflict.etag });
            post({ rave: "conflict" });
            invalidateFiles(qc);
            return "conflict";
          }
          setTarget({ ...to, etag: r.file.etag });
          // A save the user asked for is kept; an autosave may be replaced by the next save.
          replaceable.current = autosave ? r.file.etag : null;
        }
        setConflict(null);
        // Changes signalled while the bytes were on their way are still unsaved.
        if (dirtySeq.current === saved.seq) setDirty(false);
        setSavedAt(Date.now());
        post({ rave: "saved", etag: targetRef.current?.etag ?? "" });
        invalidateFiles(qc);
        return "saved";
      } catch (e) {
        toast.error(t("saveFailed", { error: errorMessage(e) }));
        return "failed";
      } finally {
        busy.current = false;
        setStatusBoth("ready");
      }
    },
    [post, qc, t],
  );

  /**
   * Saves one at a time: a save while another is on its way waits for it
   * (then based on the etag that one left), and of several waiting only the
   * latest bytes go. Two saves never carry the same If-Match, which would
   * make the second a false conflict.
   */
  const store = useCallback(
    (saved: Saved, opts: StoreOptions = {}): Promise<StoreResult> => {
      const run = (sv: Saved, o: StoreOptions) => {
        const p = storeOnce(sv, o).finally(() => {
          if (running.current === p) running.current = null;
        });
        running.current = p;
        return p;
      };
      if (!running.current) return run(saved, opts);
      const q = queued.current;
      if (q) {
        q.saved = saved;
        // A save the user asked for stays one, whatever else joined it.
        q.opts = { over: opts.over ?? q.opts.over, autosave: !!q.opts.autosave && !!opts.autosave };
        return q.promise;
      }
      const entry = { saved, opts } as { saved: Saved; opts: StoreOptions; promise: Promise<StoreResult> };
      entry.promise = running.current.then(() => {
        queued.current = null;
        return run(entry.saved, entry.opts);
      });
      queued.current = entry;
      return entry.promise;
    },
    [storeOnce],
  );

  /** A copy as a File, named as it leaves the editor. */
  const asFile = useCallback(
    (saved: Saved) => {
      const base = targetRef.current ?? { name, mime: source.kind === "attachment" ? source.contentType : "" };
      const out = savedAs(base.name, base.mime, saved.name);
      return new File([saved.bytes], out.filename, { type: out.contentType || "application/octet-stream" });
    },
    [name, source],
  );

  /** An attachment's copy (no file of its own yet): where should it go? */
  const askWhere = useCallback(
    async (saved: Saved): Promise<boolean> => {
      const where = await choose<"files" | "draft">({
        signal: questionsRef.current.signal,
        title: t("saveCopyTitle"),
        message: t("saveCopyText", { name }),
        choices: [
          { value: "draft", label: t("attachToDraft") },
          { value: "files", label: t("saveToFiles") },
        ],
      });
      if (where === "files") {
        setSavingCopy(asFile(saved));
        return false;
      }
      if (where === "draft") {
        try {
          useComposeStore.getState().openCompose();
          await attachSharedFiles([asFile(saved)]);
          setDirty(false);
          useEditorStore.getState().close();
          return true;
        } catch (e) {
          toast.error(errorMessage(e));
        }
      }
      return false;
    },
    [asFile, name, t],
  );

  /**
   * Save now: to the file, or (an attachment) ask where. While a save is
   * being asked for, a second one (Cmd+S twice) joins it.
   */
  const saveNow = useCallback(
    (autosave = false): Promise<boolean> => {
      if (inflight.current) return inflight.current;
      if (statusRef.current !== "ready" && statusRef.current !== "saving") return Promise.resolve(false);
      const p = (async () => {
        let saved: Saved;
        try {
          saved = await requestBytes();
        } catch (e) {
          toast.error(errorMessage(e));
          return false;
        }
        if (!targetRef.current) {
          post({ rave: "saved", etag: "" });
          return askWhere(saved);
        }
        return (await store(saved, { autosave })) === "saved";
      })();
      inflight.current = p;
      const done = () => {
        if (inflight.current === p) inflight.current = null;
      };
      p.then(done, done);
      return p;
    },
    [askWhere, post, requestBytes, store],
  );

  // The bridge.
  useEffect(() => {
    const started = performance.now();
    const onMessage = async (ev: MessageEvent) => {
      if (!origin || ev.origin !== origin || ev.source !== frame.current?.contentWindow) return;
      const d = ev.data as { rave?: string; bytes?: unknown; name?: unknown; dirty?: unknown; reason?: unknown };
      if (!d || typeof d.rave !== "string") return;
      switch (d.rave) {
        case "ready": {
          // An older rave-office saves only the first formats in the right one.
          if ((d as { formats?: unknown }).formats === undefined && needsFormatsBridge(name)) {
            setStatusBoth("error");
            setError(t("officeTooOld", { ext: extOf(name) }));
            break;
          }
          setStatusBoth("loading");
          try {
            let bytes: ArrayBuffer;
            if (source.kind === "file") {
              const got = await fileForEditing(source.file.id);
              bytes = got.bytes;
              const to = targetRef.current;
              if (to && got.etag) setTarget({ ...to, etag: got.etag });
            } else {
              const path = `/messages/${encodeURIComponent(source.folderId)}/${source.uid}/attachments/${encodeURIComponent(source.attachmentId)}`;
              bytes = (await apiBytes(path)).bytes;
            }
            post({ rave: "open", name, bytes, readOnly: readOnlyRef.current, ...(saveFormat ? { format: saveFormat } : {}) }, [bytes]);
          } catch (e) {
            setStatusBoth("error");
            setError(errorMessage(e));
          }
          break;
        }
        case "loaded":
          setStatusBoth("ready");
          if (process.env.NODE_ENV !== "test") console.info(`[editor] ${editor.app} opened in ${Math.round(performance.now() - started)} ms`);
          break;
        case "dirty":
          if (d.dirty === true) dirtySeq.current += 1;
          setDirty(d.dirty === true);
          break;
        case "save": {
          if (!isBuffer(d.bytes) || readOnlyRef.current) return;
          const saved: Saved = { bytes: d.bytes, name: typeof d.name === "string" ? d.name : undefined, seq: dirtySeq.current };
          const resolve = waiting.current;
          waiting.current = null;
          if (resolve) {
            resolve(saved);
          } else if (targetRef.current) {
            // Save in the editor itself (its button, or Cmd+S inside it).
            void store(saved);
          } else {
            post({ rave: "saved", etag: "" });
            void askWhere(saved);
          }
          break;
        }
        case "blocked":
          // A community (Discord) link the bridge kept from opening (rave-office W2).
          toast.info(t("linkBlocked"));
          break;
        case "failed":
          if (statusRef.current === "starting" || statusRef.current === "loading") {
            setStatusBoth("error");
            setError(typeof d.reason === "string" ? d.reason : t("failed"));
          } else {
            toast.error(typeof d.reason === "string" ? d.reason : t("failed"));
          }
          break;
      }
    };
    window.addEventListener("message", onMessage);
    return () => window.removeEventListener("message", onMessage);
    // One bridge per session (key): its first `ready` opens the file.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [session.key, origin]);

  // Autosave while there are unsaved changes (a file of My files, no conflict open).
  useEffect(() => {
    const timer = setInterval(() => {
      if (!readOnly && dirtyRef.current && targetRef.current && !conflictRef.current && !busy.current && statusRef.current === "ready") void saveNow(true);
    }, AUTOSAVE_MS);
    return () => clearInterval(timer);
  }, [readOnly, saveNow]);

  // Cmd/Ctrl+S in Rave (inside the frame the editor's own Save does it).
  useEffect(() => {
    if (hidden) return;
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && !e.altKey && e.key.toLowerCase() === "s") {
        e.preventDefault();
        if (!readOnly) void saveNow();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [hidden, readOnly, saveNow]);

  // Leaving the page with unsaved changes: the browser asks.
  useEffect(() => {
    const onUnload = (e: BeforeUnloadEvent) => {
      if (dirtyRef.current) e.preventDefault();
    };
    window.addEventListener("beforeunload", onUnload);
    return () => window.removeEventListener("beforeunload", onUnload);
  }, []);

  // The theme follows Rave's.
  useEffect(() => {
    let last = themeNow();
    const obs = new MutationObserver(() => {
      const now = themeNow();
      if (now !== last) {
        last = now;
        post({ rave: "theme", theme: now });
      }
    });
    obs.observe(document.documentElement, { attributes: true, attributeFilter: ["class"] });
    return () => obs.disconnect();
  }, [post]);

  const download = async () => {
    try {
      const saved = await requestBytes();
      // The editor's Save waits for an answer; what Rave keeps is unchanged.
      post({ rave: "saved", etag: targetRef.current?.etag ?? "" });
      const f = asFile(saved);
      const url = URL.createObjectURL(f);
      const a = document.createElement("a");
      a.href = url;
      a.download = f.name;
      a.click();
      setTimeout(() => URL.revokeObjectURL(url), 10_000);
    } catch (e) {
      toast.error(errorMessage(e));
    }
  };

  /**
   * With a conflict open: changes made after it are in no version yet. Ask
   * whether to keep them as another conflict version; true when nothing is
   * left to lose (kept, none, or the user chose to drop them).
   */
  const settleConflict = async (): Promise<boolean> => {
    const changed = !editor.dirtySignal || dirtySeq.current !== conflictSeq.current;
    if (!changed) return true;
    const what = await choose<"keep" | "discard">({
      signal: questionsRef.current.signal,
      title: t("closeUnsavedTitle"),
      message: t("closeConflictText"),
      choices: [
        { value: "discard", label: t("closeWithout"), destructive: true },
        { value: "keep", label: t("closeKeepConflict") },
      ],
    });
    if (what === "discard") return true;
    if (what !== "keep") return false;
    try {
      // Based on the version opened, as the first one: kept as a conflict version.
      return (await store(await requestBytes())) !== "failed";
    } catch (e) {
      toast.error(errorMessage(e));
      return false;
    }
  };

  /**
   * Close, saving first or asking; true when closed. One close flow at a
   * time: Close pressed again, or another file opened, while it asks or
   * saves joins it (two of them asked twice, and the second question stayed
   * after the editor had closed).
   */
  const close = (via: CloseVia, ev?: React.MouseEvent): Promise<boolean> => {
    trace("close", via, ev);
    if (closing.current) return closing.current;
    const p = closeFlow();
    closing.current = p;
    const done = () => {
      if (closing.current === p) closing.current = null;
    };
    p.then(done, done);
    return p;
  };

  const closeFlow = async (): Promise<boolean> => {
    const close = () => {
      // This session only: never another one opened meanwhile.
      if (useEditorStore.getState().session?.key === session.key) useEditorStore.getState().close();
      return true;
    };
    if (readOnly || (statusRef.current !== "ready" && statusRef.current !== "saving")) return close();
    const unknown = !editor.dirtySignal;
    if (targetRef.current) {
      // A conflict is kept already; what changed since is asked about.
      if (conflictRef.current) return (await settleConflict()) && close();
      if (dirtyRef.current) {
        if (await saveNow()) return close();
        const leave = await choose({ signal: questionsRef.current.signal, title: t("closeUnsavedTitle"), message: t("closeUnsavedText"), choices: [{ value: true, label: t("closeWithout"), destructive: true }] });
        return leave ? close() : false;
      }
      if (unknown) {
        trace("close question (no dirty signal)", "asked");
        const what = await choose<"save" | "discard">({
          signal: questionsRef.current.signal,
          title: t("closeUnsavedTitle"),
          message: t("closeUnknownText"),
          choices: [
            { value: "discard", label: t("closeWithout"), destructive: true },
            { value: "save", label: tc("save") },
          ],
        });
        return what === "discard" || (what === "save" && (await saveNow())) ? close() : false;
      }
      // A save on its way finishes first.
      if (running.current) await running.current;
      return close();
    }
    // A mail attachment's copy.
    if (!dirtyRef.current && !unknown) return close();
    const what = await choose<"save" | "discard">({
      signal: questionsRef.current.signal,
      title: t("closeUnsavedTitle"),
      message: t("closeCopyText"),
      choices: [
        { value: "discard", label: t("closeWithout"), destructive: true },
        { value: "save", label: tc("save") },
      ],
    });
    if (what === "discard") return close();
    // Saved to a draft closes by itself; to Files opens the folder dialog.
    if (what === "save") void saveNow();
    return false;
  };

  // Opening another file runs this frame's close flow first (useEditFile).
  const closeRef = useRef(close);
  useEffect(() => {
    closeRef.current = close;
  });
  useEffect(() => {
    const key = session.key;
    useEditorStore.getState().setCloser({ key, close: () => closeRef.current("open-other") });
    return () => {
      if (useEditorStore.getState().closer?.key === key) useEditorStore.getState().setCloser(null);
    };
  }, [session.key]);

  /** Conflict: open the version that is current now (theirs; mine stays a conflict version). */
  const openCurrent = async () => {
    const to = targetRef.current;
    if (!to) return;
    if (!(await settleConflict())) return;
    try {
      const { file } = await apiGet<FileDetailResponse>(`/files/${to.id}`);
      useEditorStore.getState().open({ kind: "file", file }, editor, session.view);
    } catch (e) {
      toast.error(errorMessage(e));
    }
  };

  /** Conflict: what is in the editor becomes current (the other version stays in the history). */
  const keepMine = async () => {
    const c = conflictRef.current;
    if (!c) return;
    try {
      const saved = await requestBytes();
      await store(saved, { over: c.etag });
    } catch (e) {
      toast.error(errorMessage(e));
    }
  };

  // Fixed for the session: a new src would reload the editor (the theme follows by message).
  const [src] = useState(() => {
    const p = new URLSearchParams({ app: editor.app, theme: themeNow(), host: typeof window !== "undefined" ? window.location.origin : "" });
    // The name comments and changes are signed with (the bridge's `author`): the default identity's.
    const author = qc.getQueryData<Identity[]>(["identities"])?.find((i) => i.is_default)?.display_name?.trim();
    if (author) p.set("author", author.slice(0, 100));
    return `${editorUrl}/bridge.html?${p}`;
  });
  const ready = status === "ready";
  const experimental = isExperimental(editor);
  const state =
    status === "starting" || status === "loading"
      ? t("opening")
      : status === "saving"
        ? t("saving")
        : status === "error"
          ? error ?? t("failed")
          : conflict
            ? t("conflictShort")
            : dirty
              ? t("unsaved")
              : savedAt
                ? t("saved")
                : demo
                  ? t("demoReadOnly")
                  : readOnly
                    ? t("readOnly", { editor: editor.label })
                  : !target
                    ? t("tempCopy")
                    : experimental
                      ? t("noChangeTracking")
                      : "";
  // Said before saving: the save goes to a new file in another format (.doc as .docx, .tiff as .psd).
  const planned = target?.original && !readOnly ? savedAs(target.name, target.mime) : null;
  const formatNote = planned?.changed ? t("savesAs", { name: planned.filename }) : "";

  const body = (
    <div
      className={cn(inline ? "absolute inset-0 z-30" : "fixed inset-0 z-50", "flex flex-col bg-background", hidden && "hidden")}
      role="dialog"
      aria-label={t("title", { name })}
      data-testid="editor-frame"
    >
      <div className="flex min-h-12 items-center gap-2 border-b border-border px-2 py-1.5 sm:px-3">
        <div className="min-w-0 flex-1">
          <div className="flex min-w-0 items-center gap-2">
            <span className="truncate text-sm font-medium">{target?.name ?? name}</span>
            <span
              className={cn(
                "shrink-0 rounded px-1.5 py-0.5 text-[10px] font-semibold uppercase tracking-wide",
                experimental ? "bg-amber-500/15 text-amber-700 dark:text-amber-400" : "bg-primary/10 text-primary",
              )}
              title={experimental ? t("experimentalHint") : t("betaHint")}
            >
              {experimental ? t("experimental") : t("beta")}
            </span>
          </div>
          <div className="truncate text-xs text-muted-foreground" data-testid="editor-status">
            {editor.label}
            {state && ` · ${state}`}
            {formatNote && status !== "error" && <span data-testid="editor-format-note">{` · ${formatNote}`}</span>}
          </div>
        </div>
        {(status === "starting" || status === "loading" || status === "saving") && <Loader2 className="size-4 shrink-0 animate-spin text-muted-foreground" aria-hidden />}
        {/* Read-only: the editor gives nothing back; the file itself downloads from Files. */}
        {!readOnly && (
          <>
            <Button variant="outline" size="sm" disabled={!ready} aria-label={tc("download")} title={tc("download")} onClick={() => void download()}>
              <Download className="size-4" />
              <span className="max-sm:hidden">{tc("download")}</span>
            </Button>
            <Button
              size="sm"
              disabled={!ready}
              aria-label={tc("save")}
              title={formatNote ? `${tc("save")} (Ctrl+S): ${formatNote}` : `${tc("save")} (Ctrl+S)`}
              onClick={(e) => {
                trace("save", "toolbar", e);
                void saveNow();
              }}
              data-testid="editor-save"
            >
              <Save className="size-4" />
              <span className="max-sm:hidden">{tc("save")}</span>
            </Button>
          </>
        )}
        <Button variant="ghost" size="icon" aria-label={tc("close")} onClick={(e) => void close("close-button", e)} data-testid="editor-close">
          <X className="size-4" />
        </Button>
      </div>
      {demo && (
        <div className="flex items-center gap-2 border-b border-border bg-muted/50 px-3 py-1.5 text-xs text-muted-foreground" role="note" data-testid="editor-demo-note">
          <Lock className="size-3.5 shrink-0" aria-hidden />
          <span className="min-w-0 flex-1">{t("demoReadOnlyHint")}</span>
        </div>
      )}
      {conflict && (
        <div className="flex flex-wrap items-center gap-2 border-b border-amber-500/40 bg-amber-500/10 px-3 py-2 text-sm" role="alert" data-testid="editor-conflict">
          <AlertTriangle className="size-4 shrink-0 text-amber-600" aria-hidden />
          <span className="min-w-0 flex-1">{t("conflictText")}</span>
          <Button variant="outline" size="sm" onClick={() => void openCurrent()}>
            {t("openCurrent")}
          </Button>
          <Button size="sm" onClick={() => void keepMine()}>
            {t("keepMine")}
          </Button>
        </div>
      )}
      <iframe
        ref={frame}
        title={t("title", { name })}
        src={src}
        className="min-h-0 w-full flex-1 border-0"
        // Third-party code on untrusted documents: no navigating Rave's page away
        // (top navigation), the rest the apps need. Focus without a click lets
        // the bridge drive PhotoCraft's File > Open. local-fonts passes the Local
        // Font Access API on (WordCraft's Load System Installed Fonts asks for it).
        sandbox="allow-scripts allow-same-origin allow-downloads allow-popups allow-popups-to-escape-sandbox allow-modals allow-forms"
        allow="clipboard-read; clipboard-write; fullscreen; focus-without-user-activation; local-fonts"
        data-testid="editor-iframe"
      />
      {savingCopy && (
        <SaveEditedDialog
          file={savingCopy}
          onClose={() => setSavingCopy(null)}
          onSaved={(f) => {
            setSavingCopy(null);
            setDirty(false);
            setSavedAt(Date.now());
            // Later saves are versions of the new file.
            setTarget(targetOf(f, false));
            invalidateFiles(qc);
          }}
        />
      )}
    </div>
  );
  // Full screen on a phone, in a portal (the view transition's transform would hold it).
  return inline ? body : createPortal(body, document.body);
}

/** The open editor, over the content area of the view it was opened from. */
export function EditorHost({ editorUrl, isMobile }: { editorUrl: string | null; isMobile: boolean }) {
  const session = useEditorStore((s) => s.session);
  const view = useUiStore((s) => s.viewMode);
  if (!session || !editorUrl) return null;
  return <EditorFrame key={session.key} session={session} editorUrl={editorUrl} inline={!isMobile} hidden={view !== session.view} />;
}

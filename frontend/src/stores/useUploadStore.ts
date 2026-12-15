import { create } from "zustand";
import { toast } from "sonner";
import { translate } from "@/lib/i18n";
import { ApiRequestError, errorMessage } from "@/lib/apiErrors";
import { createFolderPaths, MAX_UPLOAD_ITEMS, uploadOne, UploadAborted, type CollectedUpload, type UploadItem } from "@/lib/filesUpload";
import type { UploadConflict } from "@/types/files";

/*
 * Files (issue #79): the upload tray's queue. Files go up one request each,
 * one at a time (a proxy limits a request, and a failure names its file),
 * with their progress; each can be cancelled or tried again. A name that is
 * taken asks once per batch what to do (keep both, a new version, skip),
 * then the answer holds for the rest of that batch.
 */

export type UploadStatus = "queued" | "uploading" | "done" | "error" | "cancelled" | "skipped";

export interface UploadEntry {
  id: number;
  batch: number;
  item: UploadItem;
  parent: number | null;
  loaded: number;
  total: number;
  status: UploadStatus;
  /** The error to show (translated). */
  error?: string;
  /** The server's error code (FILES_QUOTA_EXCEEDED, FILES_TOO_LARGE, …). */
  code?: string;
}

/** Asked when a name is taken: what to do with it and the rest of the batch (null: skip it). */
export type ConflictAsk = (name: string) => Promise<UploadConflict | null>;

interface Batch {
  /** The answer to a taken name, once given. */
  conflict: UploadConflict | null;
  /** Skip taken names without asking. */
  skipTaken: boolean;
}

interface UploadState {
  entries: UploadEntry[];
  /** The tray folded to its header. */
  collapsed: boolean;
  setCollapsed: (collapsed: boolean) => void;
  /** Queue what was dropped or picked, into `parent` (null: the top of My files). */
  enqueue: (upload: CollectedUpload, parent: number | null) => void;
  cancel: (id: number) => void;
  retry: (id: number) => void;
  /** Take away what has finished (done, cancelled, skipped). */
  clearFinished: () => void;
  /** Empty the tray (cancels what is still going). */
  dismiss: () => void;
}

let nextId = 1;
let nextBatch = 1;
const batches = new Map<number, Batch>();
const controllers = new Map<number, AbortController>();
let running = false;
let ask: ConflictAsk = async () => "rename";

let locked = false;

/** The public demo refuses uploads: a drop or paste only says so (FilesPanel sets it). */
export function setUploadsLocked(on: boolean): void {
  locked = on;
}

/** The question for a taken name (FilesPanel sets it to the app's own dialog). */
export function setConflictAsk(fn: ConflictAsk): void {
  ask = fn;
}

export const useUploadStore = create<UploadState>((set, get) => {
  const patch = (id: number, p: Partial<UploadEntry>) =>
    set((s) => ({ entries: s.entries.map((e) => (e.id === id ? { ...e, ...p } : e)) }));

  async function sendOne(entry: UploadEntry): Promise<void> {
    const batch = batches.get(entry.batch) ?? { conflict: null, skipTaken: false };
    const controller = new AbortController();
    controllers.set(entry.id, controller);
    patch(entry.id, { status: "uploading", loaded: 0, error: undefined, code: undefined });
    const onProgress = (loaded: number, total: number) => patch(entry.id, { loaded, total });
    try {
      try {
        await uploadOne(entry.item, entry.parent, batch.conflict ?? "fail", onProgress, controller.signal);
      } catch (e) {
        if (!(e instanceof ApiRequestError && e.code === "FILES_NAME_TAKEN") || batch.conflict) throw e;
        // The name is taken: ask once for the batch.
        if (batch.skipTaken) {
          patch(entry.id, { status: "skipped" });
          return;
        }
        const choice = await ask(entry.item.path);
        if (choice === null) {
          batch.skipTaken = true;
          batches.set(entry.batch, batch);
          patch(entry.id, { status: "skipped" });
          return;
        }
        batch.conflict = choice;
        batches.set(entry.batch, batch);
        // Cancelled while the question was open.
        if (controller.signal.aborted) throw new UploadAborted();
        await uploadOne(entry.item, entry.parent, choice, onProgress, controller.signal);
      }
      patch(entry.id, { status: "done", loaded: entry.item.file.size, total: entry.item.file.size });
    } catch (e) {
      if (e instanceof UploadAborted) patch(entry.id, { status: "cancelled" });
      else {
        const code = e instanceof ApiRequestError ? e.code : undefined;
        const error = errorMessage(e);
        patch(entry.id, { status: "error", error, code });
        // A full quota refuses the rest too: say so at once instead of
        // sending each (Try again sends one when there is room).
        if (code === "FILES_QUOTA_EXCEEDED") {
          set((s) => ({ entries: s.entries.map((x) => (x.status === "queued" ? { ...x, status: "error", error, code } : x)) }));
        }
      }
    } finally {
      controllers.delete(entry.id);
    }
  }

  async function pump(): Promise<void> {
    if (running) return;
    running = true;
    try {
      for (;;) {
        const next = get().entries.find((e) => e.status === "queued");
        if (!next) break;
        await sendOne(next);
      }
    } finally {
      running = false;
    }
  }

  return {
    entries: [],
    collapsed: false,
    setCollapsed: (collapsed) => set({ collapsed }),
    enqueue: (upload, parent) => {
      if (locked) {
        toast.info(translate("demo")("lockedUploads"));
        return;
      }
      if (upload.tooMany || upload.items.length + upload.emptyFolders.length > MAX_UPLOAD_ITEMS) {
        toast.error(translate("files")("tooManyToUpload", { max: MAX_UPLOAD_ITEMS.toLocaleString() }));
        return;
      }
      const batch = nextBatch++;
      batches.set(batch, { conflict: null, skipTaken: false });
      const added: UploadEntry[] = upload.items.map((item) => ({
        id: nextId++,
        batch,
        item,
        parent,
        loaded: 0,
        total: item.file.size,
        status: "queued",
      }));
      set((s) => ({ entries: [...s.entries, ...added], collapsed: false }));
      const start = upload.emptyFolders.length
        ? createFolderPaths(upload.emptyFolders, parent).catch(() => undefined)
        : Promise.resolve(undefined);
      void start.then(() => pump());
    },
    cancel: (id) => {
      const e = get().entries.find((x) => x.id === id);
      if (!e) return;
      if (e.status === "uploading") controllers.get(id)?.abort();
      else if (e.status === "queued") patch(id, { status: "cancelled" });
    },
    retry: (id) => {
      patch(id, { status: "queued", loaded: 0, error: undefined, code: undefined });
      void pump();
    },
    clearFinished: () =>
      set((s) => ({ entries: s.entries.filter((e) => e.status === "queued" || e.status === "uploading" || e.status === "error") })),
    dismiss: () => {
      for (const c of controllers.values()) c.abort();
      set({ entries: [] });
    },
  };
});

// Leaving the page while files are still to go up asks first.
if (typeof window !== "undefined") {
  window.addEventListener("beforeunload", (e) => {
    if (useUploadStore.getState().entries.some((x) => x.status === "queued" || x.status === "uploading")) {
      e.preventDefault();
      e.returnValue = "";
    }
  });
}

/** For tests: forget the queue. */
export function resetUploads(): void {
  for (const c of controllers.values()) c.abort();
  controllers.clear();
  batches.clear();
  running = false;
  locked = false;
  useUploadStore.setState({ entries: [], collapsed: false });
}

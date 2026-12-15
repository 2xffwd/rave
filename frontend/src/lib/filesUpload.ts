/*
 * Files (issue #79): what a drop, a paste or the file picker brings, as
 * files with the path they go to below the folder they were dropped on
 * ("Project/Specs/a.docx"), plus the folders that came empty. Whole folders
 * are read with the File System entries API (DataTransferItem
 * .webkitGetAsEntry, in every current browser) and, where there is no
 * entry, the newer getAsFileSystemHandle.
 */

import { useAuthStore } from "@/stores/useAuthStore";
import { ApiRequestError, type ApiErrorBody } from "@/lib/apiErrors";
import type { FileUploadResponse, UploadConflict } from "@/types/files";
import { FILES_DRAG_TYPE } from "@/lib/filesDrag";

/** A file and where it goes: its relative path (the name alone at the top). */
export interface UploadItem {
  file: File;
  path: string;
}

export interface CollectedUpload {
  items: UploadItem[];
  /** Folders with nothing in them, which would otherwise be lost. */
  emptyFolders: string[];
  /** More than MAX_UPLOAD_ITEMS: the walk stopped, nothing of it goes up. */
  tooMany?: boolean;
}

/** Files and empty folders one drop (or pick) may bring. */
export const MAX_UPLOAD_ITEMS = 10_000;

/** Whether `out` is full: past the cap it is marked and the walk stops. */
function full(out: CollectedUpload): boolean {
  if (out.items.length + out.emptyFolders.length > MAX_UPLOAD_ITEMS) out.tooMany = true;
  return !!out.tooMany;
}

/* The entries API (not in lib.dom for every TS target, so described here). */
interface FsEntry {
  isFile: boolean;
  isDirectory: boolean;
  name: string;
}
interface FsFileEntry extends FsEntry {
  file: (ok: (f: File) => void, err?: (e: unknown) => void) => void;
}
interface FsDirEntry extends FsEntry {
  createReader: () => { readEntries: (ok: (entries: FsEntry[]) => void, err?: (e: unknown) => void) => void };
}
/* And the handles API (Chromium's getAsFileSystemHandle). */
interface FsHandle {
  kind: "file" | "directory";
  name: string;
  getFile?: () => Promise<File>;
  values?: () => AsyncIterable<FsHandle>;
}

/** A directory's entries: readEntries gives them in batches (100 in Chrome) until an empty one. */
async function readAll(dir: FsDirEntry): Promise<FsEntry[]> {
  const reader = dir.createReader();
  const all: FsEntry[] = [];
  for (;;) {
    const batch = await new Promise<FsEntry[]>((ok, err) => reader.readEntries(ok, err));
    if (batch.length === 0) return all;
    all.push(...batch);
    // Past the cap the drop is refused anyway: no need to read the rest.
    if (all.length > MAX_UPLOAD_ITEMS) return all;
  }
}

function join(prefix: string, name: string): string {
  return prefix ? `${prefix}/${name}` : name;
}

/** An entry and everything under it, into `out`. */
export async function collectEntry(entry: FsEntry, prefix: string, out: CollectedUpload): Promise<void> {
  if (full(out)) return;
  const path = join(prefix, entry.name);
  if (entry.isFile) {
    const file = await new Promise<File>((ok, err) => (entry as FsFileEntry).file(ok, err));
    out.items.push({ file, path });
  } else if (entry.isDirectory) {
    const children = await readAll(entry as FsDirEntry);
    if (children.length === 0) out.emptyFolders.push(path);
    for (const child of children) {
      if (full(out)) return;
      await collectEntry(child, path, out);
    }
  }
}

/** A handle and everything under it, into `out`. */
export async function collectHandle(handle: FsHandle, prefix: string, out: CollectedUpload): Promise<void> {
  if (full(out)) return;
  const path = join(prefix, handle.name);
  if (handle.kind === "file" && handle.getFile) {
    out.items.push({ file: await handle.getFile(), path });
  } else if (handle.kind === "directory" && handle.values) {
    let any = false;
    for await (const child of handle.values()) {
      any = true;
      if (full(out)) return;
      await collectHandle(child, path, out);
    }
    if (!any) out.emptyFolders.push(path);
  }
}

/**
 * What a drop (or paste) carries: files, and folders with all they hold.
 * The entries are taken synchronously first: the DataTransfer is emptied
 * once the event handler returns.
 */
export async function collectDataTransfer(dt: DataTransfer): Promise<CollectedUpload> {
  const out: CollectedUpload = { items: [], emptyFolders: [] };
  const items = Array.from(dt.items ?? []).filter((i) => i.kind === "file");
  if (items.length === 0) {
    for (const file of Array.from(dt.files ?? [])) out.items.push({ file, path: file.name });
    return out;
  }
  type Pending = { entry?: FsEntry | null; handle?: Promise<FsHandle | null>; file?: File | null };
  const pending: Pending[] = items.map((item) => {
    const entry = (item as DataTransferItem & { webkitGetAsEntry?: () => FsEntry | null }).webkitGetAsEntry?.();
    if (entry) return { entry };
    const getHandle = (item as DataTransferItem & { getAsFileSystemHandle?: () => Promise<FsHandle | null> }).getAsFileSystemHandle;
    if (getHandle) return { handle: getHandle.call(item), file: item.getAsFile() };
    return { file: item.getAsFile() };
  });
  for (const p of pending) {
    if (full(out)) break;
    if (p.entry) await collectEntry(p.entry, "", out);
    else if (p.handle) {
      const handle = await p.handle.catch(() => null);
      if (handle) await collectHandle(handle, "", out);
      else if (p.file) out.items.push({ file: p.file, path: p.file.name });
    } else if (p.file) out.items.push({ file: p.file, path: p.file.name });
  }
  return out;
}

/** The file picker's choice; a folder chosen (webkitdirectory) keeps its relative paths. */
export function collectFileList(files: FileList | File[]): CollectedUpload {
  if (files.length > MAX_UPLOAD_ITEMS) return { items: [], emptyFolders: [], tooMany: true };
  return {
    items: Array.from(files).map((file) => ({
      file,
      path: (file as File & { webkitRelativePath?: string }).webkitRelativePath || file.name,
    })),
    emptyFolders: [],
  };
}

/** Whether a drag carries files (not text or a link from the page, nor items moved inside Files). */
export function dragHasFiles(e: { dataTransfer: DataTransfer | null }): boolean {
  const types = Array.from(e.dataTransfer?.types ?? []);
  return types.includes("Files") && !types.includes(FILES_DRAG_TYPE);
}

/** The path's folder part ("a/b" of "a/b/c.txt"), or "" at the top. */
export function folderOf(path: string): string {
  const i = path.lastIndexOf("/");
  return i < 0 ? "" : path.slice(0, i);
}

/** The last part of a path. */
export function baseName(path: string): string {
  return path.slice(path.lastIndexOf("/") + 1);
}

const API_BASE = (process.env.NEXT_PUBLIC_BASE_PATH || "") + "/api";

function headers(xhr: XMLHttpRequest): void {
  xhr.setRequestHeader("X-Requested-With", "XMLHttpRequest");
  const account = useAuthStore.getState().activeAccountId;
  if (account) xhr.setRequestHeader("X-Active-Account", account);
}

function uploadUrl(parent: number | null, conflict: UploadConflict): string {
  const p = new URLSearchParams({ conflict });
  if (parent !== null) p.set("parent", String(parent));
  return `${API_BASE}/files?${p}`;
}

/** A failed upload's error, as the other requests throw it (translated by code). */
function failure(xhr: XMLHttpRequest): ApiRequestError {
  let body: { error?: ApiErrorBody } = {};
  try {
    body = JSON.parse(xhr.responseText);
  } catch {
    // A proxy's HTML page (413 from nginx): the status says enough.
  }
  const error = body.error ?? (xhr.status === 413 ? { code: "FILES_TOO_LARGE" } : {});
  return new ApiRequestError(error, xhr.status);
}

export class UploadAborted extends Error {
  constructor() {
    super("aborted");
    this.name = "UploadAborted";
  }
}

/**
 * One file up, with its progress; the path's folders are made on the
 * server. `signal` cancels it.
 */
export function uploadOne(
  item: UploadItem,
  parent: number | null,
  conflict: UploadConflict,
  onProgress: (loaded: number, total: number) => void,
  signal?: AbortSignal,
): Promise<FileUploadResponse> {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) return reject(new UploadAborted());
    const xhr = new XMLHttpRequest();
    xhr.open("POST", uploadUrl(parent, conflict));
    xhr.withCredentials = true;
    headers(xhr);
    xhr.upload.onprogress = (e) => onProgress(e.loaded, e.lengthComputable ? e.total : item.file.size);
    xhr.onload = () => {
      if (xhr.status >= 200 && xhr.status < 300) {
        try {
          resolve(JSON.parse(xhr.responseText) as FileUploadResponse);
        } catch {
          resolve({ files: [], folders: [] });
        }
      } else reject(failure(xhr));
    };
    // fetch() would reject with a TypeError: errorMessage() says "no connection" for it.
    xhr.onerror = () => reject(new TypeError("Network error"));
    xhr.onabort = () => reject(new UploadAborted());
    signal?.addEventListener("abort", () => xhr.abort(), { once: true });
    const form = new FormData();
    // The path in a field of its own: some browsers drop the folders from a file name.
    form.append("path", item.path);
    form.append("file", item.file, baseName(item.path));
    xhr.send(form);
  });
}

/** Folder paths one request makes at most (the server takes 1000 parts). */
export const FOLDERS_PER_REQUEST = 500;

/** Empty folders (paths below `parent`), FOLDERS_PER_REQUEST a request. */
export async function createFolderPaths(paths: string[], parent: number | null): Promise<void> {
  for (let i = 0; i < paths.length; i += FOLDERS_PER_REQUEST) await createFolderBatch(paths.slice(i, i + FOLDERS_PER_REQUEST), parent);
}

function createFolderBatch(paths: string[], parent: number | null): Promise<FileUploadResponse> {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open("POST", uploadUrl(parent, "rename"));
    xhr.withCredentials = true;
    headers(xhr);
    xhr.onload = () => (xhr.status >= 200 && xhr.status < 300 ? resolve(JSON.parse(xhr.responseText)) : reject(failure(xhr)));
    xhr.onerror = () => reject(new TypeError("Network error"));
    const form = new FormData();
    for (const p of paths) form.append("folder", p);
    xhr.send(form);
  });
}

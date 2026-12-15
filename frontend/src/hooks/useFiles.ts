"use client";

import { useMemo } from "react";
import {
  keepPreviousData,
  useInfiniteQuery,
  useMutation,
  useQuery,
  useQueryClient,
  type InfiniteData,
  type QueryClient,
  type UseInfiniteQueryResult,
} from "@tanstack/react-query";
import { toast } from "sonner";
import { apiBytes, apiDelete, apiGet, apiLinkUrl, apiPatch, apiPost, apiPostFormData, apiPut, apiPutBytes } from "@/lib/api";
import { errorMessage } from "@/lib/apiErrors";
import { useServerCapability } from "@/hooks/usePgp";
import type { ImageOp } from "@/lib/imageEdit";
import type { NewFileType } from "@/lib/newFiles";
import type {
  FileConflictResponse,
  FileDetailResponse,
  FileEntry,
  FileItemsResponse,
  FileListResponse,
  FileSort,
  FileUploadResponse,
  FilesUsage,
  FileVersionsResponse,
  MailAttachmentsResponse,
  ChatFilesResponse,
} from "@/types/files";

/*
 * Files (issue #79): `/api/files` (backend routes/files.rs). Everything is
 * cached under ["files", ...], so one invalidation (a change here, or
 * FilesChanged from another device) loads what is shown again.
 */

const FILES = ["files"] as const;

/** Files are on on this server (FILES_ENABLED, capability `files`). */
export function useFilesEnabled(): boolean {
  return useServerCapability("files", false);
}

export function invalidateFiles(qc: QueryClient): void {
  void qc.invalidateQueries({ queryKey: FILES });
}

/** The realtime event (`{"type":"FilesChanged","data":{folders,ids}}`): the lists load again. */
export interface FilesChangedEvent {
  type: "FilesChanged";
  data?: { folders?: number[]; ids?: number[] };
}

export function applyFilesChanged(qc: QueryClient): void {
  invalidateFiles(qc);
}

/** The API path of a file's bytes (or one of its versions); served as an attachment. */
export function fileContentPath(id: number, version?: number | null): string {
  return `/files/${id}/content${version ? `?version=${version}` : ""}`;
}

/** The bytes of a file (or one of its versions), as a URL the browser loads itself. */
export function fileContentUrl(id: number, version?: number | null): string {
  return apiLinkUrl(fileContentPath(id, version));
}

/** The office preview (PDF) of a file. */
export function filePreviewUrl(id: number): string {
  return apiLinkUrl(`/files/${id}/preview.pdf`);
}

/** A HEIC/HEIF picture as JPEG for the preview (#102). */
export function fileHeicPreviewUrl(id: number): string {
  return apiLinkUrl(`/files/${id}/preview.jpg`);
}

/** A picture's or PDF's thumbnail (#108); the etag in the address, so a new version is loaded again and the rest stays cached. */
export function fileThumbUrl(file: Pick<FileEntry, "id" | "etag">): string {
  return apiLinkUrl(`/files/${file.id}/thumb?v=${encodeURIComponent(file.etag)}`);
}

/** Download a file (or a version) by a link: the browser saves it as it arrives. */
export function downloadFile(file: Pick<FileEntry, "id" | "name">, version?: number | null): void {
  const a = document.createElement("a");
  a.href = fileContentUrl(file.id, version);
  a.download = file.name;
  a.rel = "noopener";
  document.body.appendChild(a);
  a.click();
  a.remove();
}

/** Items a page of a folder brings (the server's most). */
export const LIST_PAGE = 500;
/** Hits a page of the search brings. */
export const SEARCH_PAGE = 200;

/** The next page's offset, while the pages loaded hold fewer than `total`. */
function nextOffset(pages: { items: FileEntry[]; total: number }[]): number | undefined {
  const loaded = pages.reduce((n, p) => n + p.items.length, 0);
  const last = pages[pages.length - 1];
  return last && last.items.length > 0 && loaded < last.total ? loaded : undefined;
}

/** The pages loaded as one response: every page's items (once each), the latest total. */
function useJoinedPages<T extends { items: FileEntry[]; total: number }>(q: UseInfiniteQueryResult<InfiniteData<T>>) {
  const { data: pages } = q;
  const data = useMemo(() => {
    if (!pages?.pages.length) return undefined;
    const seen = new Set<number>();
    const items = pages.pages.flatMap((p) => p.items).filter((i) => !seen.has(i.id) && (seen.add(i.id), true));
    return { ...pages.pages[0], items, total: pages.pages[pages.pages.length - 1].total };
  }, [pages]);
  return { ...q, data };
}

/** A folder of My files (null: the top), folders first, a page at a time (`fetchNextPage`). */
export function useFileList(parent: number | null, sort: FileSort = "name", order: "asc" | "desc" = "asc", enabled = true) {
  const q = useInfiniteQuery({
    queryKey: [...FILES, "list", parent ?? 0, sort, order],
    queryFn: ({ pageParam }) => {
      const p = new URLSearchParams({ sort, order, offset: String(pageParam), limit: String(LIST_PAGE) });
      if (parent !== null) p.set("parent", String(parent));
      return apiGet<FileListResponse>(`/files?${p}`);
    },
    initialPageParam: 0,
    getNextPageParam: (_last, pages) => nextOffset(pages),
    enabled,
    placeholderData: keepPreviousData,
  });
  return useJoinedPages(q);
}

/** Only the folders of a folder (the sidebar's tree, the folder picker). */
export function useSubfolders(parent: number | null, enabled = true) {
  const q = useFileList(parent, "name", "asc", enabled);
  return { ...q, folders: (q.data?.items ?? []).filter((f) => f.kind === "folder") };
}

/** One file or folder, with the folders it is in. */
export function useFileDetail(id: number | null) {
  return useQuery({
    queryKey: [...FILES, "detail", id],
    queryFn: () => apiGet<FileDetailResponse>(`/files/${id}`),
    enabled: id !== null,
  });
}

export function useFileTrash(enabled = true) {
  return useQuery({
    queryKey: [...FILES, "trash"],
    queryFn: () => apiGet<FileItemsResponse>("/files/trash"),
    enabled,
  });
}

/** The search syntax of Files (`tag:`, `type:`, `name:`, `in:`, `larger:`, `before:` …), a page at a time. */
export function useFileSearch(q: string, enabled = true) {
  const r = useInfiniteQuery({
    queryKey: [...FILES, "search", q],
    queryFn: ({ pageParam }) =>
      apiGet<FileItemsResponse>(`/files/search?${new URLSearchParams({ q, offset: String(pageParam), limit: String(SEARCH_PAGE) })}`),
    initialPageParam: 0,
    getNextPageParam: (_last, pages) => nextOffset(pages),
    enabled: enabled && q.trim() !== "",
    placeholderData: keepPreviousData,
  });
  return useJoinedPages(r);
}

/** Recent: the files changed last, anywhere in My files (the search, newest first, without a query). */
export function useRecentFiles(enabled = true) {
  return useQuery({
    queryKey: [...FILES, "recent"],
    queryFn: () => apiGet<FileItemsResponse>("/files/search?q=&limit=100"),
    enabled,
    select: (d) => ({ ...d, items: d.items.filter((f) => f.kind === "file").slice(0, 50) }),
  });
}

export function useFilesUsage(enabled = true) {
  return useQuery({
    queryKey: [...FILES, "usage"],
    queryFn: () => apiGet<FilesUsage>("/files/usage"),
    enabled,
  });
}

export function useFileVersions(id: number | null) {
  return useQuery({
    queryKey: [...FILES, "versions", id],
    queryFn: () => apiGet<FileVersionsResponse>(`/files/${id}/versions`),
    enabled: id !== null,
  });
}

/** Filters of the mail attachments place. */
export interface MailAttachmentFilter {
  q?: string;
  type?: string;
  from?: string;
  account?: string;
  after?: string;
  before?: string;
}

export function useMailAttachments(filter: MailAttachmentFilter, grouped: boolean, enabled = true) {
  return useQuery({
    queryKey: [...FILES, "mail-attachments", filter, grouped],
    queryFn: () => {
      const p = new URLSearchParams({ limit: "200" });
      for (const [k, v] of Object.entries(filter)) if (v) p.set(k, v);
      if (grouped) p.set("group", "message");
      return apiGet<MailAttachmentsResponse>(`/files/sources/mail-attachments?${p}`);
    },
    enabled,
    placeholderData: keepPreviousData,
  });
}

/** Filters of the chat files place. */
export interface ChatFileFilter {
  q?: string;
  type?: string;
  sender?: string;
  chat?: string;
  network?: string;
  after?: string;
  before?: string;
}

/** Files posted in chats, a page at a time (newest first), by chat or as one list. */
export function useChatFiles(filter: ChatFileFilter, grouped: boolean, enabled = true) {
  return useInfiniteQuery({
    queryKey: [...FILES, "chat-files", filter, grouped],
    queryFn: ({ pageParam }) => {
      const p = new URLSearchParams({ limit: "100" });
      for (const [k, v] of Object.entries(filter)) if (v) p.set(k, v);
      if (grouped) p.set("group", "chat");
      if (pageParam) p.set("offset", String(pageParam));
      return apiGet<ChatFilesResponse>(`/files/sources/chat-files?${p}`);
    },
    initialPageParam: 0,
    getNextPageParam: (last) => last.next_offset ?? undefined,
    enabled,
    placeholderData: keepPreviousData,
  });
}

/** A change, then the lists again; a failure is a toast in the language shown. */
function useFilesMutation<A, T>(fn: (arg: A) => Promise<T>, options: { quiet?: boolean } = {}) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: fn,
    onSettled: () => invalidateFiles(qc),
    onError: options.quiet ? undefined : (err) => toast.error(errorMessage(err)),
  });
}

export const useCreateFolder = () =>
  useFilesMutation(({ parent, name }: { parent: number | null; name: string }) =>
    apiPost<FileEntry>("/files/folders", parent === null ? { name } : { parent_id: parent, name }),
  );

/** An empty document of `type` in a folder (`null`: the top), named `name` or numbered when taken. */
export const useCreateNewFile = () =>
  useFilesMutation(({ type, parent, name }: { type: NewFileType; parent: number | null; name: string }) =>
    apiPost<FileEntry>("/files/new", parent === null ? { type, name } : { type, parent_id: parent, name }),
  );

export const useRenameFile = () =>
  useFilesMutation(({ id, name }: { id: number; name: string }) => apiPatch<FileEntry>(`/files/${id}`, { name }));

/** What a change of several items did: those it changed, and those refused (with why). */
export type EachResult = { done: number[]; failed: { id: number; error: unknown }[] };

/**
 * `fn` on each item on its own, so one refusal (a name taken in the target
 * folder, an item gone) leaves the others done. Throws the first refusal
 * when none was done (the mutation's error toast); otherwise the caller
 * reports the refused ones.
 */
async function each(ids: number[], fn: (id: number) => Promise<unknown>): Promise<EachResult> {
  const result: EachResult = { done: [], failed: [] };
  for (const id of ids) {
    try {
      await fn(id);
      result.done.push(id);
    } catch (error) {
      result.failed.push({ id, error });
    }
  }
  if (result.done.length === 0 && result.failed.length > 0) throw result.failed[0].error;
  return result;
}

/** Move items into a folder (null: the top). */
export const useMoveFiles = () =>
  useFilesMutation(({ ids, parent }: { ids: number[]; parent: number | null }) =>
    each(ids, (id) => apiPatch<FileEntry>(`/files/${id}`, { parent_id: parent })),
  );

export const useTrashFiles = () => useFilesMutation((ids: number[]) => each(ids, (id) => apiDelete(`/files/${id}`)));

export const useRestoreFiles = () => useFilesMutation((ids: number[]) => each(ids, (id) => apiPost(`/files/${id}/restore`, {})));

/** Delete for good: the given items of the trash, or all of it. */
export const useEmptyFileTrash = () =>
  useFilesMutation((ids?: number[]) => apiPost("/files/trash/empty", ids ? { ids } : {}));

export const useFileTag = () =>
  useFilesMutation(({ ids, tagId, on }: { ids: number[]; tagId: string; on: boolean }) =>
    Promise.all(
      ids.map((id) =>
        on
          ? apiPut(`/files/${id}/tags/${encodeURIComponent(tagId)}`, {})
          : apiDelete(`/files/${id}/tags/${encodeURIComponent(tagId)}`),
      ),
    ),
  );

export const useRestoreVersion = () =>
  useFilesMutation(({ id, version }: { id: number; version: number }) => apiPost<FileEntry>(`/files/${id}/versions/${version}/restore`, {}));

export const usePinVersion = () =>
  useFilesMutation(({ id, version, pinned }: { id: number; version: number; pinned: boolean }) =>
    apiPut(`/files/${id}/versions/${version}/pin`, { pinned }),
  );

/**
 * Save a mail attachment to My files (no folder: *Saved from mail*); with
 * `imageOps`, a picture edited on the server first (#107).
 */
export const useSaveAttachmentToFiles = () =>
  useFilesMutation(
    ({ folder, uid, attachmentId, parent, name, imageOps }: { folder: string; uid: number; attachmentId: string; parent?: number | null; name?: string; imageOps?: ImageOp[] }) =>
      apiPost<FileEntry>(
        `/messages/${encodeURIComponent(folder)}/${uid}/attachments/${encodeURIComponent(attachmentId)}/save-to-files`,
        { ...(parent != null ? { parent_id: parent } : {}), ...(name ? { name } : {}), ...(imageOps?.length ? { image_ops: imageOps } : {}) },
      ),
    { quiet: true },
  );

/**
 * Save a picture in a message's text to My files (no folder: *Saved from
 * mail*): `src` is its image proxy address or its `data:` URI.
 */
export const useSaveBodyImageToFiles = () =>
  useFilesMutation(
    ({ folder, uid, src, parent, name }: { folder: string; uid: number; src: string; parent?: number | null; name?: string }) =>
      apiPost<FileEntry>(`/messages/${encodeURIComponent(folder)}/${uid}/images/save-to-files`, {
        src,
        ...(parent != null ? { parent_id: parent } : {}),
        ...(name ? { name } : {}),
      }),
    { quiet: true },
  );

/** Save a file posted in a chat to My files (no folder: *Saved from chat*). */
export const useSaveChatFileToFiles = () =>
  useFilesMutation(
    ({ roomId, eventId, parent, name }: { roomId: string; eventId: string; parent?: number | null; name?: string }) =>
      apiPost<FileEntry>("/files/sources/chat-files/save", {
        room_id: roomId,
        event_id: eventId,
        ...(parent != null ? { parent_id: parent } : {}),
        ...(name ? { name } : {}),
      }),
    { quiet: true },
  );

/**
 * Quick edits of a picture in My files (#107), done on the server from the
 * version with `etag`: the file with its new version, or a new file next to
 * it (a GIF saved as PNG). A 412 (changed meanwhile) throws: the edit is
 * kept as a conflict version then.
 */
export async function editImageFile(id: number, etag: string, ops: ImageOp[]): Promise<FileEntry> {
  return apiPost<FileEntry>(`/files/${id}/image-edit`, { ops }, { "If-Match": `"${etag}"` });
}

/*
 * The editors (OFFICE_EDITOR_URL): the bytes of the version opened, and
 * saves of what comes back.
 */

/** The current bytes of a file and the etag to send back with the save. */
export async function fileForEditing(id: number): Promise<{ bytes: ArrayBuffer; etag: string }> {
  const { bytes, etag } = await apiBytes(`/files/${id}/content`);
  return { bytes, etag: (etag ?? "").replace(/^W\//, "").replace(/"/g, "") };
}

/** A save from the editor: the new current version, or the conflict (412) it was kept as. */
export type EditorSaveResult = { ok: true; file: FileEntry } | { ok: false; conflict: FileConflictResponse };

/** Save bytes as a new version of `id`, based on the version with `etag` (`*`: over whatever is current). */
export async function saveFileVersion(id: number, etag: string, bytes: Blob, { replace = false }: { replace?: boolean } = {}): Promise<EditorSaveResult> {
  const ifMatch = etag === "*" ? "*" : `"${etag}"`;
  // replace: in place of this session's own autosave (the version `etag`
  // names), so a long session keeps one version, not one every 30 s.
  const { status, data } = await apiPutBytes<FileEntry | FileConflictResponse>(`/files/${id}/content?client=editor${replace ? "&replace=true" : ""}`, bytes, { "If-Match": ifMatch }, [412]);
  if (status === 412) return { ok: false, conflict: data as FileConflictResponse };
  return { ok: true, file: data as FileEntry };
}

/**
 * A new file in a folder (null: the top of My files), renamed when the name
 * is taken: an editor's save in another format, or an edited attachment.
 */
export async function uploadFileTo(parent: number | null, file: File, client: "web" | "editor" = "editor"): Promise<FileEntry> {
  const p = new URLSearchParams({ conflict: "rename", client });
  if (parent !== null) p.set("parent", String(parent));
  const form = new FormData();
  form.append("file", file, file.name);
  const res = await apiPostFormData<FileUploadResponse>(`/files?${p}`, form);
  const saved = res.files[0];
  if (!saved) throw new Error("upload failed");
  return saved;
}

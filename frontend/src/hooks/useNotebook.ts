"use client";

import { keepPreviousData, useMutation, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { apiDelete, apiGet, apiPatch, apiPost, apiPostBytes, apiPut, downloadViaLink } from "@/lib/api";
import { ApiRequestError, errorMessage, type ApiErrorBody } from "@/lib/apiErrors";
import { useServerCapability } from "@/hooks/usePgp";
import { useTranslations } from "@/lib/i18n";
import { isoDate, wikiLinkTarget } from "@/lib/notebook";
import { useAuthStore } from "@/stores/useAuthStore";
import { useUiStore } from "@/stores/useUiStore";
import type { CreateNoteBody } from "@/types/generated/CreateNoteBody";
import type { NoteAttachmentEntry } from "@/types/generated/NoteAttachmentEntry";
import type { NotebookDay } from "@/types/generated/NotebookDay";
import type { NotebookEntryResponse } from "@/types/generated/NotebookEntryResponse";
import type { NotebookImportListResponse } from "@/types/generated/NotebookImportListResponse";
import type { NotebookImportView } from "@/types/generated/NotebookImportView";
import type { NotebookRemoveResponse } from "@/types/generated/NotebookRemoveResponse";
import type { NotebookTemplate } from "@/types/generated/NotebookTemplate";
import type { NotebookTitle } from "@/types/generated/NotebookTitle";
import type { NotebookTrashEntry } from "@/types/generated/NotebookTrashEntry";
import type { NotebookTreeResponse } from "@/types/generated/NotebookTreeResponse";
import type { NoteDetail } from "@/types/generated/NoteDetail";
import type { NoteListResponse } from "@/types/generated/NoteListResponse";
import type { NoteRevisionEntry } from "@/types/generated/NoteRevisionEntry";
import type { PatchNoteBody } from "@/types/generated/PatchNoteBody";

/*
 * Notes (module `notebook`): `/api/notebook` (backend routes/notebook.rs).
 * Everything is cached under ["notebook", ...]: a change made here, or
 * NotebookChanged from another device, an agent or an import, loads what is
 * shown again. The open note's own query is kept by the editor while it
 * saves (see NoteEditor), so its text is not replaced under the cursor.
 */

const NB = ["notebook"] as const;

export const noteKey = (id: string) => [...NB, "note", id] as const;
export const childrenKey = (parent: string | null) => [...NB, "tree", parent ?? "root"] as const;

/** Notes are on on this server (NOTES_ENABLED, capability `notebook`). */
export function useNotebookEnabled(): boolean {
  return useServerCapability("notebook", false);
}

export function invalidateNotebook(qc: QueryClient): void {
  void qc.invalidateQueries({ queryKey: NB });
}

/** The realtime event (`{"type":"NotebookChanged","data":{"ids":[...]}}`). */
export interface NotebookChangedEvent {
  type: "NotebookChanged";
  data?: { ids?: string[] };
}

export function applyNotebookChanged(qc: QueryClient): void {
  invalidateNotebook(qc);
}

/** One level of the tree (null: the top). */
export function useNoteChildren(parent: string | null, enabled = true) {
  return useQuery({
    queryKey: childrenKey(parent),
    queryFn: () => apiGet<NotebookTreeResponse>(`/notebook/tree?parent=${encodeURIComponent(parent ?? "root")}`),
    enabled,
    select: (r) => r.children,
  });
}

export function useNote(id: string | null) {
  return useQuery({
    queryKey: noteKey(id ?? ""),
    queryFn: () => apiGet<NoteDetail>(`/notebook/notes/${encodeURIComponent(id!)}`),
    enabled: !!id,
  });
}

const titlesQuery = { queryKey: [...NB, "titles"], queryFn: () => apiGet<NotebookTitle[]>("/notebook/titles") };

/** Every note's title, newest change first (the note picker). */
export function useNoteTitles(enabled = true) {
  return useQuery({ ...titlesQuery, enabled });
}

/**
 * The note a `[[…]]` link names: its id when there is that note, else the
 * newest-changed note of that title (case aside), as the server counts it.
 */
export async function findWikiLinkNote(name: string): Promise<string | null> {
  const titles = await titlesQuery.queryFn();
  const target = wikiLinkTarget(name);
  if ("id" in target && titles.some((n) => n.id === target.id)) return target.id;
  const lower = name.toLocaleLowerCase();
  return titles.find((n) => n.title.toLocaleLowerCase() === lower)?.id ?? null;
}

/** The notes marked "Use as template", by title (New note from template). */
export function useNoteTemplates(enabled = true) {
  return useQuery({
    queryKey: [...NB, "templates"],
    queryFn: () => apiGet<NotebookTemplate[]>("/notebook/templates"),
    enabled,
    staleTime: 30_000,
  });
}

export function useNoteSearch(query: string, enabled = true) {
  return useQuery({
    queryKey: [...NB, "search", query],
    queryFn: ({ signal }) => apiGet<NoteListResponse>(`/notebook/search?q=${encodeURIComponent(query)}&limit=50`, signal),
    enabled,
    placeholderData: keepPreviousData,
  });
}

export function useNoteBacklinks(id: string, enabled = true) {
  return useQuery({
    queryKey: [...NB, "backlinks", id],
    queryFn: () => apiGet<NoteListResponse>(`/notebook/notes/${encodeURIComponent(id)}/backlinks`),
    enabled,
  });
}

export function useNoteRevisions(id: string, enabled = true) {
  return useQuery({
    queryKey: [...NB, "revisions", id],
    queryFn: () => apiGet<NoteRevisionEntry[]>(`/notebook/notes/${encodeURIComponent(id)}/revisions`),
    enabled,
  });
}

export function useNoteRevision(id: string, rev: number | null) {
  return useQuery({
    queryKey: [...NB, "revision", id, rev],
    queryFn: () => apiGet<NoteRevisionEntry>(`/notebook/notes/${encodeURIComponent(id)}/revisions/${rev}`),
    enabled: rev !== null,
  });
}

export function useNotebookTrash(enabled = true) {
  return useQuery({
    queryKey: [...NB, "trash"],
    queryFn: () => apiGet<NotebookTrashEntry[]>("/notebook/trash"),
    enabled,
  });
}

/** Days with a note between two dates (`YYYY-MM-DD`), for the calendar's marks. */
export function useNotebookDays(from: string, to: string, enabled = true) {
  return useQuery({
    queryKey: [...NB, "days", from, to],
    queryFn: () => apiGet<NotebookDay[]>(`/notebook/days?from=${from}&to=${to}`),
    enabled,
    placeholderData: keepPreviousData,
  });
}

/** Imports (Settings → Notes); polled while one runs. */
export function useNotebookImports(enabled = true) {
  return useQuery({
    queryKey: [...NB, "imports"],
    queryFn: () => apiGet<NotebookImportListResponse>("/notebook/import"),
    enabled,
    refetchInterval: (q) => (q.state.data?.jobs.some((j) => j.state === "running") ? 1000 : false),
  });
}

/** A failed change: its message as a toast. */
const failed = (e: unknown) => toast.error(errorMessage(e));

function useChange<A, R>(fn: (a: A) => Promise<R>, opts: { quiet?: boolean } = {}) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: fn,
    onError: opts.quiet ? undefined : failed,
    onSettled: () => invalidateNotebook(qc),
  });
}

export function useCreateNote() {
  return useChange((body: CreateNoteBody) => apiPost<NoteDetail>("/notebook/notes", body as unknown as Record<string, unknown>));
}

/**
 * Saves a title or body with the etag it was read at (`If-Match`). A 409
 * `NOTEBOOK_CONFLICT` is thrown (the editor shows it); the server has kept
 * what was sent as a revision (`error.detail`).
 */
export function saveNote(id: string, patch: PatchNoteBody, etag: string, init: { keepalive?: boolean } = {}): Promise<NoteDetail> {
  return apiPatch<NoteDetail>(`/notebook/notes/${encodeURIComponent(id)}`, patch as Record<string, unknown>, { "If-Match": `"${etag}"` }, init);
}

/** Hidden from agents on or off (no etag needed). */
export function useSetNoteHidden() {
  return useChange(({ id, hidden }: { id: string; hidden: boolean }) =>
    apiPatch<NoteDetail>(`/notebook/notes/${encodeURIComponent(id)}`, { hidden }),
  );
}

/** A note's emoji icon set, or removed (`null`); no etag needed. */
export function useSetNoteIcon() {
  return useChange(({ id, icon }: { id: string; icon: string | null }) =>
    apiPatch<NoteDetail>(`/notebook/notes/${encodeURIComponent(id)}`, { icon }),
  );
}

/** "Use as template" and "Template for day notes" on or off. */
export function useSetNoteTemplate() {
  return useChange(({ id, template, day }: { id: string; template?: boolean; day?: boolean }) =>
    apiPatch<NoteDetail>(`/notebook/notes/${encodeURIComponent(id)}`, {
      ...(template !== undefined ? { template } : {}),
      ...(day !== undefined ? { day_template: day } : {}),
    }),
  );
}

/** Delete note: to the trash with what is only below it. */
export function useTrashNote() {
  return useChange((id: string) => apiDelete<NotebookRemoveResponse>(`/notebook/notes/${encodeURIComponent(id)}`));
}

export function useRestoreNote() {
  return useChange((id: string) => apiPost<NoteDetail>(`/notebook/notes/${encodeURIComponent(id)}/restore`, {}));
}

export function useCloneNote() {
  return useChange(({ id, parent, position }: { id: string; parent: string | null; position?: number }) =>
    apiPost<NotebookEntryResponse>(`/notebook/notes/${encodeURIComponent(id)}/clone`, { parent_id: parent, ...(position !== undefined ? { position } : {}) }),
  );
}

export function useMoveEntry() {
  return useChange(({ entry, parent, position }: { entry: number; parent: string | null; position?: number }) =>
    apiPost<NotebookEntryResponse>(`/notebook/entries/${entry}/move`, { parent_id: parent, ...(position !== undefined ? { position } : {}) }),
  );
}

/** A branch shown open or closed (this device's view; nothing to reload). */
export function setEntryExpanded(entry: number, expanded: boolean): void {
  apiPatch(`/notebook/entries/${entry}`, { expanded }).catch(() => {});
}

export function useSetPrefix() {
  return useChange(({ entry, prefix }: { entry: number; prefix: string | null }) => apiPatch<NotebookEntryResponse>(`/notebook/entries/${entry}`, { prefix }));
}

/** Remove from here: this place only (its last place puts the note in the trash). */
export function useRemoveEntry() {
  return useChange((entry: number) => apiDelete<NotebookRemoveResponse>(`/notebook/entries/${entry}`));
}

/** Empty the trash, or delete only these entries of it for good. */
export function useEmptyNotebookTrash() {
  return useChange((ids?: string[]) => apiPost<{ status: string }>("/notebook/trash/empty", ids ? { ids } : {}));
}

export function useNoteTag() {
  return useChange(({ id, tag, on }: { id: string; tag: string; on: boolean }) => {
    const path = `/notebook/notes/${encodeURIComponent(id)}/tags/${encodeURIComponent(tag)}`;
    return on ? apiPut<NoteDetail>(path, {}) : apiDelete<NoteDetail>(path);
  });
}

export function useRestoreRevision() {
  return useChange(({ id, rev }: { id: string; rev: number }) =>
    apiPost<NoteDetail>(`/notebook/notes/${encodeURIComponent(id)}/revisions/${rev}/restore`, {}),
  );
}

export function usePinRevision() {
  return useChange(({ id, rev, pinned }: { id: string; rev: number; pinned: boolean }) =>
    apiPut<NoteRevisionEntry>(`/notebook/notes/${encodeURIComponent(id)}/revisions/${rev}/pin`, { pinned }),
  );
}

export function uploadNoteAttachment(id: string, file: File): Promise<NoteAttachmentEntry> {
  return apiPostBytes<NoteAttachmentEntry>(`/notebook/notes/${encodeURIComponent(id)}/attachments?name=${encodeURIComponent(file.name)}`, file);
}

/**
 * A file of My files (`file_id`) or an Immich photo (`immich_asset_id`)
 * made an attachment of the note by the server: a file of My files shares
 * its bytes, so nothing is sent again or counted twice.
 */
export function attachToNote(id: string, from: { file_id: number } | { immich_asset_id: string }): Promise<NoteAttachmentEntry> {
  return apiPost<NoteAttachmentEntry>(`/notebook/notes/${encodeURIComponent(id)}/attachments/from`, from);
}

export function useUploadAttachment() {
  return useChange(({ id, file }: { id: string; file: File }) => uploadNoteAttachment(id, file));
}

export function useDeleteAttachment() {
  return useChange((id: string) => apiDelete<{ status: string }>(`/notebook/attachments/${encodeURIComponent(id)}`));
}

/** The day's note, made when it is not there yet (under Journal → year → month). */
export function openDayNote(date: string, journal: string): Promise<NoteDetail> {
  return apiPost<NoteDetail>(`/notebook/day/${date}?journal=${encodeURIComponent(journal)}`, {});
}

/**
 * Opens a day's note in Notes from another view (the Calendar), made from
 * the day template when it is not there yet, as Today does.
 */
export function useShowDayNote(): (date: Date) => Promise<void> {
  const qc = useQueryClient();
  const t = useTranslations("notes");
  return async (date: Date) => {
    try {
      const d = await openDayNote(isoDate(date), t("journal"));
      qc.setQueryData(noteKey(d.id), d);
      invalidateNotebook(qc);
      useUiStore.getState().setNotesPlace(d.id, true);
    } catch (e) {
      toast.error(errorMessage(e));
    }
  };
}

/** A note with everything below it (or the whole notebook) as a zip of Markdown files. */
export function exportNotes(parent: string | null, name: string): void {
  downloadViaLink(parent ? `/notebook/export?parent=${encodeURIComponent(parent)}` : "/notebook/export", name);
}

export function useForgetImport() {
  return useChange((id: number) => apiDelete<{ status: string }>(`/notebook/import/${id}`));
}

const API_BASE = (process.env.NEXT_PUBLIC_BASE_PATH || "") + "/api";

/**
 * A Trilium export (zip) up to the server, with its upload progress (XHR:
 * fetch has none); the server imports it in the background (the job's
 * progress is then polled with useNotebookImports).
 */
export function uploadTriliumZip(
  file: File,
  parent: string | null,
  onProgress: (loaded: number, total: number) => void,
): Promise<NotebookImportView> {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    const q = new URLSearchParams({ name: file.name, ...(parent ? { parent } : {}) });
    xhr.open("POST", `${API_BASE}/notebook/import/trilium?${q}`);
    xhr.withCredentials = true;
    xhr.setRequestHeader("X-Requested-With", "XMLHttpRequest");
    xhr.setRequestHeader("Content-Type", "application/zip");
    const account = useAuthStore.getState().activeAccountId;
    if (account) xhr.setRequestHeader("X-Active-Account", account);
    xhr.upload.onprogress = (e) => onProgress(e.loaded, e.lengthComputable ? e.total : file.size);
    xhr.onload = () => {
      if (xhr.status >= 200 && xhr.status < 300) {
        resolve(JSON.parse(xhr.responseText) as NotebookImportView);
        return;
      }
      let body: { error?: ApiErrorBody } = {};
      try {
        body = JSON.parse(xhr.responseText);
      } catch {
        // A proxy's page (413 from nginx): the status says enough.
      }
      reject(new ApiRequestError(body.error ?? (xhr.status === 413 ? { code: "NOTEBOOK_TOO_LARGE" } : {}), xhr.status));
    };
    xhr.onerror = () => reject(new TypeError("Network error"));
    xhr.send(file);
  });
}

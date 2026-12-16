"use client";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { apiDelete, apiGet, apiLinkUrl, apiPost } from "@/lib/api";
import { useServerCapability } from "@/hooks/usePgp";
import type {
  CreateLinkOptions,
  ItemSharingResponse,
  LinkEntry,
  ShareEntry,
  SharedByMeResponse,
  SharedFolderResponse,
  SharedWithMeResponse,
} from "@/types/files";

/*
 * Files sharing (#118): public links and read-only shares with other users
 * (backend routes/files_share.rs). Cached under ["files", ...] like the rest
 * of Files, so FilesChanged (a share made with this user, too) loads them again.
 */

const BASE = process.env.NEXT_PUBLIC_BASE_PATH || "";

/** Public links are on (FILES_PUBLIC_LINKS, capability `files_public_links`). */
export function usePublicLinksEnabled(): boolean {
  return useServerCapability("files_public_links", false);
}

/** Sharing with users is on (FILES_SHARING, capability `files_sharing`). */
export function useSharingEnabled(): boolean {
  return useServerCapability("files_sharing", false);
}

/** The page a link opens: `<origin><base>/s/<token>`. */
export function linkUrl(token: string, origin: string = typeof window === "undefined" ? "" : window.location.origin): string {
  return `${origin}${BASE}/s/${token}`;
}

export function useItemSharing(id: number | null) {
  return useQuery({
    queryKey: ["files", "sharing", "item", id],
    queryFn: ({ signal }) => apiGet<ItemSharingResponse>(`/files/${id}/sharing`, signal),
    enabled: id !== null,
  });
}

export function useSharedByMe(enabled = true) {
  return useQuery({
    queryKey: ["files", "sharing", "mine"],
    queryFn: ({ signal }) => apiGet<SharedByMeResponse>("/files/sharing", signal),
    enabled,
  });
}

export function useSharedWithMe(enabled = true) {
  return useQuery({
    queryKey: ["files", "shared-with-me"],
    queryFn: ({ signal }) => apiGet<SharedWithMeResponse>("/files/shared-with-me", signal),
    enabled,
  });
}

export function useSharedFolder(share: string | null, folder: number | null) {
  return useQuery({
    queryKey: ["files", "shared-with-me", share, folder],
    queryFn: ({ signal }) =>
      apiGet<SharedFolderResponse>(`/files/shared-with-me/${encodeURIComponent(share!)}${folder !== null ? `?folder=${folder}` : ""}`, signal),
    enabled: share !== null,
  });
}

/** A file of a share, as a link (downloads as it arrives). */
export function sharedContentUrl(share: string, file: number): string {
  return apiLinkUrl(`/files/shared-with-me/${encodeURIComponent(share)}/content?file=${file}`);
}

/** Make a public link to an item. */
export function createLink(id: number, options: CreateLinkOptions): Promise<LinkEntry> {
  const body: Record<string, unknown> = { expires_days: options.expires_days };
  if (options.password) body.password = options.password;
  if (options.max_downloads) body.max_downloads = options.max_downloads;
  return apiPost<LinkEntry>(`/files/${id}/links`, body);
}

/**
 * Public links to files for "Insert links" in a message, one per file, with
 * the server's default expiry (within FILES_PUBLIC_LINK_MAX_DAYS), in order.
 */
export async function createDefaultLinks(ids: number[]): Promise<LinkEntry[]> {
  if (ids.length === 0) return [];
  const { settings } = await apiGet<ItemSharingResponse>(`/files/${ids[0]}/sharing`);
  const links: LinkEntry[] = [];
  for (const id of ids) links.push(await createLink(id, { expires_days: settings.default_days }));
  return links;
}

function useSharingMutation<A, R>(fn: (a: A) => Promise<R>) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: fn,
    onSettled: () => void qc.invalidateQueries({ queryKey: ["files", "sharing"] }),
  });
}

export const useCreateLink = () => useSharingMutation(({ id, options }: { id: number; options: CreateLinkOptions }) => createLink(id, options));
export const useRevokeLink = () => useSharingMutation((link: string) => apiDelete(`/files/links/${encodeURIComponent(link)}`));
export const useShareWith = () =>
  useSharingMutation(({ id, login }: { id: number; login: string }) => apiPost<ShareEntry>(`/files/${id}/shares`, { login }));

/** Remove a share: its owner stops sharing, or its recipient takes it off their list. */
export function useRemoveShare() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (share: string) => apiDelete(`/files/shares/${encodeURIComponent(share)}`),
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: ["files", "sharing"] });
      void qc.invalidateQueries({ queryKey: ["files", "shared-with-me"] });
    },
  });
}

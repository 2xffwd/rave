"use client";

/*
 * Immich in Files (#99): the user's own Immich server, read through Rave
 * (backend routes/files_immich.rs; the API key never reaches the browser).
 */

import { keepPreviousData, useInfiniteQuery, useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { apiDelete, apiFile, apiGet, apiLinkUrl, apiPost, apiPut } from "@/lib/api";
import { useServerCapability } from "@/hooks/usePgp";
import { MAX_ATTACHMENT_BYTES } from "@/lib/draftUpload";
import { translate } from "@/lib/i18n";
import type { ImageOp } from "@/lib/imageEdit";
import type { FileEntry, ImmichAccountResponse, ImmichAlbumsResponse, ImmichAsset, ImmichAssetsResponse } from "@/types/files";

const BASE = "/files/sources/immich";
const ACCOUNT = ["files", "immich", "account"];

/** What the Immich place lists: words (smart search), one album, pictures or videos. */
export interface ImmichFilter {
  q?: string;
  album?: string;
  type?: "image" | "video";
}

/**
 * The account (null: none connected; undefined: Immich not on this server or
 * loading), and `problem` when the saved connection does not work. With
 * `check` (Settings) the server also asks Immich whether the key still
 * works; without, only what it can tell without asking.
 */
export function useImmichAccount(check = false) {
  const available = useServerCapability("immich", false);
  const q = useQuery({
    queryKey: check ? [...ACCOUNT, "checked"] : ACCOUNT,
    queryFn: () => apiGet<ImmichAccountResponse>(`${BASE}/account${check ? "?check=1" : ""}`),
    enabled: available,
    staleTime: check ? 30_000 : 5 * 60_000,
  });
  return { ...q, available: available && q.data?.available !== false };
}

function useRefreshImmich() {
  const qc = useQueryClient();
  return () => void qc.invalidateQueries({ queryKey: ["files", "immich"] });
}

export function useConnectImmich() {
  const refresh = useRefreshImmich();
  return useMutation({
    mutationFn: (body: { url: string; api_key: string }) => apiPut<ImmichAccountResponse>(`${BASE}/account`, body),
    onSuccess: refresh,
  });
}

export function useDisconnectImmich() {
  const refresh = useRefreshImmich();
  return useMutation({ mutationFn: () => apiDelete(`${BASE}/account`), onSuccess: refresh });
}

/** Assets newest first, a page at a time. */
export function useImmichAssets(filter: ImmichFilter, enabled = true, limit = 100) {
  return useInfiniteQuery({
    queryKey: ["files", "immich", "assets", filter, limit],
    queryFn: ({ pageParam }) => {
      const p = new URLSearchParams({ limit: String(limit) });
      for (const [k, v] of Object.entries(filter)) if (v) p.set(k, v);
      if (pageParam) p.set("next", pageParam);
      return apiGet<ImmichAssetsResponse>(`${BASE}/assets?${p}`);
    },
    initialPageParam: "",
    getNextPageParam: (last) => last.next ?? undefined,
    enabled,
    placeholderData: keepPreviousData,
  });
}

export function useImmichAlbums(enabled = true) {
  return useQuery({
    queryKey: ["files", "immich", "albums"],
    queryFn: () => apiGet<ImmichAlbumsResponse>(`${BASE}/albums`),
    enabled,
    staleTime: 60_000,
  });
}

/** A thumbnail (`thumbnail`, ~250 px) or preview (`preview`, ~1440 px JPEG) through Rave. */
export function immichThumbUrl(asset: Pick<ImmichAsset, "id" | "version">, size: "thumbnail" | "preview" = "thumbnail"): string {
  return apiLinkUrl(`${BASE}/assets/${encodeURIComponent(asset.id)}/thumb?size=${size}&v=${encodeURIComponent(asset.version)}`);
}

/** The path of the preview (`preview`, ~1440 px JPEG) through Rave. */
export function immichPreviewPath(asset: Pick<ImmichAsset, "id" | "version">): string {
  return `${BASE}/assets/${encodeURIComponent(asset.id)}/thumb?size=preview&v=${encodeURIComponent(asset.version)}`;
}

/** The original's path (`download`: as an attachment). */
export function immichOriginalPath(asset: Pick<ImmichAsset, "id" | "filename">, download = false): string {
  return `${BASE}/assets/${encodeURIComponent(asset.id)}/original?name=${encodeURIComponent(asset.filename)}${download ? "&download=1" : ""}`;
}

/** Whether an asset can go on a draft (its size, when Immich says it, within the attachment limit). */
export function immichAttachable(asset: ImmichAsset): boolean {
  return asset.size <= MAX_ATTACHMENT_BYTES;
}

/** An asset's original as a `File` to attach, named as in Immich. */
export async function immichFileForAttaching(asset: ImmichAsset): Promise<File> {
  if (!immichAttachable(asset)) throw new Error(translate("errors.server")("attachmentTooLarge", { detail: asset.filename }));
  const f = await apiFile(immichOriginalPath(asset));
  if (f.size > MAX_ATTACHMENT_BYTES) throw new Error(translate("errors.server")("attachmentTooLarge", { detail: asset.filename }));
  return new File([f], asset.filename, { type: asset.content_type || f.type });
}

/** Whether an asset can go into a mail's body as a picture (Insert image): any photo, as its preview. */
export function immichInsertable(asset: ImmichAsset): boolean {
  return asset.media === "image";
}

/**
 * A photo's preview (~1440 px JPEG, not the original) as a `File` to insert
 * in a mail's body, named as in Immich with a .jpg ending.
 */
export async function immichImageForInserting(asset: ImmichAsset): Promise<File> {
  const f = await apiFile(immichPreviewPath(asset));
  // JPEG unless the Immich server is set to make WebP previews.
  const type = f.type === "image/webp" ? "image/webp" : "image/jpeg";
  return new File([f], `${asset.filename.replace(/\.[^.]+$/, "") || "photo"}.${type === "image/webp" ? "webp" : "jpg"}`, { type });
}

/** Save to Files (no folder: *Saved from Immich*); with `imageOps` the edited picture. */
export function useSaveImmichToFiles() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ assetId, parent, name, imageOps }: { assetId: string; parent?: number | null; name?: string; imageOps?: ImageOp[] }) =>
      apiPost<FileEntry>(`${BASE}/save`, {
        asset_id: assetId,
        ...(parent != null ? { parent_id: parent } : {}),
        ...(name ? { name } : {}),
        ...(imageOps?.length ? { image_ops: imageOps } : {}),
      }),
    onSettled: () => void qc.invalidateQueries({ queryKey: ["files"] }),
  });
}

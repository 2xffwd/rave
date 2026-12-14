/*
 * Files import (issue #79): a Google Takeout archive up to
 * `/api/files/import/takeout` as the raw body, with its progress (XHR:
 * fetch has no upload progress). The server unpacks it in the background.
 */

import { useAuthStore } from "@/stores/useAuthStore";
import { ApiRequestError, type ApiErrorBody } from "@/lib/apiErrors";
import type { FilesImportView } from "@/types/files";

const API_BASE = (process.env.NEXT_PUBLIC_BASE_PATH || "") + "/api";

export class TakeoutAborted extends Error {
  constructor() {
    super("aborted");
    this.name = "TakeoutAborted";
  }
}

/** The query of an upload: the archive's name and the top folder's (in the user's language). */
export function takeoutUrl(name: string, folder: string): string {
  return `${API_BASE}/files/import/takeout?${new URLSearchParams({ name, folder })}`;
}

export function uploadTakeout(
  file: File,
  folder: string,
  onProgress: (loaded: number, total: number) => void,
  signal?: AbortSignal,
): Promise<FilesImportView> {
  return new Promise((resolve, reject) => {
    const xhr = new XMLHttpRequest();
    xhr.open("POST", takeoutUrl(file.name, folder));
    xhr.withCredentials = true;
    xhr.setRequestHeader("X-Requested-With", "XMLHttpRequest");
    xhr.setRequestHeader("Content-Type", "application/zip");
    const account = useAuthStore.getState().activeAccountId;
    if (account) xhr.setRequestHeader("X-Active-Account", account);
    xhr.upload.onprogress = (e) => onProgress(e.loaded, e.lengthComputable ? e.total : file.size);
    xhr.onload = () => {
      if (xhr.status >= 200 && xhr.status < 300) {
        resolve(JSON.parse(xhr.responseText) as FilesImportView);
        return;
      }
      let body: { error?: ApiErrorBody } = {};
      try {
        body = JSON.parse(xhr.responseText);
      } catch {
        // A proxy's page (413 from nginx): the status says enough.
      }
      reject(new ApiRequestError(body.error ?? (xhr.status === 413 ? { code: "FILES_TOO_LARGE" } : {}), xhr.status));
    };
    xhr.onerror = () => reject(new TypeError("Network error"));
    xhr.onabort = () => reject(new TakeoutAborted());
    signal?.addEventListener("abort", () => xhr.abort(), { once: true });
    xhr.send(file);
  });
}

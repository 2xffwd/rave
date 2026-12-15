import { apiLinkUrl } from "@/lib/api";

/*
 * Dragging a file out of Rave onto the desktop, a file manager or another
 * app (#123). Chromium browsers take a `DownloadURL` entry on a drag
 * (`mime:filename:url`) and, dropped outside the browser, download the URL
 * to that place with that name. Firefox and Safari ignore it. The URL is
 * absolute and on this origin, so the session cookie goes with it, and it
 * carries the account (`account_id`) as a link does.
 */

export const DOWNLOAD_URL_TYPE = "DownloadURL";

/**
 * The name as the entry carries it: Chrome splits the entry at its first
 * two colons (the URL keeps its own), so a colon in the name would cut it.
 * It becomes `_`, as browsers write a colon on disk where it is not allowed.
 */
export function dragOutName(name: string): string {
  return name.replace(/:/g, "_").trim() || "download";
}

/** The `DownloadURL` entry of a file at the API path `path` (with the account and on this origin). */
export function downloadUrlEntry(mime: string | null | undefined, name: string, path: string): string {
  const type = (mime ?? "").split(";")[0].trim().toLowerCase();
  const url = new URL(apiLinkUrl(path), window.location.href).href;
  return `${type && !type.includes(":") ? type : "application/octet-stream"}:${dragOutName(name)}:${url}`;
}

/**
 * Adds the file to a drag (next to any data the drag already has), so a drop
 * outside the browser saves it. `copy` joins the effects the drag allows;
 * internal targets still ask for `move`.
 */
export function addDownloadToDrag(dt: DataTransfer, file: { mime: string | null | undefined; name: string; path: string }): void {
  dt.setData(DOWNLOAD_URL_TYPE, downloadUrlEntry(file.mime, file.name, file.path));
  // Unset ("uninitialized") already allows everything.
  const allowed = dt.effectAllowed;
  if (allowed === "move") dt.effectAllowed = "copyMove";
  else if (allowed === "link") dt.effectAllowed = "copyLink";
  else if (allowed === "linkMove") dt.effectAllowed = "all";
}

/** `onDragStart` of an element that is one file and nothing else (a chip, a tile). */
export function dragOutHandler(file: { mime: string | null | undefined; name: string; path: string }) {
  return (e: { dataTransfer: DataTransfer | null }) => {
    if (e.dataTransfer) addDownloadToDrag(e.dataTransfer, file);
  };
}

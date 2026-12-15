/**
 * The document editors of Files (issue #79, beta): which editor opens which
 * file, and what an edited file is called when it comes back.
 *
 * The editors are ArtCraft's web apps, served by the rave-office image from
 * their own origin (OFFICE_EDITOR_URL) behind its bridge page
 * (deploy/office/bridge.html); Rave sends the file's bytes in and stores the
 * bytes that come out.
 *
 * Which formats each app opens and how they are saved is a table checked
 * against the pinned ArtCraft versions, deploy/office/formats.json, from
 * which editorFormats.ts is generated (node deploy/office/gen-formats.mjs);
 * no ArtCraft app publishes it as data. The bridge gets the format to save
 * in with the file. Adding another editor (Collabora, a later docx editor)
 * means its rows in the table and a bridge that speaks the same protocol.
 *
 * Exported for other parts of Files (stable): EDITORS, EDITOR_INFO,
 * FORMATS, SAVED_AS, editorFor, formatOf, saveFormatOf, isReadOnlyFormat,
 * typeOfExt, savedAs, extOf.
 */

import { FORMATS, REVIEWED, type EditorFormat } from "./editorFormats";

export type EditorApp = "wordcraft" | "gridcraft" | "deckcraft" | "pdfcraft" | "photocraft";

export interface EditorInfo {
  app: EditorApp;
  /** The editor's name in the UI. */
  label: string;
  /** Offered on phones (PdfCraft's layout does not work there yet). */
  mobile: boolean;
  /**
   * Tells Rave when there are unsaved changes (autosave needs it).
   * PhotoCraft has no host bridge yet: Rave drives it like a user and it is
   * labelled experimental instead of beta.
   */
  dirtySignal: boolean;
  /** About how much the browser downloads the first time (MB, gzipped), for the phone warning. */
  downloadMb: number;
}

const WORD: EditorInfo = { app: "wordcraft", label: "WordCraft", mobile: true, dirtySignal: true, downloadMb: 44 };
const GRID: EditorInfo = { app: "gridcraft", label: "GridCraft", mobile: true, dirtySignal: true, downloadMb: 14 };
const DECK: EditorInfo = { app: "deckcraft", label: "DeckCraft", mobile: true, dirtySignal: true, downloadMb: 14 };
const PDF: EditorInfo = { app: "pdfcraft", label: "PdfCraft", mobile: false, dirtySignal: true, downloadMb: 37 };
const PHOTO: EditorInfo = { app: "photocraft", label: "PhotoCraft", mobile: true, dirtySignal: false, downloadMb: 35 };

/** Each editor's details. */
export const EDITOR_INFO: Record<EditorApp, EditorInfo> = { wordcraft: WORD, gridcraft: GRID, deckcraft: DECK, pdfcraft: PDF, photocraft: PHOTO };

export { FORMATS, REVIEWED, type EditorFormat };

/**
 * File name extension → editor: every format of FORMATS that Edit offers
 * (generated from deploy/office/formats.json, the formats each pinned
 * ArtCraft app opens and how it saves them).
 */
export const EDITORS: Record<string, EditorInfo> = Object.fromEntries(
  Object.entries(FORMATS)
    .filter(([, f]) => f.offer)
    .map(([ext, f]) => [ext, EDITOR_INFO[f.app]]),
);

export const extOf = (name: string) => (name.match(/\.([^.]+)$/)?.[1] ?? "").toLowerCase();

/** The editor for a file of this name, if any (and if it works on this kind of screen). */
export function editorFor(name: string, isMobile: boolean): EditorInfo | null {
  const e = EDITORS[extOf(name)];
  if (!e || (isMobile && !e.mobile)) return null;
  return e;
}

/** Whether the editor is PhotoCraft's experimental image editing (no host bridge upstream yet). */
export const isExperimental = (e: EditorInfo) => !e.dirtySignal;

/** What the editors do with a file of this name (also formats Edit does not offer), or null. */
export function formatOf(name: string): (EditorFormat & { ext: string }) | null {
  const ext = extOf(name);
  const f = FORMATS[ext];
  return f ? { ...f, ext } : null;
}

/**
 * The extension an edited file of this name is saved as: its own (a new
 * version), another (a new file beside it, see savedAs), or null when the
 * editor cannot write anything Rave keeps for it (opened read-only).
 * Undefined for a file no editor opens.
 */
export function saveFormatOf(name: string): string | null | undefined {
  return formatOf(name)?.save;
}

/** Opened read-only: the editor cannot save this format (Affinity files in PhotoCraft). */
export const isReadOnlyFormat = (name: string) => saveFormatOf(name) === null;

/**
 * The formats an older rave-office image handles, whose bridge does not say
 * `formats` in its ready message: it saves only these in the right format.
 * Anything else needs an image with formats.json.
 */
const LEGACY = new Set(["docx", "doc", "xlsx", "xls", "pptx", "ppt", "pdf", "png", "jpg", "jpeg", "webp", "gif", "heic", "heif"]);
export const needsFormatsBridge = (name: string) => !LEGACY.has(extOf(name));

/**
 * Formats the editors open but save as another (a new file beside the
 * original): the old binary Office files as their OOXML successor, OpenDocument
 * spreadsheets as .xlsx, pictures PhotoCraft cannot write back on the web as
 * PNG (flat ones) or PSD (layered and deep ones).
 */
export const SAVED_AS: Record<string, { ext: string; type: string }> = Object.fromEntries(
  Object.entries(FORMATS)
    .filter(([ext, f]) => f.save !== null && f.save !== ext)
    .map(([ext, f]) => [ext, { ext: f.save!, type: FORMATS[f.save!]?.type ?? "application/octet-stream" }]),
);

/** The MIME type of a format the editors write, by extension. */
export const typeOfExt = (ext: string): string | undefined => FORMATS[ext.toLowerCase()]?.type;

/**
 * The name and type an edited file leaves the editor with: "Report.doc"
 * becomes "Report.docx", "Photo.heic" "Photo.png", "scan.tiff" "scan.psd"
 * (FORMATS' save). `savedName`, the bridge's name for the bytes, wins on the
 * extension (a browser that cannot encode WebP gives PNG). `changed`: the
 * format is not the original's, so the save goes to a new file next to it
 * instead of over it. Without `savedName` it is what a save will do, for the
 * note before saving.
 */
export function savedAs(filename: string, contentType: string, savedName?: string): { filename: string; contentType: string; changed: boolean } {
  const ext = extOf(filename);
  const to = saveFormatOf(filename);
  let out = to && to !== ext ? { filename: filename.slice(0, -ext.length) + to, contentType: typeOfExt(to) ?? contentType } : { filename, contentType };
  const got = savedName ? extOf(savedName) : "";
  if (got && got !== extOf(out.filename) && typeOfExt(got)) {
    out = { filename: out.filename.replace(/\.[^.]+$/, "") + "." + got, contentType: typeOfExt(got)! };
  }
  return { ...out, changed: extOf(out.filename) !== ext };
}

/** The phone warning about the editor's download was answered for this editor. */
const SIZE_OK_KEY = (app: EditorApp) => `rave.editorSizeOk.${app}`;

export function sizeWarningDone(app: EditorApp): boolean {
  try {
    return localStorage.getItem(SIZE_OK_KEY(app)) === "1";
  } catch {
    return false;
  }
}

export function setSizeWarningDone(app: EditorApp): void {
  try {
    localStorage.setItem(SIZE_OK_KEY(app), "1");
  } catch {
    // Private mode: asked again next time.
  }
}

/** How often unsaved changes are saved while the editor is open. */
export const AUTOSAVE_MS = 30_000;

/** How long the editor may take to hand over the document. */
export const SAVE_TIMEOUT_MS = 60_000;

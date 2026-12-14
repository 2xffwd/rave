/**
 * The document editors of Files (issue #79, beta): which editor opens which
 * file, and what an edited file is called when it comes back.
 *
 * The editors are ArtCraft's web apps, served by the rave-office image from
 * their own origin (OFFICE_EDITOR_URL) behind its bridge page
 * (deploy/office/bridge.html); Rave sends the file's bytes in and stores the
 * bytes that come out. Adding another editor (Collabora, a later docx
 * editor) means a row in EDITORS and a bridge that speaks the same protocol.
 */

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

/** File name extension → editor. */
export const EDITORS: Record<string, EditorInfo> = {
  docx: WORD,
  doc: WORD,
  xlsx: GRID,
  xls: GRID,
  pptx: DECK,
  ppt: DECK,
  pdf: PDF,
  png: PHOTO,
  jpg: PHOTO,
  jpeg: PHOTO,
  webp: PHOTO,
  gif: PHOTO,
  heic: PHOTO,
  heif: PHOTO,
};

export const extOf = (name: string) => (name.match(/\.([^.]+)$/)?.[1] ?? "").toLowerCase();

/** The editor for a file of this name, if any (and if it works on this kind of screen). */
export function editorFor(name: string, isMobile: boolean): EditorInfo | null {
  const e = EDITORS[extOf(name)];
  if (!e || (isMobile && !e.mobile)) return null;
  return e;
}

/** Whether the editor is PhotoCraft's experimental image editing (no host bridge upstream yet). */
export const isExperimental = (e: EditorInfo) => !e.dirtySignal;

const DOCX = { ext: "docx", type: "application/vnd.openxmlformats-officedocument.wordprocessingml.document" };
const XLSX = { ext: "xlsx", type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" };
const PPTX = { ext: "pptx", type: "application/vnd.openxmlformats-officedocument.presentationml.presentation" };
const PNG = { ext: "png", type: "image/png" };

/**
 * Formats the editors open but save as another: the old binary Office files
 * as their OOXML successor, and pictures PhotoCraft's bridge cannot write
 * back (it gives PNG, JPEG or WebP) as PNG.
 */
const SAVED_AS: Record<string, { ext: string; type: string }> = {
  doc: DOCX,
  xls: XLSX,
  ppt: PPTX,
  gif: PNG,
  heic: PNG,
  heif: PNG,
};

/** Content types by extension, for a saved file whose extension the bridge changed. */
const TYPES: Record<string, string> = {
  docx: DOCX.type,
  xlsx: XLSX.type,
  pptx: PPTX.type,
  png: PNG.type,
  jpg: "image/jpeg",
  jpeg: "image/jpeg",
  webp: "image/webp",
  pdf: "application/pdf",
};

/**
 * The name and type an edited file leaves the editor with: "Report.doc"
 * becomes "Report.docx", "Photo.heic" "Photo.png". `savedName`, the
 * bridge's name for the bytes, wins on the extension (a browser that cannot
 * encode WebP gives PNG). `changed`: the format is not the original's, so
 * the save goes to a new file next to it instead of over it.
 */
export function savedAs(filename: string, contentType: string, savedName?: string): { filename: string; contentType: string; changed: boolean } {
  const ext = extOf(filename);
  const to = SAVED_AS[ext];
  let out = to ? { filename: filename.slice(0, -ext.length) + to.ext, contentType: to.type } : { filename, contentType };
  const got = savedName ? extOf(savedName) : "";
  if (got && got !== extOf(out.filename) && TYPES[got]) {
    out = { filename: out.filename.replace(/\.[^.]+$/, "") + "." + got, contentType: TYPES[got] };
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

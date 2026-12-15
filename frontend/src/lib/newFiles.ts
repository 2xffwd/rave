/**
 * *New* in Files: the empty documents Rave creates (`POST /api/files/new`)
 * and opens in their editor. Adding a kind (a picture for PhotoCraft) is a
 * row here, its messages under `files.new`, and the same kind on the server
 * (`backend/src/files/blank.rs`).
 */

import { EDITORS, type EditorInfo } from "@/lib/editors";

export type NewFileType = "document" | "spreadsheet" | "presentation";

export interface NewFileKind {
  type: NewFileType;
  /** The extension the server gives the file. */
  ext: string;
  /** The editor's app icon (frontend/public/editors, see its NOTICE.txt). */
  icon: string;
}

const BASE = process.env.NEXT_PUBLIC_BASE_PATH || "";

export const NEW_FILE_KINDS: readonly NewFileKind[] = [
  { type: "document", ext: "docx", icon: `${BASE}/editors/wordcraft.png` },
  { type: "spreadsheet", ext: "xlsx", icon: `${BASE}/editors/gridcraft.png` },
  { type: "presentation", ext: "pptx", icon: `${BASE}/editors/deckcraft.png` },
];

/** The editor a new file of this kind opens in. */
export const editorOfKind = (kind: NewFileKind): EditorInfo => EDITORS[kind.ext];

/** "Untitled document" with its extension, so the name dialog selects the part before it. */
export const defaultNewName = (kind: NewFileKind, untitled: string) => `${untitled}.${kind.ext}`;

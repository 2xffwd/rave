import { create } from "zustand";
import type { EditorInfo } from "@/lib/editors";
import type { ViewMode } from "@/lib/urlState";
import type { FileEntry } from "@/types/files";

/**
 * What is open in the document editor (Files, issue #79): a file of My
 * files, or a mail attachment opened as a temporary copy. One at a time;
 * EditorHost shows it over the content area of the view it was opened from
 * (hidden, still running, while another view is shown).
 */
export type EditorSource =
  | { kind: "file"; file: FileEntry }
  | { kind: "attachment"; folderId: string; uid: number; attachmentId: string; filename: string; contentType: string };

export interface EditorSession {
  /** Changes with each opening, so the editor starts afresh. */
  key: number;
  source: EditorSource;
  editor: EditorInfo;
  view: ViewMode;
}

interface EditorState {
  session: EditorSession | null;
  open: (source: EditorSource, editor: EditorInfo, view: ViewMode) => void;
  close: () => void;
}

let next = 1;

export const useEditorStore = create<EditorState>((set) => ({
  session: null,
  open: (source, editor, view) => set({ session: { key: next++, source, editor, view } }),
  close: () => set({ session: null }),
}));

/** The name shown for what is open. */
export function sourceName(source: EditorSource): string {
  return source.kind === "file" ? source.file.name : source.filename;
}

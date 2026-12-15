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

/**
 * The open frame's own close flow (save, or ask), registered by the frame:
 * resolves true once the session is closed, false when it stays open.
 */
export interface EditorCloser {
  key: number;
  close: () => Promise<boolean>;
}

interface EditorState {
  session: EditorSession | null;
  closer: EditorCloser | null;
  open: (source: EditorSource, editor: EditorInfo, view: ViewMode) => void;
  close: () => void;
  setCloser: (closer: EditorCloser | null) => void;
}

let next = 1;

export const useEditorStore = create<EditorState>((set) => ({
  session: null,
  closer: null,
  open: (source, editor, view) => set({ session: { key: next++, source, editor, view } }),
  close: () => set({ session: null }),
  setCloser: (closer) => set({ closer }),
}));

/**
 * Close what is open the way its Close button does (unsaved changes saved,
 * or the user asked), before something else opens in its place. True when
 * nothing is open any more; false when the user kept it open or a save
 * failed and they chose to stay.
 */
export async function closeOpenEditor(): Promise<boolean> {
  const { session, closer } = useEditorStore.getState();
  if (!session) return true;
  if (closer && closer.key === session.key) return closer.close();
  // No frame for it (the editors went off): nothing to save.
  useEditorStore.getState().close();
  return true;
}

/** The name shown for what is open. */
export function sourceName(source: EditorSource): string {
  return source.kind === "file" ? source.file.name : source.filename;
}

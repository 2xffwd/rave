/**
 * What was being written in a chat's composer, per room (and per thread), so
 * it is still there after switching to another room or view and back. Kept
 * in memory only: a reload or signing out clears it.
 */
import type { Mention } from "@/lib/chatFormat";

export interface ChatDraft {
  text: string;
  mentions: Mention[];
}

const drafts = new Map<string, ChatDraft>();

export function chatDraft(key: string): ChatDraft | undefined {
  return drafts.get(key);
}

/** Keeps the draft for `key`; empty text forgets it. */
export function setChatDraft(key: string, draft: ChatDraft): void {
  if (draft.text.trim() === "") drafts.delete(key);
  else drafts.set(key, draft);
}

/** The key of a room's own composer, or of a thread's in it. */
export function chatDraftKey(roomId: string, threadRoot?: string | null): string {
  return threadRoot ? `${roomId}\u0000${threadRoot}` : roomId;
}

/** Forgets every draft (tests). */
export function clearChatDrafts(): void {
  drafts.clear();
}

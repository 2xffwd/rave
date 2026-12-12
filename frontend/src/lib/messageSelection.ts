import type { MessageHeader } from "@/types/message";
import { isValidCommittedSearch, normalizeSearchQuery } from "@/lib/search-parser";

// IMAP UIDs are only unique within a folder. Tag lists and search results span folders.
export type MessageSelectionKey = number | `${number}:${string}`;

export function messageSelectionKey(message: Pick<MessageHeader, "uid" | "folder_name">, acrossFolders: boolean): MessageSelectionKey {
  return acrossFolders ? `${message.uid}:${message.folder_name}` : message.uid;
}

export function selectedMessageRef(key: MessageSelectionKey, activeFolder: string): { uid: number; folder: string } {
  if (typeof key === "number") return { uid: key, folder: activeFolder };
  const separator = key.indexOf(":");
  return { uid: Number(key.slice(0, separator)), folder: key.slice(separator + 1) };
}

/** Whether the list on screen is the search results (a committed search). */
export function showsSearchResults(state: { searchActive: boolean; searchQuery: string }): boolean {
  return state.searchActive && isValidCommittedSearch(normalizeSearchQuery(state.searchQuery));
}

/**
 * Whether the list on screen spans folders (a tag's messages or the search
 * results), so its selection keys carry each message's folder.
 */
export function selectsAcrossFolders(state: { activeTagId: string | null; searchActive: boolean; searchQuery: string }): boolean {
  return !!state.activeTagId || showsSearchResults(state);
}

/**
 * Whether "Select all N matching" is on: every message of the folder's list
 * or the search is selected, not only the loaded rows. It ends with any change
 * of the selection.
 */
export function selectsAllMatching(state: {
  selectedMessageUids: MessageSelectionKey[];
  selectAllMatchingFor: MessageSelectionKey[] | null;
}): boolean {
  return state.selectAllMatchingFor !== null
    && state.selectAllMatchingFor === state.selectedMessageUids
    && state.selectedMessageUids.length > 0;
}

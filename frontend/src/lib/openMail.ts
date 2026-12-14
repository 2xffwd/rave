import { apiGet } from "@/lib/api";
import { useUiStore } from "@/stores/useUiStore";
import type { MessageDetail } from "@/types/message";

/** A message by the folder id the server gives out (Files' links back to mail), with its details. */
export function fetchMessageById(folderId: string, uid: number): Promise<MessageDetail> {
  return apiGet<MessageDetail>(`/messages/${encodeURIComponent(folderId)}/${uid}`);
}

/** Go to Mail with a message open (its folder, no search, tag or filter in the way). */
export function showMessage(folderName: string, uid: number): void {
  const ui = useUiStore.getState();
  ui.clearSearch();
  ui.setViewMode("mail");
  if (folderName !== ui.activeFolder || ui.activeTagId !== null || ui.activeYear !== null || ui.activeSource !== null || ui.listFilters.length > 0) {
    ui.setActiveFolder(folderName);
  }
  useUiStore.getState().selectMessage(uid);
}

/** `showMessage` for a message known by its folder id: its folder's name is asked first. */
export async function showMessageById(folderId: string, uid: number): Promise<void> {
  const m = await fetchMessageById(folderId, uid);
  showMessage(m.folder_name, m.uid);
}

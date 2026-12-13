import type { QueryClient } from "@tanstack/react-query";
import type { FolderId } from "@/types/folder";
import type { FoldersResponse } from "@/types/folder";

/**
 * Resolve a folder name to its current FolderId by reading the warm
 * `["folders"]` query cache synchronously - no network request, safe to call
 * from inside a queryFn/mutationFn (unlike a hook, which cannot be called
 * outside render).
 *
 * FolderIds are single-use and non-deterministic (a fresh one is minted on
 * every server response), so this is the only correct way to go from a
 * folder *name* to a usable id. If you already have a record (Folder,
 * MessageHeader, MessageDetail, SearchResultItem) with its own `folder_id`,
 * use that directly instead - it's already valid and this lookup is
 * unnecessary.
 *
 * Throws if the folders list hasn't loaded yet or the name doesn't match any
 * known folder, rather than silently sending a request with "undefined" in
 * the URL.
 */
export function resolveFolderId(queryClient: QueryClient, name: string): FolderId {
  const folders = queryClient.getQueryData<FoldersResponse>(["folders"])?.folders;
  const id = folders?.find((f) => f.name === name)?.id;
  if (!id) {
    throw new Error(`Unknown folder "${name}" - folder list not loaded or folder does not exist`);
  }
  return id;
}

/**
 * Bring the folder list's unread count for `folder` in line with a message
 * list page just read (`folder_unread`, counted by the server from the same
 * cache as the rows' unread dots). Mail the folder list has not heard of yet,
 * such as mail synced while the folder was opened, otherwise showed unread
 * rows under a folder without a count. Skipped while a mutation runs: its
 * optimistic count is newer than the page. Leaves the cache untouched when
 * the count already agrees.
 */
export function applyFolderUnread(queryClient: QueryClient, folder: string, unread: number | undefined): void {
  if (unread === undefined || queryClient.isMutating() > 0) return;
  queryClient.setQueryData<FoldersResponse>(["folders"], (old) => {
    if (!old?.folders.some((f) => f.name === folder && f.unread_count !== unread)) return undefined;
    return { ...old, folders: old.folders.map((f) => (f.name === folder ? { ...f, unread_count: unread } : f)) };
  });
}

/**
 * The folder a message sent gets its copy in, as the server picks it: the one
 * marked `\Sent`, else "Sent".
 */
export function sentFolderName(queryClient: QueryClient): string {
  const folders = queryClient.getQueryData<FoldersResponse>(["folders"])?.folders;
  return folders?.find((f) => f.attributes.some((a) => a.toLowerCase() === "\\sent"))?.name ?? "Sent";
}

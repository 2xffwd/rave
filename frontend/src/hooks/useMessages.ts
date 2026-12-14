"use client";

import { useCallback } from "react";

import {
  useQuery,
  useInfiniteQuery,
  useMutation,
  useQueryClient,
  keepPreviousData,
} from "@tanstack/react-query";
import type { InfiniteData, QueryClient } from "@tanstack/react-query";
import { apiGet, apiPatch, apiPost, apiDelete } from "@/lib/api";
import { useWsStatus } from "@/lib/ws-context";
import { fallbackPoll } from "@/lib/liveUpdates";
import { useUiStore } from "@/stores/useUiStore";
import { applyFolderUnread, resolveFolderId } from "@/lib/folders";
import { useFolders } from "@/hooks/useFolders";
import { noteOwnFlagChange } from "@/lib/ownFlagChanges";
import { refreshSearchResults } from "@/lib/searchCache";
import type { FoldersResponse } from "@/types/folder";
import type { MessagesResponse, MessageDetail, MessageHeader } from "@/types/message";
import type { BulkMessageOpResponse } from "@/types/generated/BulkMessageOpResponse";
import type { FilterSuggestion } from "@/types/generated/FilterSuggestion";
import { offerFilterSuggestion } from "@/stores/useFilterSuggestionStore";
import {
  folderYearsKey,
  listScopeParams,
  messageListKey,
  type ListScope,
  patchMessageLists,
  restoreMessageLists,
  shownListKey,
  snapshotMessageLists,
} from "@/lib/messageLists";

const PER_PAGE = 50;

/**
 * The offset of the row after a list's last loaded page, or undefined at the
 * end. A page covers the rows up to `(page + 1) * per_page`, whatever its
 * `per_page` (a folder preview's is shorter than PER_PAGE).
 */
export function nextListOffset(lastPage: MessagesResponse): number | undefined {
  const next = (lastPage.page + 1) * lastPage.per_page;
  return next < lastPage.total_count ? next : undefined;
}

/** Whether a loaded list holds the message. */
function listHolds(list: InfiniteData<MessagesResponse>, uid: number): boolean {
  return list.pages.some((p) => p.messages.some((m) => m.uid === uid));
}

/**
 * A folder's message list, or the list of a part of it: one year (archive by
 * year), one connected account's mail (per-account inbox), the quick filters;
 * the same paged list limited to those messages, filtered by the server.
 */
export function useMessages(folder: string, scope: ListScope | number | null = null) {
  const queryClient = useQueryClient();
  const { status } = useWsStatus();
  // Folder ids come from the folder list; asking before it has loaded (right
  // after a reload) would fail and flash an error.
  const foldersLoaded = !!useFolders().data;
  return useInfiniteQuery({
    queryKey: messageListKey(folder, scope),
    // Conversation view off: one row per message. Read when fetching; a
    // change of the setting drops the cached lists (applyConversationView).
    //
    // The page param is the offset of the first row wanted, not a page
    // number: the folder list seeds a list with a shorter first page (its
    // preview, useFolders), and counting pages of PER_PAGE after it skipped
    // the rows between the preview's end and PER_PAGE. An offset inside a
    // page asks for that page and drops the rows already shown.
    queryFn: async ({ pageParam = 0 }) => {
      const page = Math.floor(pageParam / PER_PAGE);
      const skip = pageParam - page * PER_PAGE;
      const res = await apiGet<MessagesResponse>(
        `/folders/${encodeURIComponent(resolveFolderId(queryClient, folder))}/messages?page=${page}&per_page=${PER_PAGE}${
          useUiStore.getState().conversationView ? "" : "&threads=false"
        }${listScopeParams(scope)}`,
      );
      // The folder's count agrees with the rows' unread dots.
      applyFolderUnread(queryClient, folder, res.folder_unread);
      return skip > 0 ? { ...res, messages: res.messages.slice(skip) } : res;
    },
    initialPageParam: 0,
    getNextPageParam: nextListOffset,
    enabled: !!folder && foldersLoaded,
    refetchInterval: fallbackPoll(status),
    placeholderData: keepPreviousData,
  });
}

/**
 * Ask the server to check a folder now (not only when its cache is old), then
 * reload the list. New mail the check finds also arrives over the WebSocket.
 */
export async function refreshFolder(queryClient: QueryClient, folder: string): Promise<void> {
  await apiGet<MessagesResponse>(
    `/folders/${encodeURIComponent(resolveFolderId(queryClient, folder))}/messages?page=0&per_page=1&refresh=true`,
  );
  // Wait for the list only; the folder counts update in the background.
  void queryClient.invalidateQueries({ queryKey: ["folders"] });
  await queryClient.invalidateQueries({ queryKey: ["messages", folder] });
}

/** `refreshFolder` bound to this app's query client. */
export function useRefreshFolder(): (folder: string) => Promise<void> {
  const queryClient = useQueryClient();
  return useCallback((folder: string) => refreshFolder(queryClient, folder), [queryClient]);
}

function fetchMessage(queryClient: QueryClient, folder: string, uid: number): Promise<MessageDetail> {
  return apiGet<MessageDetail>(
    `/messages/${encodeURIComponent(resolveFolderId(queryClient, folder))}/${uid}`,
  );
}

/**
 * Load the message after `uid` in the folder's list into the cache, so moving
 * on to it (j / arrow down, or after archiving or deleting) shows it at once.
 */
export function prefetchNextMessage(queryClient: QueryClient, folder: string, uid: number): void {
  const list = queryClient.getQueryData<InfiniteData<MessagesResponse>>(shownListKey(folder));
  if (!list) return;
  const messages = list.pages.flatMap((p) => p.messages);
  const idx = messages.findIndex((m) => m.uid === uid);
  const next = idx >= 0 ? messages[idx + 1] : undefined;
  if (!next) return;
  void queryClient.prefetchQuery({
    queryKey: ["message", folder, next.uid],
    queryFn: () => fetchMessage(queryClient, folder, next.uid),
    staleTime: 60_000,
  });
}

/**
 * Load a message into the cache ahead of opening it (the pointer rests on its
 * row, or a finger touches it), so the click shows it at once.
 */
export function prefetchMessage(queryClient: QueryClient, folder: string, uid: number): void {
  if (!folder || uid <= 0) return;
  void queryClient.prefetchQuery({
    queryKey: ["message", folder, uid],
    queryFn: () => fetchMessage(queryClient, folder, uid),
    staleTime: 60_000,
  });
}

/** A message's details from the cache, or loaded now (e.g. to act on its whole conversation). */
export function ensureMessage(queryClient: QueryClient, folder: string, uid: number): Promise<MessageDetail> {
  return queryClient.fetchQuery({
    queryKey: ["message", folder, uid],
    queryFn: () => fetchMessage(queryClient, folder, uid),
    staleTime: 60_000,
  });
}

/** `prefetchMessage` bound to the app's query client. */
export function usePrefetchMessage(): (folder: string, uid: number) => void {
  const queryClient = useQueryClient();
  return useCallback((folder: string, uid: number) => prefetchMessage(queryClient, folder, uid), [queryClient]);
}

export function useMessage(folder: string, uid: number) {
  const queryClient = useQueryClient();
  const foldersLoaded = !!useFolders().data;
  return useQuery({
    queryKey: ["message", folder, uid],
    queryFn: () => fetchMessage(queryClient, folder, uid),
    // A prefetched (or just read) message is shown without loading it again;
    // its flags are patched in place by useUpdateFlags.
    staleTime: 60_000,
    enabled: !!folder && uid > 0 && foldersLoaded,
    retry: (failureCount, error) => {
      // Don't retry "not found" — the message was deleted from IMAP.
      if (error instanceof Error && error.message.includes("not found")) return false;
      return failureCount < 2;
    },
  });
}

/** Look up a message by its Message-ID header. Returns null if not in the local cache. */
export function useMessageByMessageId(messageId: string | null) {
  return useQuery({
    queryKey: ["message-by-id", messageId],
    queryFn: () =>
      apiPost<MessageDetail>(`/messages/by-message-id`, { message_id: messageId! }).catch(
        () => null,
      ),
    enabled: !!messageId,
    retry: false,
  });
}

export function useUpdateFlags() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      folder,
      uid,
      flags,
      add,
    }: {
      folder: string;
      uid: number;
      flags: string[];
      add: boolean;
    }) =>
      apiPatch(`/messages/${encodeURIComponent(resolveFolderId(queryClient, folder))}/${uid}/flags`, {
        flags,
        add,
      }),
    // Show read/unread (and other flags) at once, not after the server
    // answered: going back to the list right after reading a message
    // otherwise still showed it unread for a moment. The list, the open
    // message and the folder's unread count are patched here and not
    // refetched afterwards (that cost three requests per message read, and
    // the server's FlagsChanged echo then refetched list and folders again).
    onMutate: ({ folder, uid, flags, add }) => {
      noteOwnFlagChange(folder);
      const apply = (current: string[]) =>
        add
          ? [...current, ...flags.filter((f) => !current.includes(f))]
          : current.filter((f) => !flags.includes(f));
      // wasSeen: whether the message was read before (null while unknown);
      // inList: whether it is a row of the cached list (a reply inside a
      // collapsed thread is not, and the row's unread count is the thread's).
      const found: { wasSeen: boolean | null; inList: boolean } = { wasSeen: null, inList: false };

      queryClient.setQueryData<MessageDetail>(["message", folder, uid], (old) => {
        if (!old) return old;
        found.wasSeen = old.flags.includes("\\Seen");
        return { ...old, flags: apply(old.flags) };
      });

      // Every loaded list of the folder: the whole one and the year shown.
      patchMessageLists(queryClient, folder, (old) => {
        return {
          ...old,
          pages: old.pages.map((page) => ({
            ...page,
            messages: page.messages.map((m) => {
              if (m.uid !== uid) return m;
              found.inList = true;
              const current = m.flags.split(/[ ,]+/).filter(Boolean);
              const next = apply(current);
              let unread = m.unread_count;
              if (flags.includes("\\Seen")) {
                const seen = current.includes("\\Seen");
                found.wasSeen ??= seen;
                if (add && !seen) unread = Math.max(0, unread - 1);
                if (!add && seen) unread = unread + 1;
              }
              return { ...m, flags: next.join(","), unread_count: unread };
            }),
          })),
        };
      });

      const { wasSeen, inList } = found;
      if (!flags.includes("\\Seen")) return { foldersPatched: true, inList };
      if (wasSeen === null) return { foldersPatched: false, inList };
      const delta = add && !wasSeen ? -1 : !add && wasSeen ? 1 : 0;
      if (delta !== 0) {
        queryClient.setQueryData<FoldersResponse>(["folders"], (old) =>
          old && {
            ...old,
            folders: old.folders.map((f) =>
              f.name === folder ? { ...f, unread_count: Math.max(0, f.unread_count + delta) } : f,
            ),
          },
        );
      }
      return { foldersPatched: true, inList };
    },
    onSuccess: (_data, { folder, flags }, context) => {
      void queryClient.invalidateQueries({ queryKey: ["tag-messages"] });
      if (flags.includes("\\Seen")) {
        // The unread counts of the archive's years (if shown) and of the tags.
        void queryClient.invalidateQueries({ queryKey: folderYearsKey(folder) });
        void queryClient.invalidateQueries({ queryKey: ["tags"] });
      }
      // A message not in the caches could not be patched there.
      if (!context?.foldersPatched) void queryClient.invalidateQueries({ queryKey: ["folders"] });
      if (!context?.inList) void queryClient.invalidateQueries({ queryKey: ["messages", folder] });
    },
    onError: (_err, { folder, uid }) => {
      // Undo the optimistic patches by reloading what the server has.
      void queryClient.invalidateQueries({ queryKey: ["messages", folder] });
      void queryClient.invalidateQueries({ queryKey: ["message", folder, uid] });
      void queryClient.invalidateQueries({ queryKey: ["folders"] });
      void queryClient.invalidateQueries({ queryKey: ["tags"] });
    },
  });
}

/** Why the open message leaves the list: Delete or Junk follow Settings → Reading. */
export type Removal = "delete" | "junk";

/**
 * The open message is leaving the list (moved or deleted). Normally the next
 * message opens (or the previous one at the end); after Delete or Junk with
 * "Return to message list" chosen, nothing is selected, so phones show the
 * list again and split views keep the list with no message open.
 */
export function selectAfterRemoval(queryClient: QueryClient, folder: string, uid: number, removal?: Removal): void {
  const { selectedMessageUid, selectMessage, afterDelete } = useUiStore.getState();
  if (selectedMessageUid !== uid) return;
  if (removal && afterDelete === "list") {
    selectMessage(null);
    return;
  }
  const prev = queryClient.getQueryData<InfiniteData<MessagesResponse>>(shownListKey(folder));
  if (!prev) {
    selectMessage(null);
    return;
  }
  const allMessages = prev.pages.flatMap((p) => p.messages);
  const idx = allMessages.findIndex((m) => m.uid === uid);
  const nextMsg = allMessages[idx + 1] ?? allMessages[idx - 1] ?? null;
  selectMessage(nextMsg?.uid ?? null);
}

export function useMoveMessage() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      fromFolder,
      toFolder,
      uid,
    }: {
      fromFolder: string;
      toFolder: string;
      uid: number;
      /** Set for Delete (to Trash) and Junk: Settings → Reading's "After Delete or Junk" applies. */
      removal?: Removal;
    }) =>
      // new_uid: the message's UID in the destination (null if it could not be found),
      // used to undo the move.
      apiPost<{ status: string; new_uid?: number | null; filter_suggestion?: FilterSuggestion }>("/messages/move", {
        from_folder: resolveFolderId(queryClient, fromFolder),
        to_folder: resolveFolderId(queryClient, toFolder),
        uid,
      }),
    onMutate: async ({ fromFolder, toFolder, uid, removal }) => {
      selectAfterRemoval(queryClient, fromFolder, uid, removal);

      // Cancel in-flight fetches so they don't overwrite our optimistic update.
      await Promise.all([
        queryClient.cancelQueries({ queryKey: ["messages", fromFolder] }),
        queryClient.cancelQueries({ queryKey: ["messages", toFolder] })
      ]);

      // The source folder's lists (whole, and a year of it) and the destination's.
      const prevFrom = snapshotMessageLists(queryClient, fromFolder);
      const prevTo = queryClient.getQueryData<InfiniteData<MessagesResponse>>(
        ["messages", toFolder],
      );

      // Find the message in the source folder cache.
      let movedMsg: MessageHeader | undefined;
      for (const [, list] of prevFrom) {
        for (const page of list?.pages ?? []) {
          movedMsg = page.messages.find((m) => m.uid === uid);
          if (movedMsg) break;
        }
        if (movedMsg) break;
      }

      // Remove from source folder cache.
      patchMessageLists(queryClient, fromFolder, (old) => ({
        ...old,
        pages: old.pages.map((page) => ({
          ...page,
          messages: page.messages.filter((m) => m.uid !== uid),
          total_count: Math.max(0, page.total_count - (listHolds(old, uid) ? 1 : 0)),
        })),
      }));

      // Insert into destination folder cache (first page) with a placeholder
      // UID. The background refetch will reconcile with the real UID.
      if (movedMsg && prevTo) {
        const entry: MessageHeader = {
          ...movedMsg,
          folder_id: resolveFolderId(queryClient, toFolder),
          folder_name: toFolder,
        };
        queryClient.setQueryData<InfiniteData<MessagesResponse>>(
          ["messages", toFolder],
          {
            ...prevTo,
            pages: prevTo.pages.map((page, i) =>
              i === 0
                ? {
                  ...page,
                  messages: [entry, ...page.messages],
                  total_count: page.total_count + 1,
                }
                : { ...page, total_count: page.total_count + 1 },
            ),
          },
        );
      }

      return { prevFrom, prevTo };
    },
    // Filed by hand often enough: a filter to suggest (#89).
    onSuccess: (data) => offerFilterSuggestion(data.filter_suggestion),
    onError: (_err, { toFolder }, context) => {
      // Rollback on failure.
      restoreMessageLists(queryClient, context?.prevFrom);
      if (context?.prevTo) {
        queryClient.setQueryData(["messages", toFolder], context.prevTo);
      }
    },
    onSettled: (_data, _err, { fromFolder, toFolder }) => {
      // Always refetch to reconcile with server state.
      queryClient.invalidateQueries({ queryKey: ["messages", fromFolder] });
      queryClient.invalidateQueries({ queryKey: ["messages", toFolder] });
      queryClient.invalidateQueries({ queryKey: ["folders"] });
    },
  });
}

export function useDeleteMessage() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ folder, uid }: { folder: string; uid: number }) =>
      apiDelete(`/messages/${encodeURIComponent(resolveFolderId(queryClient, folder))}/${uid}`),
    onMutate: async ({ folder, uid }) => {
      selectAfterRemoval(queryClient, folder, uid, "delete");

      // Optimistic removal from cache.
      await queryClient.cancelQueries({ queryKey: ["messages", folder] });
      const prev = snapshotMessageLists(queryClient, folder);
      patchMessageLists(queryClient, folder, (old) => ({
        ...old,
        pages: old.pages.map((page) => ({
          ...page,
          messages: page.messages.filter((m) => m.uid !== uid),
          total_count: Math.max(0, page.total_count - (listHolds(old, uid) ? 1 : 0)),
        })),
      }));
      return { prev };
    },
    onError: (_err, _vars, context) => {
      restoreMessageLists(queryClient, context?.prev);
    },
    onSettled: (_, _err, { folder }) => {
      queryClient.invalidateQueries({ queryKey: ["messages", folder] });
      queryClient.invalidateQueries({ queryKey: ["folders"] });
    },
  });
}

/** Update flags on multiple messages in one request instead of one per message. */
export function useBulkUpdateFlags() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      folder,
      uids,
      flags,
      add,
    }: {
      folder: string;
      uids: number[];
      flags: string[];
      add: boolean;
    }) =>
      apiPatch<BulkMessageOpResponse>(`/messages/${encodeURIComponent(resolveFolderId(queryClient, folder))}/flags/bulk`, {
        uids,
        flags,
        add,
      }),
    onSuccess: (_, { folder, uids, flags }) => {
      for (const uid of uids) void queryClient.invalidateQueries({ queryKey: ["message", folder, uid] });
      void queryClient.invalidateQueries({ queryKey: ["tag-messages"] });
      // The tags' unread counts.
      if (flags.includes("\\Seen")) void queryClient.invalidateQueries({ queryKey: ["tags"] });
      queryClient.invalidateQueries({ queryKey: ["messages", folder] });
      queryClient.invalidateQueries({ queryKey: ["folders"] });
      refreshSearchResults(queryClient);
    },
  });
}

/** Move multiple messages from one folder to another in one request instead of one per message. */
export function useBulkMoveMessages() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      fromFolder,
      toFolder,
      uids,
    }: {
      fromFolder: string;
      toFolder: string;
      uids: number[];
    }) =>
      apiPost<BulkMessageOpResponse>("/messages/move/bulk", {
        from_folder: resolveFolderId(queryClient, fromFolder),
        to_folder: resolveFolderId(queryClient, toFolder),
        uids,
      }),
    onSuccess: (data) => offerFilterSuggestion(data.filter_suggestion),
    onSettled: (_data, _err, { fromFolder, toFolder }) => {
      void queryClient.invalidateQueries({ queryKey: ["tag-messages"] });
      queryClient.invalidateQueries({ queryKey: ["messages", fromFolder] });
      queryClient.invalidateQueries({ queryKey: ["messages", toFolder] });
      queryClient.invalidateQueries({ queryKey: ["folders"] });
      refreshSearchResults(queryClient);
    },
  });
}

/** Permanently delete multiple messages in one request instead of one per message. */
export function useBulkDeleteMessages() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ folder, uids }: { folder: string; uids: number[] }) =>
      apiPost<BulkMessageOpResponse>(`/messages/${encodeURIComponent(resolveFolderId(queryClient, folder))}/delete/bulk`, {
        uids,
      }),
    onSettled: (_data, _err, { folder }) => {
      void queryClient.invalidateQueries({ queryKey: ["tag-messages"] });
      queryClient.invalidateQueries({ queryKey: ["messages", folder] });
      queryClient.invalidateQueries({ queryKey: ["folders"] });
      refreshSearchResults(queryClient);
    },
  });
}


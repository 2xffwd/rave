"use client";

import { useQuery, useMutation, useQueryClient } from "@tanstack/react-query";
import type { QueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { translate } from "@/lib/i18n";
import { apiGet, apiPost, apiPut, apiDelete } from "@/lib/api";
import { resolveFolderId } from "@/lib/folders";
import { noteOwnFlagChange } from "@/lib/ownFlagChanges";
import { refreshSearchResults } from "@/lib/searchCache";
import type { Tag, MessageTag } from "@/types/tag";
import type { TagMessagesResult } from "@/types/generated/TagMessagesResult";
import { offerFilterSuggestion } from "@/stores/useFilterSuggestionStore";
import type { MessageDetail, MessageHeader } from "@/types/message";
import { patchMessageLists } from "@/lib/messageLists";

interface ListTagsResponse {
  tags: Tag[];
}

interface MessageTagsResponse {
  tags: MessageTag[];
}

interface TagMessagesResponse {
  messages: (MessageHeader & { tags: MessageTag[] })[];
  total_count: number;
  page: number;
  per_page: number;
}

/** Flags in a cached flag list (`\\Seen,$label2`). */
function splitFlags(flags: string): string[] {
  return flags.split(/[ ,]+/).filter(Boolean);
}

/** Add or remove a keyword in a flag list (IMAP compares keywords case-insensitively). */
export function withKeyword(flags: string[], keyword: string, add: boolean): string[] {
  const rest = flags.filter((f) => f.toLowerCase() !== keyword.toLowerCase());
  return add ? [...rest, keyword] : rest;
}

/** Add or remove a tag in a message's tag list, kept sorted by name. */
export function withTag(tags: MessageTag[], tag: MessageTag, add: boolean): MessageTag[] {
  const rest = tags.filter((t) => t.id !== tag.id);
  if (!add) return rest;
  return [...rest, tag].sort((a, b) => a.name.toLowerCase().localeCompare(b.name.toLowerCase()));
}

function toMessageTag(tag: Tag): MessageTag {
  return { id: tag.id, name: tag.name, color: tag.color, keyword: tag.keyword };
}

/**
 * Show a tag change at once, like star and read: the list rows, the open
 * message and its tag picker are patched before the server answers (it
 * stores the tag as an IMAP keyword). Errors reload from the server.
 */
function patchTagged(
  queryClient: QueryClient,
  tagId: string,
  messages: { uid: number; folder: string }[],
  add: boolean,
): void {
  const tag = queryClient.getQueryData<ListTagsResponse>(["tags"])?.tags.find((t) => t.id === tagId);
  if (!tag) return;
  const messageTag = toMessageTag(tag);
  const byFolder = new Map<string, Set<number>>();
  for (const { uid, folder } of messages) {
    if (!byFolder.has(folder)) byFolder.set(folder, new Set());
    byFolder.get(folder)!.add(uid);
  }
  for (const [folder, uids] of byFolder) {
    noteOwnFlagChange(folder);
    patchMessageLists(queryClient, folder, (old) => ({
        ...old,
        pages: old.pages.map((page) => ({
          ...page,
          messages: page.messages.map((m) =>
            uids.has(m.uid)
              ? {
                  ...m,
                  flags: withKeyword(splitFlags(m.flags), tag.keyword, add).join(","),
                  tags: withTag(m.tags, messageTag, add),
                }
              : m,
          ),
        })),
      }));
    for (const uid of uids) {
      queryClient.setQueryData<MessageDetail>(["message", folder, uid], (old) =>
        old && { ...old, flags: withKeyword(old.flags, tag.keyword, add) },
      );
      queryClient.setQueryData<MessageTagsResponse>(["message-tags", folder, uid], (old) =>
        old && { tags: withTag(old.tags, messageTag, add) },
      );
    }
  }
}

function noteLocalOnly(result: TagMessagesResult | undefined): void {
  if (result?.local_only) {
    toast.info(translate("tags")("localOnly"));
  }
}

/** After a tag change: counts and the tag view come from the server. */
function refreshTagViews(queryClient: QueryClient, tagId: string): void {
  void queryClient.invalidateQueries({ queryKey: ["tags"] });
  void queryClient.invalidateQueries({ queryKey: ["tag-messages", tagId] });
}

/** Undo optimistic tag patches by reloading what the server has. */
function reloadTagged(queryClient: QueryClient, tagId: string, messages: { uid: number; folder: string }[]): void {
  for (const folder of new Set(messages.map((m) => m.folder))) {
    void queryClient.invalidateQueries({ queryKey: ["messages", folder] });
  }
  void queryClient.invalidateQueries({ queryKey: ["message"] });
  void queryClient.invalidateQueries({ queryKey: ["message-tags"] });
  refreshTagViews(queryClient, tagId);
}

export function useTags() {
  return useQuery({
    queryKey: ["tags"],
    queryFn: () => apiGet<ListTagsResponse>("/tags"),
  });
}

export function useCreateTag() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ name, color }: { name: string; color?: string }) =>
      apiPost<{ id: string; name: string; color: string }>("/tags", {
        name,
        ...(color ? { color } : {}),
      }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ["tags"] });
    },
  });
}

/**
 * Rename or recolour a tag; with `branch`, the tags below it are renamed too
 * ("Car/Service" follows "Car"). Only the name shown changes: the keyword on
 * the server stays, so no message is touched.
 */
export function useUpdateTag() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      id,
      name,
      color,
      branch = false,
    }: {
      id: string;
      name: string;
      color: string;
      branch?: boolean;
    }) => apiPut<{ id: string; name: string; color: string; renamed: number }>(`/tags/${id}`, { name, color, branch }),
    onSuccess: () => {
      queryClient.invalidateQueries({ queryKey: ["tags"] });
      // Tag names shown on the messages.
      queryClient.invalidateQueries({ queryKey: ["message-tags"] });
      queryClient.invalidateQueries({ queryKey: ["messages"] });
    },
  });
}

/** Show or hide tags in the sidebar (kept on the server, per user). */
export function useSetTagsInSidebar() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ ids, show }: { ids: string[]; show: boolean }) => apiPut<{ changed: number }>("/tags/sidebar", { ids, show }),
    onMutate: ({ ids, show }) => {
      queryClient.setQueryData<ListTagsResponse>(["tags"], (old) =>
        old && { tags: old.tags.map((t) => (ids.includes(t.id) ? { ...t, show_in_sidebar: show } : t)) },
      );
    },
    onSettled: () => queryClient.invalidateQueries({ queryKey: ["tags"] }),
  });
}

export function useDeleteTag() {
  const queryClient = useQueryClient();
  return useMutation({
    // "deleted": its keyword is off every message on the server; "removing":
    // the tag is gone in Rave and the server is still being cleaned.
    mutationFn: (id: string) => apiDelete<{ status: "deleted" | "removing" }>(`/tags/${id}`),
    onSuccess: () => {
      // The tag is gone and its keyword is off the cached messages.
      queryClient.invalidateQueries({ queryKey: ["tags"] });
      queryClient.invalidateQueries({ queryKey: ["message-tags"] });
      queryClient.invalidateQueries({ queryKey: ["messages"] });
      queryClient.invalidateQueries({ queryKey: ["message"] });
    },
  });
}

export function useMessageTags(folder: string | null, uid: number | null) {
  const queryClient = useQueryClient();
  return useQuery({
    queryKey: ["message-tags", folder, uid],
    queryFn: () =>
      apiGet<MessageTagsResponse>(
        `/messages/${encodeURIComponent(resolveFolderId(queryClient, folder!))}/${uid}/tags`,
      ),
    enabled: !!folder && uid != null && uid > 0,
  });
}

export function useAddTagToMessage() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      tagId,
      messageUid,
      messageFolder,
    }: {
      tagId: string;
      messageUid: number;
      messageFolder: string;
    }) =>
      apiPost<TagMessagesResult>(`/tags/${tagId}/messages`, {
        message_uid: messageUid,
        message_folder: resolveFolderId(queryClient, messageFolder),
      }),
    onMutate: ({ tagId, messageUid, messageFolder }) =>
      patchTagged(queryClient, tagId, [{ uid: messageUid, folder: messageFolder }], true),
    onSuccess: (result, { tagId }) => {
      offerFilterSuggestion(result.filter_suggestion);
      noteLocalOnly(result);
      refreshTagViews(queryClient, tagId);
    },
    onError: (_err, { tagId, messageUid, messageFolder }) =>
      reloadTagged(queryClient, tagId, [{ uid: messageUid, folder: messageFolder }]),
  });
}

export function useRemoveTagFromMessage() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      tagId,
      messageUid,
      messageFolder,
    }: {
      tagId: string;
      messageUid: number;
      messageFolder: string;
    }) =>
      apiDelete(
        `/tags/${tagId}/messages/${encodeURIComponent(resolveFolderId(queryClient, messageFolder))}/${messageUid}`,
      ),
    onMutate: ({ tagId, messageUid, messageFolder }) =>
      patchTagged(queryClient, tagId, [{ uid: messageUid, folder: messageFolder }], false),
    onSuccess: (_, { tagId }) => refreshTagViews(queryClient, tagId),
    onError: (_err, { tagId, messageUid, messageFolder }) =>
      reloadTagged(queryClient, tagId, [{ uid: messageUid, folder: messageFolder }]),
  });
}

export function useBulkAddTag() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({
      tagId,
      messages,
    }: {
      tagId: string;
      messages: { uid: number; folder: string }[];
    }) =>
      apiPost<TagMessagesResult>(`/tags/${tagId}/messages/bulk`, {
        messages: messages.map((m) => ({
          uid: m.uid,
          folder: resolveFolderId(queryClient, m.folder),
        })),
      }),
    onMutate: ({ tagId, messages }) => patchTagged(queryClient, tagId, messages, true),
    onSuccess: (result, { tagId }) => {
      offerFilterSuggestion(result.filter_suggestion);
      noteLocalOnly(result);
      refreshTagViews(queryClient, tagId);
      refreshSearchResults(queryClient);
    },
    onError: (_err, { tagId, messages }) => reloadTagged(queryClient, tagId, messages),
  });
}

/** Remove a tag from the selected messages (the selection bar's tag menu). */
export function useBulkRemoveTag() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ tagId, messages }: { tagId: string; messages: { uid: number; folder: string }[] }) =>
      apiPost<TagMessagesResult>(`/tags/${tagId}/messages/bulk`, {
        messages: messages.map((m) => ({ uid: m.uid, folder: resolveFolderId(queryClient, m.folder) })),
        add: false,
      }),
    onMutate: ({ tagId, messages }) => patchTagged(queryClient, tagId, messages, false),
    onSuccess: (_result, { tagId }) => {
      refreshTagViews(queryClient, tagId);
      refreshSearchResults(queryClient);
    },
    onError: (_err, { tagId, messages }) => reloadTagged(queryClient, tagId, messages),
  });
}

export function useTagMessages(tagId: string | null) {
  return useQuery({
    queryKey: ["tag-messages", tagId],
    queryFn: () =>
      apiGet<TagMessagesResponse>(`/tags/${tagId}/messages?per_page=200`),
    enabled: !!tagId,
  });
}

"use client";

import { useCallback, useMemo } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import type { InfiniteData } from "@tanstack/react-query";
import { toast } from "sonner";
import { apiGet, apiPost } from "@/lib/api";
import { resolveFolderId } from "@/lib/folders";
import { refreshSearchResults } from "@/lib/searchCache";
import { translate } from "@/lib/i18n";
import { rememberUndo } from "@/lib/shortcuts/handlers";
import { useUiStore } from "@/stores/useUiStore";
import type { MessagesResponse } from "@/types/message";
import { patchMessageLists, restoreMessageLists, shownListKey, snapshotMessageLists } from "@/lib/messageLists";

/** A muted conversation and its cached messages (`GET /api/mute`). */
export interface MutedThread {
  thread_id: string;
  subject: string;
  /** RFC 3339, UTC. */
  muted_at: string;
  messages: { folder: string; uid: number }[];
}

interface MuteResponse {
  thread_ids: string[];
  /** Message-IDs moved to the archive (the inbox's part of the conversation), for Undo. */
  archived_message_ids: string[];
}

/** Muted mail leaves the inbox when muted (the server archives it there). */
const LEAVES = "INBOX";

export function mutedKey(folder: string, uid: number): string {
  return `${folder}\u0000${uid}`;
}

export function useMutedThreads() {
  return useQuery({
    queryKey: ["muted"],
    queryFn: () => apiGet<{ threads: MutedThread[] }>("/mute"),
    staleTime: 30_000,
  });
}

/** The conversation key of each muted cached message, by folder and UID. */
export function useMutedMessages(): Map<string, string> {
  const { data } = useMutedThreads();
  return useMemo(() => {
    const map = new Map<string, string>();
    for (const t of data?.threads ?? []) {
      for (const m of t.messages) map.set(mutedKey(m.folder, m.uid), t.thread_id);
    }
    return map;
  }, [data]);
}

function invalidate(queryClient: ReturnType<typeof useQueryClient>) {
  void queryClient.invalidateQueries({ queryKey: ["muted"] });
  void queryClient.invalidateQueries({ queryKey: ["messages"] });
  void queryClient.invalidateQueries({ queryKey: ["tag-messages"] });
  void queryClient.invalidateQueries({ queryKey: ["folders"] });
  refreshSearchResults(queryClient);
}

/** Mute conversations (one UID per list row). In the inbox they leave the list at once. */
export function useMute() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: ({ folder, uids }: { folder: string; uids: number[] }) =>
      apiPost<MuteResponse>("/mute", { folder_id: resolveFolderId(queryClient, folder), uids }),
    onMutate: async ({ folder, uids }) => {
      if (folder !== LEAVES) return { prev: undefined };
      const { activeFolder, selectedMessageUid, selectMessage } = useUiStore.getState();
      const shown = queryClient.getQueryData<InfiniteData<MessagesResponse>>(shownListKey(folder));
      if (activeFolder === folder && selectedMessageUid !== null && uids.includes(selectedMessageUid)) {
        const all = shown?.pages.flatMap((p) => p.messages) ?? [];
        const idx = all.findIndex((m) => m.uid === selectedMessageUid);
        const rest = all.filter((m) => !uids.includes(m.uid));
        const next = all.slice(idx + 1).find((m) => !uids.includes(m.uid)) ?? rest[rest.length - 1] ?? null;
        selectMessage(idx >= 0 ? (next?.uid ?? null) : null);
      }
      await queryClient.cancelQueries({ queryKey: ["messages", folder] });
      const prev = snapshotMessageLists(queryClient, folder);
      patchMessageLists(queryClient, folder, (old) => ({
        ...old,
        pages: old.pages.map((page) => ({
          ...page,
          messages: page.messages.filter((m) => !uids.includes(m.uid)),
          total_count: Math.max(0, page.total_count - page.messages.filter((m) => uids.includes(m.uid)).length),
        })),
      }));
      return { prev };
    },
    onError: (_err, _vars, context) => restoreMessageLists(queryClient, context?.prev),
    onSettled: () => invalidate(queryClient),
  });
}

/**
 * Unmute conversations: by key, or by list rows of `folder`. Undo also moves
 * the messages a mute archived back to `folder`.
 */
export function useUnmute() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (args: { threadIds?: string[]; folder?: string; uids?: number[]; restoreMessageIds?: string[] }) =>
      apiPost<{ unmuted: number; restored: number }>("/mute/unmute", {
        thread_ids: args.threadIds ?? [],
        folder_id: args.folder ? resolveFolderId(queryClient, args.folder) : null,
        uids: args.uids ?? [],
        restore_message_ids: args.restoreMessageIds ?? [],
      }),
    onSettled: () => invalidate(queryClient),
  });
}

/** Mute with a toast that offers Undo (unmute, and the archived messages come back). */
export function useMuteWithUndo(): (folder: string, uids: number[], onDone?: () => void) => void {
  const mute = useMute();
  const unmute = useUnmute();
  return useCallback(
    (folder, uids, onDone) => {
      void mute.mutateAsync({ folder, uids }).then(
        (res) => {
          onDone?.();
          const t = translate("mute");
          const undo = () =>
            unmute.mutate(
              { threadIds: res.thread_ids, folder, restoreMessageIds: res.archived_message_ids },
              { onError: (e) => toast.error(t("undoFailed", { error: e.message })) },
            );
          rememberUndo(undo);
          toast(res.archived_message_ids.length ? t("mutedArchived") : t("muted"), {
            duration: 5000,
            action: { label: translate("common")("undo"), onClick: undo },
          });
        },
        (e: Error) => toast.error(translate("mute")("muteFailed", { error: e.message })),
      );
    },
    // The mutation objects change every render; their mutate functions do not.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [mute.mutateAsync, unmute.mutate],
  );
}

/** Unmute with a toast. */
export function useUnmuteNow(): (args: { threadIds?: string[]; folder?: string; uids?: number[] }) => void {
  const unmute = useUnmute();
  return useCallback(
    (args) => {
      unmute.mutate(args, {
        onSuccess: () => toast(translate("mute")("unmuted")),
        onError: (e) => toast.error(translate("mute")("unmuteFailed", { error: e.message })),
      });
    },
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [unmute.mutate],
  );
}

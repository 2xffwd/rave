"use client";

import { useCallback, useMemo } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { apiDelete, apiGet, apiPost } from "@/lib/api";
import { resolveFolderId } from "@/lib/folders";
import { translate } from "@/lib/i18n";
import { mutedKey } from "./useMute";

/** A follow-up reminder (`GET /api/follow-ups`). */
export interface FollowUp {
  id: string;
  message_id: string | null;
  subject: string;
  days: number;
  /** RFC 3339, UTC. */
  remind_at: string | null;
  /** When the message came back to the inbox; null while the reminder waits. */
  returned_at: string | null;
  /** Where the cached message is: the inbox once back, else where it was sent from. */
  folder: string | null;
  uid: number | null;
}

/** The day choices of "Remind me if no reply in …". */
export const FOLLOW_UP_DAYS = [1, 2, 3, 5, 7, 14] as const;

export function useFollowUpList() {
  return useQuery({
    queryKey: ["follow-ups"],
    queryFn: () => apiGet<{ items: FollowUp[] }>("/follow-ups"),
    staleTime: 30_000,
  });
}

/** Each reminder by the folder and UID of its cached message. */
export function useFollowUps(): Map<string, FollowUp> {
  const { data } = useFollowUpList();
  return useMemo(() => {
    const map = new Map<string, FollowUp>();
    for (const f of data?.items ?? []) {
      if (f.folder && f.uid != null) map.set(mutedKey(f.folder, f.uid), f);
    }
    return map;
  }, [data]);
}

/** The reminder of a message, if it has one. */
export function useFollowUpFor(folder: string, uid: number | null): FollowUp | undefined {
  const all = useFollowUps();
  return uid == null ? undefined : all.get(mutedKey(folder, uid));
}

/** Remind about a sent message if nobody replies in `days` days. */
export function useSetFollowUp(): (folder: string, uid: number, days: number) => void {
  const queryClient = useQueryClient();
  const add = useMutation({
    mutationFn: ({ folder, uid, days }: { folder: string; uid: number; days: number }) =>
      apiPost<FollowUp>("/follow-ups", { folder_id: resolveFolderId(queryClient, folder), uid, days }),
    onSettled: () => void queryClient.invalidateQueries({ queryKey: ["follow-ups"] }),
  });
  return useCallback(
    (folder, uid, days) =>
      add.mutate(
        { folder, uid, days },
        {
          onSuccess: () => toast(translate("followUp")("set", { days })),
          onError: (e) => toast.error(translate("followUp")("setFailed", { error: e.message })),
        },
      ),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [add.mutate],
  );
}

/** Cancel a reminder, or dismiss the note of a message brought back. */
export function useRemoveFollowUp(): (f: FollowUp) => void {
  const queryClient = useQueryClient();
  const remove = useMutation({
    mutationFn: (id: string) => apiDelete<{ removed: number }>(`/follow-ups/${encodeURIComponent(id)}`),
    onSettled: () => void queryClient.invalidateQueries({ queryKey: ["follow-ups"] }),
  });
  return useCallback(
    (f) =>
      remove.mutate(f.id, {
        onSuccess: () => toast(translate("followUp")(f.returned_at ? "dismissed" : "cancelled")),
        onError: (e) => toast.error(translate("followUp")("cancelFailed", { error: e.message })),
      }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [remove.mutate],
  );
}

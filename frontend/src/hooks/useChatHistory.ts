"use client";

import { useCallback } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { confirmDialog } from "@/components/shared/ConfirmDialog";
import { apiPost } from "@/lib/api";
import { useTranslations } from "@/lib/i18n";
import { useUiStore } from "@/stores/useUiStore";
import type { ChatRoomsResponse } from "@/types/chat";
import { CHAT_ROOMS_KEY } from "./useChat";

export interface HistoryRoom {
  history_id: number;
  name: string;
  receiver: string;
  network: string;
  shared: boolean;
}

export function useRemoveHistory() {
  const t = useTranslations("chat");
  const qc = useQueryClient();

  return useCallback(async (ids: number[], name?: string) => {
    if (!ids.length || !await confirmDialog({
      message: t("confirmHistory", { selection: name || t("selectionCount", { count: ids.length }) }),
      confirmLabel: t("removeLocal"),
      destructive: true,
    })) return ids;
    const failed: number[] = [];
    for (let i = 0; i < ids.length; i += 100) {
      const batch = ids.slice(i, i + 100);
      try {
        const result = await apiPost<{ failed: number[] }>("/chat/history", { ids: batch });
        failed.push(...result.failed);
      } catch {
        failed.push(...batch);
      }
    }
    const removed = new Set(ids.filter((id) => !failed.includes(id)));
    const { chatRoomId, setChatRoom } = useUiStore.getState();
    const rooms = qc.getQueryData<ChatRoomsResponse>(CHAT_ROOMS_KEY)?.rooms ?? [];
    for (const room of rooms) {
      if (!room.history_id || !removed.has(room.history_id)) continue;
      if (chatRoomId === room.id) setChatRoom(null);
      qc.removeQueries({ queryKey: ["chat", "timeline", room.id] });
    }
    qc.setQueryData<ChatRoomsResponse>(CHAT_ROOMS_KEY, (data) => data && {
      ...data, rooms: data.rooms.filter((r) => !r.history_id || !removed.has(r.history_id)),
    });
    if (failed.length) toast.error(t("historyFailed", { count: failed.length }));
    await qc.invalidateQueries({ predicate: ({ queryKey }) => /chat|task|board|search/i.test(String(queryKey[0])) });
    return failed;
  }, [qc, t]);
}

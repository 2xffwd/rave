"use client";

import { useCallback } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { apiPost } from "@/lib/api";
import { chatUnread, nextUnreadChat } from "@/lib/chatBadge";
import { CHAT_ROOMS_KEY, useChatConnected, useChatRooms } from "@/hooks/useChat";
import { useNotificationPreferences } from "@/hooks/useNotificationPreferences";
import { useUiStore } from "@/stores/useUiStore";
import type { ChatRoomsResponse } from "@/types/chat";

/**
 * Unread chat messages on the Chat icon: the room list (kept live by the
 * WebSocket's chat events, no polling), without rooms that are off or snoozed,
 * low-priority rooms and networks or logins whose notifications are off; rooms
 * set to mentions count only mentions. 0 when chat is off.
 */
export function useChatUnread(): number {
  const on = useChatConnected();
  const { data } = useChatRooms(on);
  const { data: prefs } = useNotificationPreferences();
  if (!on || !data) return 0;
  return chatUnread(data.rooms, prefs?.chat_muted_networks ?? [], prefs?.chat_muted_logins ?? []);
}

/** What `POST /chat/read-all` answers. */
export interface MarkAllChatsReadResult {
  rooms: number;
  failed: number;
}

/**
 * Mark every chat with unread messages read (all accounts), up to its newest
 * message. The list shows them read at once; the next sync confirms it.
 */
export function useMarkAllChatsRead() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: () => apiPost<MarkAllChatsReadResult>("/chat/read-all", {}),
    onSuccess: () => {
      qc.setQueryData<ChatRoomsResponse>(CHAT_ROOMS_KEY, (old) =>
        old ? { ...old, rooms: old.rooms.map((r) => (r.unread || r.notifications ? { ...r, unread: 0, notifications: 0 } : r)) } : old,
      );
    },
  });
}

/**
 * The Chat icon from another view: the chat view with its list and no chat
 * open (on a phone, the list), so nothing is read until the user picks a chat.
 */
export function showChatList() {
  const ui = useUiStore.getState();
  ui.setChatRoom(null);
  ui.setViewMode("chat");
}

/** Rooms the taps of a run opened (see useOpenOldestUnread); a pause of a few minutes starts a new run. */
const RUN_PAUSE_MS = 5 * 60 * 1000;
const chatRun: { at: number; seen: string[] } = { at: 0, seen: [] };

/**
 * The Chat icon in the chat view: open the next unread chat (see
 * `nextUnreadChat`). False when the chat view is not shown yet (the first
 * click shows the list, see `showChatList`) or there is no other unread chat,
 * so the icon does what it does without unread chats.
 */
export function useOpenNextUnreadChat(): () => boolean {
  const qc = useQueryClient();
  const { data: prefs } = useNotificationPreferences();
  return useCallback(() => {
    const ui = useUiStore.getState();
    if (ui.viewMode !== "chat") return false;
    const rooms = qc.getQueryData<ChatRoomsResponse>(CHAT_ROOMS_KEY)?.rooms ?? [];
    const open = ui.chatRoomId;
    if (Date.now() - chatRun.at > RUN_PAUSE_MS) chatRun.seen = [];
    chatRun.at = Date.now();
    const skip = open ? [open, ...chatRun.seen] : chatRun.seen;
    const next = nextUnreadChat(rooms, prefs?.chat_muted_networks ?? [], prefs?.chat_muted_logins ?? [], skip);
    if (!next) return false;
    chatRun.seen.push(next.id);
    ui.setChatRoom(next.id);
    return true;
  }, [qc, prefs]);
}

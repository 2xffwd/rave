"use client";

import { useMutation, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { apiDelete, apiGet, apiPost, apiPut } from "@/lib/api";
import type { ChatAccount, ChatMessage } from "@/types/chat";

/**
 * Comments on a task (backend routes/task_comments.rs; docs/tasks.md
 * "Comments"): on a shared board the card's thread in the board's room, on
 * any other list Rave's own.
 */

/** A comment: a chat message of the board's room (or Rave's own, `sender` null) plus who it mentions. */
export interface TaskComment extends Omit<ChatMessage, "sender"> {
  sender: string | null;
  /** Matrix IDs. */
  mentions?: string[];
  /** "agent" when an MCP agent wrote it for its user. */
  via?: string | null;
  /** The thread root it is in (two members starting a thread at once make two). */
  root?: string;
}

export interface TaskComments {
  shared: boolean;
  /** The board's room (its files come from the chat's media route). */
  room: string | null;
  account: ChatAccount | null;
  /** The card's thread root, null before its first comment. */
  thread: string | null;
  comments: TaskComment[];
}

/** One change of a card, from the room's history. */
export interface CardHistoryEntry {
  event_id: string;
  sender: string;
  sender_name?: string | null;
  ts: number;
  action: "created" | "deleted" | "title" | "notes" | "due" | "priority" | "labels" | "assigned" | "moved" | "archived" | "restored" | string;
  to?: unknown;
  from?: string;
  from_name?: string | null;
  to_name?: string | null;
  added?: string[];
  removed?: string[];
}

export interface NewTaskComment {
  body: string;
  formatted?: string | null;
  plain?: boolean;
  mentions?: string[];
}

export const commentsKey = (taskId: string) => ["task-comments", taskId];
const historyKey = (taskId: string) => ["task-history", taskId];
const notifyKey = (listId: number) => ["task-board-notify", listId];

const path = (taskId: string) => `/tasks/${encodeURIComponent(taskId)}`;

export function useTaskComments(taskId: string) {
  return useQuery({
    queryKey: commentsKey(taskId),
    queryFn: () => apiGet<TaskComments>(`${path(taskId)}/comments`),
    staleTime: 30_000,
  });
}

/** The card's history (only asked for once it is shown). */
export function useCardHistory(taskId: string, enabled: boolean) {
  return useQuery({
    queryKey: historyKey(taskId),
    queryFn: () => apiGet<{ history: CardHistoryEntry[] }>(`${path(taskId)}/history`).then((r) => r.history),
    enabled,
    staleTime: 30_000,
  });
}

function reloadComments(qc: QueryClient, taskId: string) {
  void qc.invalidateQueries({ queryKey: commentsKey(taskId) });
  // Tasks and board cards carry the comment count.
  void qc.invalidateQueries({ queryKey: ["task-board"] });
  void qc.invalidateQueries({ queryKey: ["tasks"] });
}

export function useAddTaskComment(taskId: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (c: NewTaskComment) => apiPost<{ event_id?: string; thread?: string }>(`${path(taskId)}/comments`, { ...c }),
    onSettled: () => reloadComments(qc, taskId),
  });
}

/** The card's thread root, started when it has none (files go into it through the chat's upload). */
export function useCardThread(taskId: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: () => apiPost<{ room: string; account: ChatAccount; thread: string }>(`${path(taskId)}/comments/thread`, {}),
    onSuccess: (r) => {
      qc.setQueryData<TaskComments>(commentsKey(taskId), (old) => (old && !old.thread ? { ...old, thread: r.thread } : old));
    },
  });
}

/** Delete a comment: Rave's own by its id, a board's as a chat message. */
export function useDeleteTaskComment(taskId: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ id, room }: { id: string; room: string | null }) =>
      room ? apiDelete(`/chat/rooms/${encodeURIComponent(room)}/events/${encodeURIComponent(id)}`) : apiDelete(`${path(taskId)}/comments/${encodeURIComponent(id)}`),
    onSettled: () => reloadComments(qc, taskId),
  });
}

/** How much of a shared board the user is told about: nothing, what concerns them (the default), or everything (others' changes bundled). */
export type BoardNotifyLevel = "off" | "me" | "all";

/** A shared board's notification level for the user. */
export function useBoardNotify(listId: number, enabled: boolean) {
  return useQuery({
    queryKey: notifyKey(listId),
    queryFn: () =>
      apiGet<{ level?: BoardNotifyLevel; enabled: boolean }>(`/tasks/lists/${listId}/notify`).then((r): BoardNotifyLevel => r.level ?? (r.enabled ? "me" : "off")),
    enabled,
  });
}

export function useSetBoardNotify(listId: number) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (level: BoardNotifyLevel) => apiPut<{ level: BoardNotifyLevel }>(`/tasks/lists/${listId}/notify`, { level }),
    onSuccess: (r) => qc.setQueryData(notifyKey(listId), r.level),
  });
}

/** A card's comments came or went (BoardUpdate `comments`): they load again, its history too. */
export function applyCommentsUpdate(qc: QueryClient, taskIds: string[]): void {
  for (const id of taskIds) {
    reloadComments(qc, id);
    void qc.invalidateQueries({ queryKey: historyKey(id) });
  }
}

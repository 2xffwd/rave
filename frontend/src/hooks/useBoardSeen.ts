"use client";

import { useEffect } from "react";
import { useMutation, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { apiPost } from "@/lib/api";
import { errorMessage } from "@/lib/apiErrors";
import type { Board, Task, TaskList } from "@/types/task";

/**
 * What others changed on shared boards since the user last looked (backend
 * routes/task_seen.rs, tasks::seen): seeing a card or a whole board. The
 * server tells the user's other windows and devices (`BoardUpdate` `seen`).
 */

function reload(qc: QueryClient) {
  void qc.invalidateQueries({ queryKey: ["task-lists"] });
  void qc.invalidateQueries({ queryKey: ["task-board"] });
  void qc.invalidateQueries({ queryKey: ["tasks"] });
}

/** The cards' marks taken off in the caches at once (`ids`: those cards; none: the whole list). */
function clearMarks(qc: QueryClient, listId: number, ids: string[] | null) {
  const hit = (t: Task) => t.list_id === listId && !!t.change && (!ids || ids.includes(t.id));
  qc.setQueryData<Board>(["task-board", listId], (b) => (b ? { ...b, cards: b.cards.map((c) => (hit(c) ? { ...c, change: null } : c)) } : b));
  qc.setQueriesData<{ tasks: Task[] }>({ queryKey: ["tasks"] }, (d) => (d?.tasks ? { ...d, tasks: d.tasks.map((t) => (hit(t) ? { ...t, change: null } : t)) } : d));
  if (!ids) {
    qc.setQueryData<{ lists: TaskList[] }>(["task-lists"], (d) =>
      d ? { ...d, lists: d.lists.map((l) => (l.id === listId && l.shared ? { ...l, shared: { ...l.shared, changed: 0 } } : l)) } : d,
    );
  }
}

/** Opening a card: its changes are seen. */
export function useSeeCard() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (task: Pick<Task, "id" | "list_id">) => apiPost<{ seen: boolean }>(`/tasks/${encodeURIComponent(task.id)}/seen`, {}),
    onMutate: (task) => clearMarks(qc, task.list_id, [task.id]),
    onSettled: () => reload(qc),
  });
}

/** *Mark all as seen* on a shared board. */
export function useSeeBoard(listId: number) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: () => apiPost<{ seen: boolean }>(`/tasks/lists/${listId}/seen`, {}),
    onMutate: () => clearMarks(qc, listId, null),
    onError: (err) => toast.error(errorMessage(err)),
    onSettled: () => reload(qc),
  });
}

/**
 * *Mark all as seen* on every shared board with changes (the Tasks icon's
 * menu): each board as its own button does, all at once; how many boards
 * were marked and how many could not be.
 */
export function useSeeBoards() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (listIds: number[]) => {
      const done = await Promise.allSettled(listIds.map((id) => apiPost<{ seen: boolean }>(`/tasks/lists/${id}/seen`, {})));
      const failed = done.filter((r) => r.status === "rejected").length;
      if (failed === listIds.length && failed > 0) throw (done[0] as PromiseRejectedResult).reason;
      return { marked: listIds.length - failed, failed };
    },
    onMutate: (listIds) => listIds.forEach((id) => clearMarks(qc, id, null)),
    onSettled: () => reload(qc),
  });
}

/** Cards changed by others on all the user's shared boards (the Tasks icon's count). */
export function changedCards(lists: TaskList[] | undefined): number {
  return (lists ?? []).reduce((n, l) => n + (l.shared?.changed ?? 0), 0);
}

/** How often a board that stays open is noted as visited again (while the page is shown). */
export const VISIT_EVERY_MS = 2 * 60_000;

/**
 * The user has a shared board open (`listId`; null: none): the server notes
 * the visit and answers with the one before (ms, from any of the user's
 * devices), where the activity log's "since your last visit" divider goes.
 * It is taken once when the board is opened and kept while the board stays
 * open (and for a minute after leaving it, so a quick look elsewhere is the
 * same visit); meanwhile the visit is noted again now and then, so the next
 * one starts from about when the user left. null: the first visit.
 */
export function useBoardVisit(listId: number | null): number | null {
  const q = useQuery({
    queryKey: ["board-visit", listId],
    queryFn: () => apiPost<{ previous: number | null }>(`/tasks/lists/${listId}/visit`, {}),
    enabled: listId !== null,
    staleTime: Infinity,
    gcTime: 60_000,
    retry: false,
    refetchOnMount: false,
    refetchOnWindowFocus: false,
    refetchOnReconnect: false,
  });
  useEffect(() => {
    if (listId === null) return;
    const timer = setInterval(() => {
      if (document.visibilityState === "visible") void apiPost(`/tasks/lists/${listId}/visit`, {}).catch(() => {});
    }, VISIT_EVERY_MS);
    return () => clearInterval(timer);
  }, [listId]);
  return q.data?.previous ?? null;
}

"use client";

import { useMutation, useQueryClient, type QueryClient } from "@tanstack/react-query";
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

/** Cards changed by others on all the user's shared boards (the Tasks icon's count). */
export function changedCards(lists: TaskList[] | undefined): number {
  return (lists ?? []).reduce((n, l) => n + (l.shared?.changed ?? 0), 0);
}

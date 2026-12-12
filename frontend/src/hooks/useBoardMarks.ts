"use client";

import { useMutation, useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { apiPost, apiPut } from "@/lib/api";
import { errorMessage } from "@/lib/apiErrors";
import type { Board, BoardLabelInput, BoardMilestoneInput } from "@/types/task";

/** Labels, milestones and releases of a board (backend routes/task_marks.rs; docs/tasks.md "Labels, milestones and numbers"). */

const boardKey = (listId: number) => ["task-board", listId];

function reloadTasks(qc: ReturnType<typeof useQueryClient>) {
  void qc.invalidateQueries({ queryKey: ["tasks"] });
  void qc.invalidateQueries({ queryKey: ["task-lists"] });
}

/** Save a board's labels (all of them, in order; no id: a new one). */
export function useSaveLabels(listId: number) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (labels: BoardLabelInput[]) => apiPut<Board>(`/tasks/lists/${listId}/labels`, { labels }),
    onSuccess: (board) => qc.setQueryData(boardKey(listId), board),
    onError: (err) => toast.error(errorMessage(err)),
    onSettled: () => reloadTasks(qc),
  });
}

/** Save a board's milestones. */
export function useSaveMilestones(listId: number) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (milestones: BoardMilestoneInput[]) => apiPut<Board>(`/tasks/lists/${listId}/milestones`, { milestones }),
    onSuccess: (board) => qc.setQueryData(boardKey(listId), board),
    onError: (err) => toast.error(errorMessage(err)),
    onSettled: () => reloadTasks(qc),
  });
}

/** Archive done as release: every card in Done gets the milestone (a name the board does not have makes one) and is archived. */
export function useRelease(listId: number) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (r: { milestone: string; date?: string }) => apiPost<{ board: Board; archived: number }>(`/tasks/lists/${listId}/release`, r),
    onSuccess: (res) => qc.setQueryData(boardKey(listId), res.board),
    onError: (err) => toast.error(errorMessage(err)),
    onSettled: () => reloadTasks(qc),
  });
}

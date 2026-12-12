"use client";

import { useMutation, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { apiDelete, apiGet, apiPatch, apiPost, apiPut } from "@/lib/api";
import { ApiRequestError, errorMessage } from "@/lib/apiErrors";
import { translate } from "@/lib/i18n";
import type { Board, BoardColumnInput, Task, TaskInput, TaskList, TaskListView, TaskPatch } from "@/types/task";
import { moveLocally, type CardMove } from "@/components/tasks/boardUtils";

const LISTS = ["task-lists"];
/** Boards are kept apart from ["tasks"]: those caches hold `{ tasks }`. */
const BOARDS = ["task-board"];
const boardKey = (listId: number) => [...BOARDS, listId];

export function useTaskLists() {
  return useQuery({
    queryKey: LISTS,
    queryFn: () => apiGet<{ lists: TaskList[] }>("/tasks/lists"),
    // A list being shared: its progress is asked for again until all cards are out.
    refetchInterval: (q) => (q.state.data?.lists.some((l) => l.shared?.sharing) ? 3000 : false),
  });
}

export interface TaskQuery {
  list_id?: number;
  status?: "open" | "completed" | "all";
  due_from?: string;
  due_to?: string;
  /** Words in the title or notes, across all lists (the server returns at most 200). */
  q?: string;
}

function taskQueryString(q: TaskQuery): string {
  const p = new URLSearchParams();
  if (q.list_id !== undefined) p.set("list_id", String(q.list_id));
  if (q.status) p.set("status", q.status);
  if (q.due_from) p.set("due_from", q.due_from);
  if (q.due_to) p.set("due_to", q.due_to);
  if (q.q) p.set("q", q.q);
  const s = p.toString();
  return s ? `?${s}` : "";
}

/** Tasks of one list, those due in a range (the calendar), or those a search finds. */
export function useTasks(q: TaskQuery, enabled = true) {
  return useQuery({
    queryKey: ["tasks", q],
    queryFn: () => apiGet<{ tasks: Task[] }>(`/tasks${taskQueryString(q)}`),
    enabled,
  });
}

function invalidate(qc: QueryClient) {
  void qc.invalidateQueries({ queryKey: ["tasks"] });
  void qc.invalidateQueries({ queryKey: LISTS });
  void qc.invalidateQueries({ queryKey: BOARDS });
}

/** What a refused task write says: a conflict (changed elsewhere) in words of its own. */
export function taskErrorMessage(err: unknown): string {
  if (err instanceof ApiRequestError) {
    if (err.code === "TASK_CONFLICT") return translate("tasks")("conflict");
    if (err.code === "TASK_READ_ONLY") return translate("tasks")("readOnly");
    if (err.code === "TASK_MAIL_GONE") return translate("tasks")("mailGone");
    if (err.code === "TASK_SERVER_UNREACHABLE") return translate("tasks")("unreachable");
  }
  return errorMessage(err);
}

export function useCreateTask() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (input: TaskInput) => apiPost<Task>("/tasks", { ...input }),
    onError: (err) => toast.error(taskErrorMessage(err)),
    onSettled: () => invalidate(qc),
  });
}

/**
 * Change a task: only the fields the user changed are sent (the server merges
 * them into a copy changed elsewhere meanwhile). Optimistic in every cached
 * list of tasks; a refusal reloads them.
 */
export function useUpdateTask() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ id, patch }: { id: string; patch: TaskPatch }) => apiPatch<Task>(`/tasks/${encodeURIComponent(id)}`, { ...patch }),
    onMutate: async ({ id, patch }) => {
      await qc.cancelQueries({ queryKey: ["tasks"] });
      qc.setQueriesData<{ tasks: Task[] }>({ queryKey: ["tasks"] }, (old) =>
        old ? { tasks: old.tasks.map((t) => (t.id === id ? patchedTask(t, patch) : t)) } : old,
      );
    },
    onError: (err) => toast.error(taskErrorMessage(err)),
    onSettled: () => invalidate(qc),
  });
}

/** A task with a change on it, as shown before the server answers. */
export function patchedTask(t: Task, patch: TaskPatch): Task {
  const { assignees, labels, links, labels_add, labels_remove, links_remove, ...rest } = patch;
  // New links come with the server's answer (it knows their cards).
  delete rest.links_add;
  const next: Task = { ...t, ...rest };
  if (labels !== undefined) next.labels = labels ?? [];
  if (labels_add || labels_remove) {
    const kept = (t.labels ?? []).filter((id) => !(labels_remove ?? []).includes(id));
    next.labels = [...kept, ...(labels_add ?? []).filter((id) => !kept.includes(id))];
  }
  // Links removed go at once; new ones come with the server's answer (it knows their cards).
  if (links !== undefined) next.links = (t.links ?? []).filter((l) => (links ?? []).some((w) => w.type === l.type && w.card === l.card));
  if (links_remove) next.links = (t.links ?? []).filter((l) => !links_remove.some((w) => w.type === l.type && w.card === l.card));
  if (assignees !== undefined) {
    next.assignees = assignees ?? [];
    // "me" on a list of the user's own; on a shared board the server says.
    if (next.assignees.length === 0) next.assigned_to_me = false;
    else if (next.assignees.includes("me")) next.assigned_to_me = true;
  }
  return next;
}

/**
 * Whether a task still shows a change the user saved (`saved`), so undoing
 * it puts back only what they changed: false once someone (or something)
 * changed the same field since. Fields whose stored form differs from what
 * is sent (due dates, reminders) are not compared.
 */
export function stillAsSaved(t: Task, saved: TaskPatch): boolean {
  const same = (a: readonly string[], b: readonly string[]) => a.length === b.length && a.every((x) => b.includes(x));
  const hasLink = (l: { type: string; card: number }) => (t.links ?? []).some((x) => x.type === l.type && x.card === l.card);
  for (const key of ["title", "notes", "priority", "completed", "parent_id"] as const) {
    if (key in saved && (saved[key] ?? null) !== (t[key] ?? null)) return false;
  }
  if ("milestone" in saved && (saved.milestone ?? null) !== (t.milestone ?? null)) return false;
  if (saved.labels !== undefined && !same(saved.labels ?? [], t.labels ?? [])) return false;
  if (saved.labels_add?.some((id) => !(t.labels ?? []).includes(id))) return false;
  if (saved.labels_remove?.some((id) => (t.labels ?? []).includes(id))) return false;
  if (saved.links_add?.some((l) => !hasLink(l))) return false;
  if (saved.links_remove?.some(hasLink)) return false;
  // "me" is not what the task lists: only other ids are compared.
  if (saved.assignees !== undefined && !(saved.assignees ?? []).includes("me") && !same(saved.assignees ?? [], t.assignees ?? [])) return false;
  return true;
}

export function useDeleteTask() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => apiDelete(`/tasks/${encodeURIComponent(id)}`),
    onError: (err) => toast.error(taskErrorMessage(err)),
    onSettled: () => invalidate(qc),
  });
}

export function useCreateTaskList() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (body: { name: string; color?: string }) => apiPost<TaskList>("/tasks/lists", body),
    onError: (err) => toast.error(errorMessage(err)),
    onSettled: () => invalidate(qc),
  });
}

export function useUpdateTaskList() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ id, ...body }: { id: number; name?: string; color?: string }) => apiPut<TaskList>(`/tasks/lists/${id}`, body),
    onError: (err) => toast.error(errorMessage(err)),
    onSettled: () => invalidate(qc),
  });
}

/** List or board: switched at once, the server told after. */
export function useSetListView() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ id, view }: { id: number; view: TaskListView }) => apiPut<TaskList>(`/tasks/lists/${id}`, { view }),
    onMutate: async ({ id, view }) => {
      await qc.cancelQueries({ queryKey: LISTS });
      qc.setQueryData<{ lists: TaskList[] }>(LISTS, (old) => (old ? { lists: old.lists.map((l) => (l.id === id ? { ...l, view } : l)) } : old));
    },
    onError: (err) => toast.error(errorMessage(err)),
    onSettled: () => void qc.invalidateQueries({ queryKey: LISTS }),
  });
}

/** A list as a board: its columns and cards in order. */
export function useBoard(listId: number | null) {
  return useQuery({
    queryKey: boardKey(listId ?? 0),
    queryFn: () => apiGet<Board>(`/tasks/lists/${listId}/board`),
    enabled: listId !== null,
  });
}

/**
 * Move a card (to another column or within one): shown where it was dropped
 * at once; the board the server sends back replaces it (its status may
 * have been written to CalDAV or Google meanwhile). A refusal reloads it.
 */
export function useMoveCard(listId: number) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (m: CardMove) => apiPut<Board>(`/tasks/${encodeURIComponent(m.id)}/place`, { column: m.column, after: m.after, before: m.before }),
    onMutate: async (m) => {
      await qc.cancelQueries({ queryKey: boardKey(listId) });
      qc.setQueryData<Board>(boardKey(listId), (old) => (old ? moveLocally(old, m) : old));
    },
    onSuccess: (board) => qc.setQueryData(boardKey(listId), board),
    onError: (err) => {
      toast.error(taskErrorMessage(err));
      void qc.invalidateQueries({ queryKey: boardKey(listId) });
    },
    // Done or not may have changed: the list view, counts and the calendar.
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: ["tasks"] });
      void qc.invalidateQueries({ queryKey: LISTS });
    },
  });
}

/** Take a card off the board, or bring it back (it stays in the list either way). */
export function useArchiveCard(listId: number) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ id, archived }: { id: string; archived: boolean }) => apiPut<Board>(`/tasks/${encodeURIComponent(id)}/place`, { archived }),
    onMutate: async ({ id, archived }) => {
      await qc.cancelQueries({ queryKey: boardKey(listId) });
      qc.setQueryData<Board>(boardKey(listId), (old) => (old ? { ...old, cards: old.cards.map((c) => (c.id === id ? { ...c, archived } : c)) } : old));
    },
    onSuccess: (board) => qc.setQueryData(boardKey(listId), board),
    onError: (err) => {
      toast.error(taskErrorMessage(err));
      void qc.invalidateQueries({ queryKey: boardKey(listId) });
    },
  });
}

/** Save a board's columns (order, names, statuses; no id: a new column). */
export function useSaveBoardColumns(listId: number) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (columns: BoardColumnInput[]) => apiPut<Board>(`/tasks/lists/${listId}/board`, { columns }),
    onSuccess: (board) => qc.setQueryData(boardKey(listId), board),
    onError: (err) => toast.error(errorMessage(err)),
  });
}

export function useDeleteTaskList() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (id: number) => apiDelete(`/tasks/lists/${id}`),
    onError: (err) => toast.error(errorMessage(err)),
    onSettled: () => invalidate(qc),
  });
}

/** Where the email a task was made from is now (moved mail is found by its Message-ID). */
export function fetchTaskMail(id: string): Promise<{ folder: string; uid: number }> {
  return apiGet<{ folder: string; uid: number }>(`/tasks/${encodeURIComponent(id)}/mail`);
}

/** Open the email of a task in the mail view (by the URL hash, as a link would). */
export async function openTaskMail(id: string): Promise<void> {
  try {
    const { folder, uid } = await fetchTaskMail(id);
    window.location.hash = `#/mail/${encodeURIComponent(folder)}/${uid}`;
  } catch (err) {
    toast.error(taskErrorMessage(err));
  }
}

/** The list new tasks go to: the last one used if it is still writable, else the first local one. */
const LAST_LIST_KEY = "rave-last-task-list";

export function rememberTaskList(id: number): void {
  try {
    localStorage.setItem(LAST_LIST_KEY, String(id));
  } catch {
    // No storage: the default list next time.
  }
}

export function defaultTaskList(lists: TaskList[]): TaskList | undefined {
  let last: number | null = null;
  try {
    const v = localStorage.getItem(LAST_LIST_KEY);
    last = v ? Number(v) : null;
  } catch {
    last = null;
  }
  return (
    lists.find((l) => l.id === last && l.can_write) ??
    lists.find((l) => l.kind === "local" && l.can_write) ??
    lists.find((l) => l.can_write)
  );
}

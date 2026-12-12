"use client";

import { useMutation, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { apiDelete, apiGet, apiPost, apiPut } from "@/lib/api";
import { ApiRequestError, errorMessage } from "@/lib/apiErrors";
import { translate } from "@/lib/i18n";
import { useUiStore } from "@/stores/useUiStore";
import type { BoardInvite, BoardMemberRole, BoardMembers, TaskList } from "@/types/task";
import type { ChatAccount } from "@/types/chat";
import { applyActivityUpdate } from "./useBoardActivity";
import { applyCommentsUpdate } from "./useTaskComments";

/** Shared boards (backend routes/boards.rs; docs/tasks.md "Shared boards"). */

const INVITES = ["task-board-invites"];
const membersKey = (listId: number) => ["task-board-members", listId];

function reload(qc: QueryClient) {
  void qc.invalidateQueries({ queryKey: ["task-lists"] });
  void qc.invalidateQueries({ queryKey: ["task-board"] });
  void qc.invalidateQueries({ queryKey: ["tasks"] });
}

/** What a refused board request says, in words of its own where Rave has them. */
export function boardErrorMessage(err: unknown): string {
  const t = translate("tasks.shared");
  if (err instanceof ApiRequestError) {
    if (err.code === "BOARD_NOT_ALLOWED") return t("notAllowed");
    if (err.code === "BOARD_LIMIT") return t("limit");
    if (err.code === "BOARD_FAILED") return t("failed");
    if (err.code === "CHAT_ADDRESS_REMOTE") return t("remote");
    if (err.code === "BOARD_TOO_MANY") return t("tooMany", { count: Number(err.detail ?? 0) });
    if (err.code === "BOARD_TOO_LONG") return t("tooLong", { count: Number(err.detail ?? 0) });
  }
  return errorMessage(err);
}

export interface NewBoard {
  name: string;
  account?: ChatAccount;
  /** Matrix IDs. */
  people?: string[];
  /** Take the columns of this list. */
  columns_from?: number;
}

export function useCreateBoard() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (b: NewBoard) => apiPost<{ list: TaskList }>("/tasks/boards", { ...b }),
    onError: (err) => toast.error(boardErrorMessage(err)),
    onSettled: () => reload(qc),
  });
}

export interface ShareList {
  /** The board's name (default: the list's). */
  name?: string;
  account?: ChatAccount;
  /** Matrix IDs. */
  people?: string[];
  /** Done tasks go along as archived cards. */
  include_done?: boolean;
  /** Share even though subtask links, repeat rules or due dates are lost (else 422 BOARD_SHARE_LOSS). */
  accept_loss?: boolean;
}

/** What sharing a list would lose (422 `BOARD_SHARE_LOSS`), by kind: how many tasks. */
export interface ShareLoss {
  subtasks: number;
  repeating: number;
  due: number;
}

/** The loss a refused share names (`subtasks:2,repeating:1`), or null for any other error. */
export function shareLossOf(err: unknown): ShareLoss | null {
  if (!(err instanceof ApiRequestError) || err.code !== "BOARD_SHARE_LOSS") return null;
  const loss: ShareLoss = { subtasks: 0, repeating: 0, due: 0 };
  for (const part of (err.detail ?? "").split(",")) {
    const [k, n] = part.split(":");
    if (k === "subtasks" || k === "repeating" || k === "due") loss[k] = Number(n) || 0;
  }
  return loss;
}

/**
 * Share an existing list as a board: a list of Rave's own becomes the board
 * (the same list), a CalDAV or Google list is copied (`copied`).
 */
export function useShareList(listId: number) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (b: ShareList) => apiPost<{ list: TaskList; copied: boolean }>(`/tasks/lists/${listId}/share`, { ...b }),
    onSettled: () => reload(qc),
  });
}

/** Invitations to shared boards (only asked for when chat is on). */
export function useBoardInvites(enabled: boolean) {
  return useQuery({
    queryKey: INVITES,
    queryFn: () => apiGet<{ invites: BoardInvite[] }>("/tasks/boards/invites"),
    enabled,
  });
}

export function useAnswerInvite() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ room, join }: { room: string; join: boolean }) =>
      apiPost<{ list?: TaskList }>(`/tasks/boards/invites/${encodeURIComponent(room)}/${join ? "join" : "decline"}`, {}),
    onSuccess: (r) => {
      if (r.list) announceBoardJoined(r.list);
    },
    onError: (err) => toast.error(boardErrorMessage(err)),
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: INVITES });
      reload(qc);
    },
  });
}

export function useBoardMembers(listId: number, enabled = true) {
  return useQuery({
    queryKey: membersKey(listId),
    queryFn: () => apiGet<BoardMembers>(`/tasks/lists/${listId}/members`),
    enabled,
    staleTime: 60_000,
  });
}

/** Invite, change a role or remove someone: the members and the list (counts, roles) load again. */
export function useChangeMembers(listId: number) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (c: { invite: string } | { user: string; role: BoardMemberRole } | { remove: string }) => {
      const base = `/tasks/lists/${listId}/members`;
      if ("invite" in c) return apiPost(base, { user: c.invite });
      if ("role" in c) return apiPut(`${base}/${encodeURIComponent(c.user)}`, { role: c.role });
      return apiDelete(`${base}/${encodeURIComponent(c.remove)}`);
    },
    onError: (err) => toast.error(boardErrorMessage(err)),
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: membersKey(listId) });
      reload(qc);
    },
  });
}

/** Change notices to the board's room on or off. */
export function useSetBoardNotices(listId: number) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (notices: boolean) => apiPut<{ list: TaskList }>(`/tasks/lists/${listId}/sharing`, { notices }),
    onError: (err) => toast.error(boardErrorMessage(err)),
    onSettled: () => reload(qc),
  });
}

/**
 * Leave a board: its cards stay as a list of Rave's own. The last owner of a
 * board others are on is asked first (409 BOARD_LAST_OWNER): `mode` "leave"
 * leaves it without an owner, "close" removes everyone else first.
 */
export function useLeaveBoard(listId: number) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (mode?: "leave" | "close") => apiPost<{ kept: number | null }>(`/tasks/lists/${listId}/leave`, mode ? { mode } : {}),
    onError: (err) => {
      if (err instanceof ApiRequestError && err.code === "BOARD_LAST_OWNER") return;
      toast.error(boardErrorMessage(err));
    },
    onSettled: () => reload(qc),
  });
}

/** A shared board changed (backend MailEvent::BoardUpdate). */
export interface BoardUpdateEvent {
  type: "BoardUpdate";
  data: {
    list_id: number;
    kind: "changed" | "conflict" | "move_lost" | "added" | "gone" | "invite" | "comments" | string;
    cards: string[];
    /** move_lost: who moved the card, the column it stays in, its title. */
    by?: string;
    column?: string;
    /** move_lost: the card's title; added (joined): the board's name. */
    title?: string;
    /** added: a board someone else made, joined just now in another Matrix app. */
    joined?: boolean;
  };
}

/** Boards already told about in this page (one notice per board). */
const announced = new Set<number>();

/** Forget the boards told about (tests). */
export function resetBoardAnnouncements(): void {
  announced.clear();
}

/**
 * A board the user joined (an invite accepted, a board's address joined, or
 * one accepted in another Matrix app) is not in Chat: a notice says it is
 * under Tasks, once per board, with a way to it. Boards the user made or
 * shared, and those already there at start, are not told (they never come
 * here).
 */
export function announceBoardJoined(list: { id: number; name?: string | null }): void {
  if (announced.has(list.id)) return;
  announced.add(list.id);
  const t = translate("tasks.shared");
  toast(t("nowUnderTasks", { board: list.name || t("untitledBoard") }), {
    action: {
      label: t("nowUnderTasksOpen"),
      onClick: () => {
        const ui = useUiStore.getState();
        ui.setTaskSelection(list.id, null);
        ui.setViewMode("tasks");
      },
    },
  });
}

/** Lists and boards load again; a change of the user's that lost to someone else's says so. */
export function applyBoardUpdate(qc: QueryClient, e: BoardUpdateEvent): void {
  const { kind } = e.data;
  // The board's activity log, when open, loads again.
  if (kind !== "invite") applyActivityUpdate(qc, e.data.list_id);
  // A card's comments came or went: only they load again.
  if (kind === "comments") {
    applyCommentsUpdate(qc, e.data.cards);
    return;
  }
  if (kind === "invite") {
    void qc.invalidateQueries({ queryKey: INVITES });
    return;
  }
  reload(qc);
  if (kind === "added" && e.data.joined) announceBoardJoined({ id: e.data.list_id, name: e.data.title });
  if (kind === "added" || kind === "gone") {
    void qc.invalidateQueries({ queryKey: INVITES });
    void qc.invalidateQueries({ queryKey: ["task-board-members"] });
  }
  if (kind === "conflict") toast.warning(translate("tasks.shared")("conflict"));
  if (kind === "move_lost") {
    const { by = "", column = "", title = "" } = e.data;
    toast.warning(translate("tasks.shared")("moveLost", { name: by, column, title }));
  }
  if (kind === "gone") toast.info(translate("tasks.shared")("gone"));
}

/** One person's part of a board's bundle of changes. */
export interface BoardDigestActor {
  name: string;
  /** Made by an agent with that account. */
  agent: boolean;
  changes: { change: "added" | "moved" | "changed" | "commented" | "archived" | "restored" | "deleted"; count: number; card?: string }[];
}

/**
 * Something on a shared board concerns the user (backend MailEvent::TaskNotify);
 * `board`: a bundle of everyone else's changes (level Everything).
 */
export interface TaskNotifyEvent {
  type: "TaskNotify";
  data: {
    list_id: number;
    /** The card; empty for a bundle about several cards (opens the board). */
    task_id: string;
    reason: "assigned" | "comment" | "mention" | "board" | string;
    /** Who (their name on the board). */
    by: string;
    /** The card's title (the board's name for a bundle). */
    title: string;
    /** A comment's text, short (a bundle in English). */
    preview?: string;
    /** A bundle's parts. */
    summary?: BoardDigestActor[];
  };
}

/** A bundle of a board's changes in the user's language: "Alex moved 3 cards, commented on #42; Bo added a card". */
export function boardDigestText(actors: BoardDigestActor[]): string {
  const t = translate("tasks.comments");
  return actors
    .map((a) => {
      const did = a.changes.map((c) => t(`digest.${c.change}`, { count: c.count, card: c.card || t("digest.aCard") })).join(", ");
      return `${a.agent ? t("digest.agent", { name: a.name }) : a.name} ${did}`;
    })
    .join("; ");
}

/** The open Rave tells it with a notice that opens the card, or the board (a push goes to the user's devices apart). */
export function showTaskNotify(e: TaskNotifyEvent): void {
  const t = translate("tasks.comments");
  const { list_id, task_id, reason, by, title, preview, summary } = e.data;
  const head =
    reason === "board"
      ? t("notice.board", { title })
      : reason === "assigned"
        ? t("notice.assigned", { name: by, title })
        : reason === "mention"
          ? t("notice.mention", { name: by, title })
          : t("notice.comment", { name: by, title });
  const description = reason === "board" && summary?.length ? boardDigestText(summary) : preview;
  toast(head, {
    description: description || undefined,
    action: {
      label: t("notice.open"),
      onClick: () => {
        window.location.hash = task_id ? `#/tasks/${list_id}/${encodeURIComponent(task_id)}` : `#/tasks/${list_id}`;
      },
    },
  });
}

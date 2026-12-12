"use client";

import { useInfiniteQuery, type QueryClient } from "@tanstack/react-query";
import { apiGet } from "@/lib/api";
import type { CardHistoryEntry } from "./useTaskComments";

/**
 * A shared board's activity log (backend GET /api/tasks/lists/{id}/activity,
 * tasks/activity.rs; docs/tasks.md "Activity"): every card's history and
 * comments, newest first, a page at a time.
 */

/** The kinds the log is filtered by (backend activity::KINDS). */
export const ACTIVITY_KINDS = ["created", "moved", "comment", "assigned", "deleted", "edited", "archived"] as const;
export type ActivityKind = (typeof ACTIVITY_KINDS)[number];

/** One entry: a card history entry (or a comment, `action` "comment") and its card. */
export interface ActivityEntry extends CardHistoryEntry {
  kind: ActivityKind | string;
  /** The card's id on the board. */
  card: string;
  /** The task the card is drawn as; null when it is no longer on the board. */
  task_id: string | null;
  /** The card's title (then, for a deleted one), if known. */
  title: string | null;
  own: boolean;
  /** "agent" when an MCP agent made it for its user. */
  via?: string | null;
  /** A comment's text (clipped). */
  body?: string | null;
  msgtype?: string | null;
  /** A comment not decrypted yet. */
  utd?: boolean;
}

export interface ActivityFilter {
  kinds: ActivityKind[];
  /** A member's Matrix ID. */
  sender: string | null;
}

interface ActivityPage {
  entries: ActivityEntry[];
  next: string | null;
}

export const activityKey = (listId: number) => ["board-activity", listId];

export function useBoardActivity(listId: number, filter: ActivityFilter, enabled = true) {
  return useInfiniteQuery({
    queryKey: [...activityKey(listId), filter.kinds.join(","), filter.sender ?? ""],
    queryFn: ({ pageParam }) => {
      const q = new URLSearchParams();
      if (pageParam) q.set("from", pageParam);
      if (filter.kinds.length > 0) q.set("kinds", filter.kinds.join(","));
      if (filter.sender) q.set("sender", filter.sender);
      const s = q.toString();
      return apiGet<ActivityPage>(`/tasks/lists/${listId}/activity${s ? `?${s}` : ""}`);
    },
    initialPageParam: null as string | null,
    getNextPageParam: (last) => last.next,
    enabled,
    staleTime: 30_000,
  });
}

/** A board changed (BoardUpdate): its open activity log loads again. */
export function applyActivityUpdate(qc: QueryClient, listId: number): void {
  void qc.invalidateQueries({ queryKey: activityKey(listId) });
}

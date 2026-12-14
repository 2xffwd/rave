"use client";

import { useMemo } from "react";
import { useMutation, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { apiPost } from "@/lib/api";
import { ApiRequestError } from "@/lib/apiErrors";
import { resolveFolderId } from "@/lib/folders";
import { listScopeParams, type QuickFilter } from "@/lib/messageLists";
import { showsSearchResults } from "@/lib/messageSelection";
import { normalizeSearchQuery } from "@/lib/search-parser";
import { useUiStore } from "@/stores/useUiStore";
import type { TagJob } from "@/types/generated/TagJob";
import type { MatchingCount } from "@/types/generated/MatchingCount";
import type { BulkJobStarted } from "@/types/generated/BulkJobStarted";
import type { BulkActionKind } from "@/types/generated/BulkActionKind";
import type { FilterAction } from "@/types/filter";
import type { RuleMatch } from "@/types/generated/RuleMatch";

export type { BulkActionKind, BulkJobStarted, MatchingCount };

/**
 * Which messages "Select all N matching" takes: the open folder's list (with
 * its year, account and quick filters, as the list asks for them) or the
 * search on screen. The folder is its name here; `matchingSetBody` turns it
 * into the API's form.
 */
export type MatchingSet = { folder: string; list: string } | { query: string };

/**
 * "Also apply to the N that match now" ("Create filter", #88): the messages
 * a filter's conditions match, or a search's results, taken as a filter
 * would have seen them on arrival: in the inbox (and the folder `query`
 * names with `in:`), none from the user's own addresses.
 */
export type RuleSet = { asFilter: true; query?: string; rule?: RuleMatch };
export type AnyMatchingSet = MatchingSet | RuleSet;

/** `bulk:` jobs are the bulk actions of "Select all N matching". */
export const BULK_KIND_PREFIX = "bulk:";

export function isBulkJob(job: TagJob): boolean {
  return job.kind.startsWith(BULK_KIND_PREFIX);
}

/** The action of a bulk job (`archive`, `read`, ... or `undo`). */
export function bulkJobAction(job: TagJob): string {
  return job.kind.slice(BULK_KIND_PREFIX.length);
}

type ShownList = {
  activeFolder: string;
  activeYear: number | null;
  activeSource: string | null;
  listFilters: readonly QuickFilter[];
  activeTagId: string | null;
  searchActive: boolean;
  searchQuery: string;
};

/**
 * The set a list on screen stands for, or null where "Select all N matching"
 * is not offered (a tag's list).
 */
export function matchingSetOf(s: ShownList): MatchingSet | null {
  if (showsSearchResults(s)) return { query: normalizeSearchQuery(s.searchQuery) };
  if (s.activeTagId) return null;
  const scope = { year: s.activeYear, source: s.activeSource, filters: s.listFilters ?? [] };
  return { folder: s.activeFolder, list: listScopeParams(scope).replace(/^&/, "") };
}

/** The set of the list on screen, kept up to date with the folder, its filters and the search. */
export function useCurrentMatchingSet(): MatchingSet | null {
  const activeFolder = useUiStore((s) => s.activeFolder);
  const activeYear = useUiStore((s) => s.activeYear);
  const activeSource = useUiStore((s) => s.activeSource);
  const listFilters = useUiStore((s) => s.listFilters);
  const activeTagId = useUiStore((s) => s.activeTagId);
  const searchActive = useUiStore((s) => s.searchActive);
  const searchQuery = useUiStore((s) => s.searchQuery);
  return useMemo(
    () => matchingSetOf({ activeFolder, activeYear, activeSource, listFilters, activeTagId, searchActive, searchQuery }),
    [activeFolder, activeYear, activeSource, listFilters, activeTagId, searchActive, searchQuery],
  );
}

function matchingSetBody(queryClient: QueryClient, set: AnyMatchingSet): Record<string, unknown> {
  if ("asFilter" in set) return { as_filter: true, ...(set.query ? { query: set.query } : {}), ...(set.rule ? { rule: set.rule } : {}) };
  return "query" in set ? { query: set.query } : { folder: resolveFolderId(queryClient, set.folder), list: set.list };
}

function matchingSetKey(set: AnyMatchingSet | null): string {
  if (!set) return "";
  if ("asFilter" in set) return `r:${set.query ?? ""}:${JSON.stringify(set.rule ?? null)}`;
  return "query" in set ? `q:${set.query}` : `f:${set.folder}?${set.list}`;
}

/** How many messages the set has (asked only while `enabled`). */
export function useMatchingCount(set: AnyMatchingSet | null, enabled: boolean) {
  const queryClient = useQueryClient();
  return useQuery({
    queryKey: ["bulk-count", matchingSetKey(set)],
    queryFn: () => apiPost<MatchingCount>("/bulk-jobs/count", matchingSetBody(queryClient, set!)),
    enabled: enabled && !!set,
    staleTime: 30_000,
  });
}

export interface StartBulkJob {
  set: AnyMatchingSet;
  action: BulkActionKind;
  /** Destination folder (name) of archive, move, trash and spam. */
  to?: string;
  tagId?: string;
  /** Delete: the user said yes to deleting for good. */
  confirmed?: boolean;
  /** Filter: the rule's actions, and its name (the job's title). */
  actions?: FilterAction[];
  filterName?: string;
  /**
   * How many messages the user saw (the count); the server refuses with
   * `BULK_SET_CHANGED` and the new count when the set is no longer that.
   */
  expected?: number;
}

/** Jobs started from this page: their end is announced even if it came before any progress. */
export const jobsStartedHere = new Set<string>();

/** Run an action over every message of the set, in the background. */
export function useStartBulkJob() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (r: StartBulkJob) =>
      apiPost<BulkJobStarted>("/bulk-jobs", {
        set: matchingSetBody(queryClient, r.set),
        action: r.action,
        ...(r.to ? { to: resolveFolderId(queryClient, r.to) } : {}),
        ...(r.tagId ? { tag_id: r.tagId } : {}),
        ...(r.confirmed ? { confirmed: true } : {}),
        ...(r.actions ? { actions: r.actions } : {}),
        ...(r.filterName ? { filter_name: r.filterName } : {}),
        ...(r.expected !== undefined ? { expected: r.expected } : {}),
      }),
    onSuccess: (started) => {
      jobsStartedHere.add(started.job_id);
    },
    // Mail came or went since the count: count again.
    onError: (e) => {
      if (e instanceof ApiRequestError && e.code === "BULK_SET_CHANGED") void queryClient.invalidateQueries({ queryKey: ["bulk-count"] });
    },
    onSettled: () => queryClient.invalidateQueries({ queryKey: ["tag-jobs"] }),
  });
}

/** Move the messages of an ended bulk move back where they were (a new job). */
export function useUndoBulkJob() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (id: string) => apiPost<BulkJobStarted>(`/tag-jobs/${id}/undo`, {}),
    onSuccess: (started) => {
      jobsStartedHere.add(started.job_id);
    },
    onSettled: () => queryClient.invalidateQueries({ queryKey: ["tag-jobs"] }),
  });
}

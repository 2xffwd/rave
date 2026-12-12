"use client";

import { useEffect, useMemo, useState } from "react";
import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import type { InfiniteData } from "@tanstack/react-query";
import { apiPost } from "@/lib/api";
import {
  isValidCommittedSearch,
  normalizeSearchQuery,
} from "@/lib/search-parser";
import type { SearchResponse, SearchResultItem } from "@/types/message";
import { useUiStore } from "@/stores/useUiStore";
import { showsSearchResults } from "@/lib/messageSelection";

export interface SearchFilters {
  from?: string;
  to?: string;
  dateFrom?: string;
  dateTo?: string;
  hasAttachment?: boolean;
  folder?: string;
}

const FIRST_PAGE_SIZE = 200;
const NEXT_PAGE_SIZE = 100;
/**
 * The IMAP server's search (seconds, and heavy for a server without full-text
 * indexes) is only asked once the query has stayed the same this long.
 */
export const SERVER_SEARCH_SETTLE_MS = 800;

function searchBody(
  q: string,
  folder: string | undefined,
  sort: string,
  filters: SearchFilters | undefined,
): Record<string, unknown> {
  const body: Record<string, unknown> = { q, sort };
  if (folder) body.folder = folder;
  if (filters) {
    if (filters.from) body.from = filters.from;
    if (filters.to) body.to = filters.to;
    if (filters.dateFrom) body.date_from = filters.dateFrom;
    if (filters.dateTo) body.date_to = filters.dateTo;
    if (filters.hasAttachment !== undefined) body.has_attachment = filters.hasAttachment;
    if (filters.folder) body.folder = filters.folder;
  }
  return body;
}

/** Add the server's hits that the local search did not find to the first page. */
function mergeServerHits(
  local: InfiniteData<SearchResponse, unknown> | undefined,
  server: SearchResponse | undefined,
  sort: "date_desc" | "date_asc",
): InfiniteData<SearchResponse, unknown> | undefined {
  if (!local || !server || server.results.length === 0 || local.pages.length === 0) return local;
  const known = new Set(local.pages.flatMap((p) => p.results.map((r) => `${r.folder_name}\u0000${r.uid}`)));
  const extra = server.results.filter((r) => !known.has(`${r.folder_name}\u0000${r.uid}`));
  if (extra.length === 0) return local;
  const [first, ...rest] = local.pages;
  const results = [...first.results, ...extra].sort((a, b) =>
    sort === "date_asc" ? a.date_epoch - b.date_epoch : b.date_epoch - a.date_epoch,
  );
  return {
    ...local,
    pages: [
      { ...first, results, total_count: first.total_count + extra.length },
      ...rest.map((p) => ({ ...p, total_count: p.total_count + extra.length })),
    ],
  };
}

/**
 * Search results. Rav's own cache and index answer first (milliseconds); for a
 * query that has settled and found fewer than a page, the IMAP server's
 * full-text search is asked in a second request and its extra hits are merged
 * in when they arrive. Requests for queries typed past are aborted.
 */
export function useSearch(
  query: string,
  folder?: string,
  sort: "date_desc" | "date_asc" = "date_desc",
  filters?: SearchFilters,
) {
  const normalizedQuery = normalizeSearchQuery(query);
  const hasValidCommittedQuery = isValidCommittedSearch(normalizedQuery);

  const local = useInfiniteQuery({
    queryKey: ["search", normalizedQuery, folder, sort, filters],
    queryFn: ({ pageParam, signal }) => {
      const limit = pageParam === 0 ? FIRST_PAGE_SIZE : NEXT_PAGE_SIZE;
      return apiPost<SearchResponse>(
        `/search`,
        { ...searchBody(normalizedQuery, folder, sort, filters), limit, offset: pageParam },
        {},
        signal,
      );
    },
    initialPageParam: 0,
    getNextPageParam: (lastPage, allPages) => {
      const loaded = allPages.reduce((sum, p) => sum + p.results.length, 0);
      return loaded < lastPage.total_count ? loaded : undefined;
    },
    enabled: hasValidCommittedQuery,
    placeholderData: (prev) => prev,
  });

  // Unlike useDebouncedValue, the first query waits too.
  const [settledQuery, setSettledQuery] = useState<string | null>(null);
  useEffect(() => {
    const timer = setTimeout(() => setSettledQuery(normalizedQuery), SERVER_SEARCH_SETTLE_MS);
    return () => clearTimeout(timer);
  }, [normalizedQuery]);
  const firstPage = local.data?.pages[0];
  const wantServer =
    hasValidCommittedQuery &&
    settledQuery === normalizedQuery &&
    !local.isPlaceholderData &&
    !!firstPage &&
    // The server says its index already covers the mailbox (SERVER_SEARCH).
    firstPage.server_search !== false &&
    firstPage.results.length < FIRST_PAGE_SIZE;

  const server = useQuery({
    queryKey: ["search-server", normalizedQuery, folder, sort, filters],
    queryFn: ({ signal }) =>
      apiPost<SearchResponse>(
        `/search`,
        { ...searchBody(normalizedQuery, folder, sort, filters), limit: FIRST_PAGE_SIZE, offset: 0, server: true },
        {},
        signal,
      ),
    enabled: wantServer,
    staleTime: 5 * 60_000,
    retry: false,
  });

  const data = useMemo(
    () => mergeServerHits(local.data, wantServer ? server.data : undefined, sort),
    [local.data, server.data, wantServer, sort],
  );

  // The list holds hits only the IMAP server found: "Select all N matching"
  // (Rave's own cache and index) would not take them, so it is not offered.
  const serverHitsMerged = data !== local.data;

  return { ...local, data, isSearchingServer: wantServer && server.isFetching, serverHitsMerged };
}

/**
 * The loaded search results while they are on screen (a committed search),
 * else null: the same query as SearchResults, so the same cached data.
 */
export function useShownSearchResults(): SearchResultItem[] | null {
  const shown = useUiStore(showsSearchResults);
  const searchQuery = useUiStore((s) => s.searchQuery);
  const sort = useUiStore((s) => s.searchSortOrder);
  const { data } = useSearch(shown ? searchQuery : "", undefined, sort);
  return useMemo(() => (shown ? (data?.pages.flatMap((p) => p.results) ?? []) : null), [shown, data]);
}

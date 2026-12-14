"use client";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { apiGet, apiPost, apiPut } from "@/lib/api";
import type { FilterSuggestionSettings } from "@/types/generated/FilterSuggestionSettings";

const KEY = ["filter-suggestions"];

/** Settings → Filters: "Suggest filters" and the senders turned down (#89). */
export function useFilterSuggestionSettings() {
  return useQuery({
    queryKey: KEY,
    queryFn: () => apiGet<FilterSuggestionSettings>("/filters/suggestions"),
  });
}

/** Suggestions on or off ("Never ask"); off forgets what was counted. */
export function useSetFilterSuggestions() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (enabled: boolean) => apiPut<FilterSuggestionSettings>("/filters/suggestions", { enabled }),
    onSuccess: (data) => queryClient.setQueryData(KEY, data),
  });
}

/** "Not for this sender": a sender's address or a domain. */
export function useDismissFilterSuggestion() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (key: string) => apiPost<FilterSuggestionSettings>("/filters/suggestions/dismissed", { key }),
    onSuccess: (data) => queryClient.setQueryData(KEY, data),
  });
}

/** Undoes "Not for this sender". */
export function useUndismissFilterSuggestion() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (key: string) => apiPost<FilterSuggestionSettings>("/filters/suggestions/dismissed/remove", { key }),
    onSuccess: (data) => queryClient.setQueryData(KEY, data),
  });
}

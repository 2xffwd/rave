"use client";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { apiGet, apiPut } from "@/lib/api";
import { ApiRequestError } from "@/lib/apiErrors";
import type { AutoEmptyPreviewFolder, AutoEmptySettings, AutoEmptyUpdate } from "@/types/autoEmpty";

const KEY = ["auto-empty"] as const;

export function useAutoEmpty() {
  return useQuery({ queryKey: KEY, queryFn: () => apiGet<AutoEmptySettings>("/settings/auto-empty") });
}

export function useUpdateAutoEmpty() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (p: AutoEmptyUpdate) => apiPut<AutoEmptySettings>("/settings/auto-empty", p),
    onSuccess: (result) => queryClient.setQueryData(KEY, result),
    // Changed elsewhere meanwhile: show what is stored now.
    onError: (e) => {
      if (e instanceof ApiRequestError && e.code === "AUTO_EMPTY_CHANGED") void queryClient.invalidateQueries({ queryKey: KEY });
    },
  });
}

/**
 * How many messages would be deleted for good right away in each folder given
 * a period (the others are left out). Asked of the mail server each time: no
 * stale counts.
 */
export function useAutoEmptyPreview(periods: { trash?: number; junk?: number }, enabled: boolean) {
  const params = new URLSearchParams();
  if (periods.trash) params.set("trash_days", String(periods.trash));
  if (periods.junk) params.set("junk_days", String(periods.junk));
  const query = params.toString();
  return useQuery({
    queryKey: [...KEY, "preview", query],
    queryFn: () => apiGet<{ folders: AutoEmptyPreviewFolder[] }>(`/settings/auto-empty/preview?${query}`).then((r) => r.folders),
    enabled: enabled && query !== "",
    staleTime: 0,
    gcTime: 0,
  });
}

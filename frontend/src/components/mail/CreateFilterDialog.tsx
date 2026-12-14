"use client";

import { createPortal } from "react-dom";
import { useFilters } from "@/hooks/useFilters";
import { useFolders } from "@/hooks/useFolders";
import { useTags } from "@/hooks/useTags";
import { FilterRuleDialog } from "@/components/settings/FilterRuleDialog";
import { withoutBodyConditions, type FilterSource } from "@/lib/filterFromSearch";

/**
 * The filter editor of Settings → Filters, opened from the mail view with a
 * new rule made from a search or a message ("Create filter", #88). It sits
 * on the page's body, above the mail view. It waits for the filter list,
 * which says whether the rules are a server-side Sieve script (no body
 * conditions there).
 */
export function CreateFilterDialog({ source, onClose }: { source: FilterSource; onClose: () => void }) {
  const { data, isLoading } = useFilters();
  const { data: foldersData } = useFolders();
  const { data: tagsData } = useTags();
  const folders = (foldersData?.folders ?? []).map((f) => f.name);
  const tags = (tagsData?.tags ?? []).map((tag) => ({ id: tag.id, name: tag.name }));
  if (isLoading) return null;
  const sieveMode = data?.source === "sieve";
  return createPortal(
    <FilterRuleDialog
      mode={{ type: "create", source: sieveMode ? withoutBodyConditions(source) : source }}
      folders={folders}
      tags={tags}
      sieveMode={sieveMode}
      sievePush={!!data?.sieve_push}
      rules={data?.rules ?? []}
      onClose={onClose}
    />,
    document.body,
  );
}

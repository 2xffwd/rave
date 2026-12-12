"use client";

import { useUiStore } from "@/stores/useUiStore";
import { selectsAllMatching } from "@/lib/messageSelection";
import { useCurrentMatchingSet, useMatchingCount, type MatchingSet } from "@/hooks/useBulkJobs";
import { useTranslations } from "@/lib/i18n";
import { formatNumber } from "@/lib/i18n/format";

/**
 * Gmail's "Select all N matching": once every loaded row of a folder's list
 * or of the search results is selected and there are more, a line above the
 * list offers to select all of them. Then the selection bar's actions run on
 * the server over the whole set (useBulkActions). Not on a tag's list.
 *
 * `loaded`: rows on screen; `more`: the list may go on past them (more pages,
 * or a search that showed its first page only). The number comes from the
 * server once the loaded rows are all selected.
 */
export function SelectAllMatchingBanner({ loaded, allLoadedSelected, more }: { loaded: number; allLoadedSelected: boolean; more: boolean }) {
  const allMatching = useUiStore(selectsAllMatching);
  const set = useCurrentMatchingSet();
  // Nothing is asked of the server until the loaded rows are all selected.
  if (!set || !(allMatching || (allLoadedSelected && more))) return null;
  return <Banner set={set} loaded={loaded} allMatching={allMatching} />;
}

function Banner({ set, loaded, allMatching }: { set: MatchingSet; loaded: number; allMatching: boolean }) {
  const t = useTranslations("bulk");
  const setSelectAllMatching = useUiStore((s) => s.setSelectAllMatching);
  const clearBulkSelection = useUiStore((s) => s.clearBulkSelection);
  const { data } = useMatchingCount(set, true);
  if (!data || (!allMatching && data.count <= loaded)) return null;
  const total = formatNumber(data.count);

  return (
    <div
      role="status"
      data-testid="select-all-matching"
      className="flex shrink-0 flex-wrap items-center justify-center gap-x-2 gap-y-0.5 border-b border-border bg-muted/40 px-3 py-1.5 text-center text-xs text-muted-foreground"
    >
      {allMatching ? (
        <>
          <span>{t("allMatchingSelected", { count: total })}</span>
          <button type="button" onClick={clearBulkSelection} className="font-medium text-primary underline-offset-4 hover:underline">
            {t("clearSelection")}
          </button>
        </>
      ) : (
        <>
          <span>{t("allLoadedSelected", { count: formatNumber(loaded) })}</span>
          <button type="button" onClick={() => setSelectAllMatching(true)} className="font-medium text-primary underline-offset-4 hover:underline">
            {data.capped ? t("selectFirstMatching", { count: total }) : t("selectAllMatching", { count: total })}
          </button>
        </>
      )}
    </div>
  );
}

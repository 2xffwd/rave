"use client";

import { useEffect, useState } from "react";
import { ListFilter, X } from "lucide-react";
import { toast } from "sonner";
import { useTags } from "@/hooks/useTags";
import { useDismissFilterSuggestion, useSetFilterSuggestions, useUndismissFilterSuggestion } from "@/hooks/useFilterSuggestions";
import { useFilterSuggestionStore } from "@/stores/useFilterSuggestionStore";
import { sourceFromSuggestion, type FilterSource } from "@/lib/filterFromSearch";
import { decodeImapUtf7 } from "@/lib/imapUtf7";
import { errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import type { FilterSuggestion } from "@/types/generated/FilterSuggestion";
import { CreateFilterDialog } from "./CreateFilterDialog";

/** How long the suggestion stays up when left alone. */
const SHOW_MS = 15_000;

type T = ReturnType<typeof useTranslations<"settings.filters.suggest">>;

/** "You often move mail from X to Y. Create a filter?" */
export function suggestionText(t: T, s: FilterSuggestion, tagName: string | undefined): string {
  const from = s.by_domain ? t("anyoneAt", { domain: s.key }) : s.key;
  return s.kind === "tag"
    ? t("toastTag", { from, tag: tagName ?? s.target })
    : t("toastFolder", { from, folder: decodeImapUtf7(s.target) });
}

/**
 * The suggestion as the toast shows it: what the user keeps doing, and
 * Create filter, Not for this sender (or domain) and Never ask.
 */
export function FilterSuggestionToast({
  suggestion,
  tagName,
  onCreate,
  onNotForSender,
  onNeverAsk,
  onClose,
}: {
  suggestion: FilterSuggestion;
  tagName?: string;
  onCreate: () => void;
  onNotForSender: () => void;
  onNeverAsk: () => void;
  onClose: () => void;
}) {
  const t = useTranslations("settings.filters.suggest");
  const tc = useTranslations("common");
  const button = "rounded-md px-2 py-1 text-xs font-medium hover:bg-background/15";
  return (
    <div
      role="status"
      data-testid="filter-suggestion"
      className="flex w-[min(28rem,calc(100vw-2rem))] items-start gap-3 rounded-lg border border-border bg-foreground p-3 text-sm text-background shadow-lg"
    >
      <ListFilter className="mt-0.5 size-4 shrink-0" />
      <div className="min-w-0 flex-1">
        <p className="break-words">{suggestionText(t, suggestion, tagName)}</p>
        <div className="mt-2 flex flex-wrap gap-1">
          <button type="button" onClick={onCreate} className="rounded-md bg-background px-2 py-1 text-xs font-medium text-foreground hover:bg-background/90">
            {t("create")}
          </button>
          <button type="button" onClick={onNotForSender} className={button}>
            {suggestion.by_domain ? t("notForDomain") : t("notForSender")}
          </button>
          <button type="button" onClick={onNeverAsk} className={button}>
            {t("neverAsk")}
          </button>
        </div>
      </div>
      <button type="button" onClick={onClose} aria-label={tc("close")} className="shrink-0 opacity-70 hover:opacity-100">
        <X className="size-4" />
      </button>
    </div>
  );
}

/**
 * Shows the filter suggestion a move or a tag brought back (#89) as a toast
 * that does not stop the user: Create filter opens the filter editor with the
 * sender (or domain) and the move or tag, and "Also apply to existing
 * messages" on offer. Lives in the mail view.
 */
export function FilterSuggestionPrompt() {
  const t = useTranslations("settings.filters.suggest");
  const tc = useTranslations("common");
  const suggestion = useFilterSuggestionStore((s) => s.suggestion);
  const taken = useFilterSuggestionStore((s) => s.taken);
  const { data: tagsData } = useTags();
  const dismiss = useDismissFilterSuggestion();
  const undismiss = useUndismissFilterSuggestion();
  const setEnabled = useSetFilterSuggestions();
  const [source, setSource] = useState<FilterSource | null>(null);

  const tagName = suggestion?.kind === "tag" ? tagsData?.tags.find((tag) => tag.id === suggestion.target)?.name : undefined;
  const dismissMutate = dismiss.mutate;
  const undismissMutate = undismiss.mutate;
  const setEnabledMutate = setEnabled.mutate;

  useEffect(() => {
    if (!suggestion) return;
    taken();
    const id = `filter-suggestion-${suggestion.key}`;
    const failed = (e: unknown) => toast.error(tc("errorWithReason", { message: tc("saveFailed"), reason: errorMessage(e) }));
    toast.custom(
      (toastId) => (
        <FilterSuggestionToast
          suggestion={suggestion}
          tagName={tagName}
          onClose={() => toast.dismiss(toastId)}
          onCreate={() => {
            toast.dismiss(toastId);
            setSource(sourceFromSuggestion(suggestion));
          }}
          onNotForSender={() => {
            toast.dismiss(toastId);
            dismissMutate(suggestion.key, {
              onSuccess: () =>
                toast.success(t("dismissedToast", { key: suggestion.key }), {
                  action: { label: tc("undo"), onClick: () => undismissMutate(suggestion.key, { onError: failed }) },
                }),
              onError: failed,
            });
          }}
          onNeverAsk={() => {
            toast.dismiss(toastId);
            setEnabledMutate(false, {
              onSuccess: () =>
                toast.success(t("offToast"), {
                  action: { label: tc("undo"), onClick: () => setEnabledMutate(true, { onError: failed }) },
                }),
              onError: failed,
            });
          }}
        />
      ),
      { id, duration: SHOW_MS },
    );
  }, [suggestion, tagName, taken, t, tc, dismissMutate, undismissMutate, setEnabledMutate]);

  return source ? <CreateFilterDialog source={source} onClose={() => setSource(null)} /> : null;
}

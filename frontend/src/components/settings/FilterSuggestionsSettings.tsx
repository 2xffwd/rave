"use client";

import { toast } from "sonner";
import { Switch } from "@/components/ui/switch";
import {
  useFilterSuggestionSettings,
  useSetFilterSuggestions,
  useUndismissFilterSuggestion,
} from "@/hooks/useFilterSuggestions";
import { errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { formatDate } from "@/lib/i18n/format";
import { SettingsBlock, SettingsRow, SettingsSection } from "./SettingsUi";

/**
 * Settings → Filters: "Suggest filters" (#89) and the senders and domains
 * the user turned down ("Not for this sender"), each with Undo.
 */
export function FilterSuggestionsSettings() {
  const t = useTranslations("settings.filters.suggest");
  const tc = useTranslations("common");
  const { data } = useFilterSuggestionSettings();
  const setEnabled = useSetFilterSuggestions();
  const undismiss = useUndismissFilterSuggestion();
  const failed = (e: unknown) => toast.error(tc("errorWithReason", { message: tc("saveFailed"), reason: errorMessage(e) }));

  if (!data) return null;
  return (
    <SettingsSection id="setting-filter-suggestions" title={t("title")} description={t("description")}>
      <SettingsRow label={t("toggle")} description={t("toggleHint")}>
        <Switch
          aria-label={t("toggle")}
          checked={data.enabled}
          disabled={setEnabled.isPending}
          onChange={(on) => setEnabled.mutate(on, { onError: failed })}
        />
      </SettingsRow>
      <SettingsBlock label={t("dismissedTitle")} description={t("dismissedHint")}>
        {data.dismissed.length === 0 ? (
          <p className="text-xs text-muted-foreground">{t("dismissedEmpty")}</p>
        ) : (
          <ul className="divide-y divide-border rounded-md border border-border" aria-label={t("dismissedTitle")}>
            {data.dismissed.map((d) => (
              <li key={d.key} className="flex items-center gap-3 px-3 py-2 text-sm">
                <span className="min-w-0 flex-1 truncate">{d.key}</span>
                <span className="shrink-0 text-xs text-muted-foreground">{formatDate(d.at * 1000)}</span>
                <button
                  type="button"
                  onClick={() => undismiss.mutate(d.key, { onError: failed })}
                  disabled={undismiss.isPending}
                  aria-label={t("undoFor", { key: d.key })}
                  className="shrink-0 text-xs text-primary hover:underline disabled:opacity-50"
                >
                  {tc("undo")}
                </button>
              </li>
            ))}
          </ul>
        )}
      </SettingsBlock>
    </SettingsSection>
  );
}

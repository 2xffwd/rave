"use client";

import { useState } from "react";
import { Plus, Trash2, Pencil, Loader2, ChevronUp, ChevronDown, Play } from "lucide-react";
import { toast } from "sonner";
import { useFilters, useDeleteFilter, useUpdateFilter, useReorderFilters, useApplyFilters } from "@/hooks/useFilters";
import { useFolders } from "@/hooks/useFolders";
import { useTags } from "@/hooks/useTags";
import type { FilterRule } from "@/types/filter";
import { cn } from "@/lib/utils";
import { decodeImapUtf7 } from "@/lib/imapUtf7";
import { Button } from "@/components/ui/button";
import { SettingsCard, SettingsLoading, SettingsPage, SettingsSection } from "./SettingsUi";
import { useTranslations } from "@/lib/i18n";
import { formatNumber } from "@/lib/i18n/format";
import { FilterSuggestionsSettings } from "./FilterSuggestionsSettings";
import { FilterRuleDialog, actionLabel, fieldLabel, opLabel, type DialogMode, type FiltersT } from "./FilterRuleDialog";

// ---------------------------------------------------------------------------
// Rule description
// ---------------------------------------------------------------------------

function ruleDescription(rule: FilterRule, tagNames: Map<string, string>, t: FiltersT): string {
  if (rule.raw !== undefined) {
    const first = rule.raw.split("\n").find((l) => l.trim() && !l.trim().startsWith("#")) ?? "";
    return t("describe.sieve", { text: first.trim() });
  }
  const actions = actionsDescription(rule, tagNames, t);
  if (rule.conditions.length === 0) {
    return t("describe.everyMessage", { actions });
  }
  const sep = rule.match_mode === "any" ? t("describe.or") : t("describe.and");
  const conds = rule.conditions.map((c) => {
    if (c.field === "has_attachment") return t("describe.hasAttachment");
    if (c.field === "is_reply") return t("describe.isReply");
    if (c.field === "size") {
      const bytes = parseInt(c.value, 10) || 0;
      const size = bytes >= 1_000_000 ? `${formatNumber(bytes / 1_000_000)} MB` : `${formatNumber(Math.round(bytes / 1024))} kB`;
      return t("describe.size", { op: opLabel(t, c.op), size });
    }
    return t("describe.condition", { field: fieldLabel(t, c.field), op: opLabel(t, c.op), value: c.value });
  }).join(` ${sep} `);

  return t("describe.rule", { conditions: conds, actions });
}

function actionsDescription(rule: FilterRule, tagNames: Map<string, string>, t: FiltersT): string {
  return rule.actions.map((a) => {
    const label = actionLabel(t, a.action_type);
    const value =
      a.action_type === "move" && a.action_value ? decodeImapUtf7(a.action_value)
      : a.action_type === "tag" && a.action_value ? (tagNames.get(a.action_value) ?? a.action_value)
      : a.action_value;
    return value ? `${label} ${value}` : label;
  }).join(", ");
}

// ---------------------------------------------------------------------------
// Main component
// ---------------------------------------------------------------------------

export function FiltersSettings() {
  const t = useTranslations("settings.filters");
  const { data, isLoading } = useFilters();
  const { data: foldersData } = useFolders();
  const { data: tagsData } = useTags();
  const deleteFilter = useDeleteFilter();
  const updateFilter = useUpdateFilter();
  const reorderFilters = useReorderFilters();
  const applyFilters = useApplyFilters();

  const [dialogMode, setDialogMode] = useState<DialogMode | null>(null);

  const folders = (foldersData?.folders ?? []).map((f) => f.name);
  const tags = (tagsData?.tags ?? []).map((tag) => ({ id: tag.id, name: tag.name }));
  const tagNames = new Map(tags.map((t) => [t.id, t.name]));

  const handleDelete = (rule: FilterRule) => {
    deleteFilter.mutate({ id: rule.id, version: rule.version }, {
      onSuccess: () => toast.success(t("deletedToast", { name: rule.name })),
      onError: (e) => toast.error(t("failed", { reason: e.message })),
    });
  };

  const handleToggleEnabled = (rule: FilterRule) => {
    updateFilter.mutate(
      { id: rule.id, data: { enabled: !rule.enabled, ...(rule.version ? { version: rule.version } : {}) } },
      { onError: (e) => toast.error(t("failed", { reason: e.message })) },
    );
  };

  const handleMove = (rules: FilterRule[], index: number, direction: -1 | 1) => {
    const next = index + direction;
    if (next < 0 || next >= rules.length) return;
    const reordered = [...rules];
    [reordered[index], reordered[next]] = [reordered[next], reordered[index]];
    reorderFilters.mutate(
      { ids: reordered.map((r) => r.id) },
      { onError: (e) => toast.error(t("reorderFailed", { reason: e.message })) },
    );
  };

  const handleApply = () => {
    applyFilters.mutate(undefined, {
      onSuccess: (data) => {
        if (data.errors.length > 0) {
          toast.warning(t("appliedWithErrors", { count: data.applied, errors: data.errors.length }));
        } else {
          toast.success(t("applied", { count: data.applied }));
        }
      },
      onError: (e) => toast.error(t("failed", { reason: e.message })),
    });
  };

  if (isLoading) {
    return <SettingsLoading label={t("loading")} />;
  }

  const rules = data?.rules ?? [];
  const sieveMode = data?.source === "sieve";

  return (
    <SettingsPage
      title={t("title")}
      description={
        sieveMode
          ? t("descriptionSieve")
          : t("description")
      }
      actions={
        <>
          {rules.length > 0 && (
            <Button variant="outline" size="sm" onClick={handleApply} disabled={applyFilters.isPending} title={t("applyHint")}>
              {applyFilters.isPending ? <Loader2 className="size-4 animate-spin" /> : <Play className="size-4" />}
              {t("applyToInbox")}
            </Button>
          )}
          <Button size="sm" onClick={() => setDialogMode({ type: "create" })}>
            <Plus className="size-4" />
            {t("newRule")}
          </Button>
        </>
      }
    >
      <SettingsSection id="setting-filters" title={t("rulesTitle")} description={t("rulesDescription")} card={false}>
      {rules.length === 0 ? (
        <div className="rounded-lg border border-dashed border-border p-8 text-center">
          <p className="text-sm text-muted-foreground">{t("empty")}</p>
          <button type="button" onClick={() => setDialogMode({ type: "create" })} className="mt-2 text-sm text-primary hover:underline">
            {t("createFirst")}
          </button>
        </div>
      ) : (
        <SettingsCard>
          {rules.map((rule, index) => (
            <div key={rule.id} className="flex items-center gap-3 px-4 py-3">
              {/* Reorder buttons */}
              <div className="flex flex-col">
                <button
                  type="button"
                  onClick={() => handleMove(rules, index, -1)}
                  disabled={index === 0 || reorderFilters.isPending}
                  className="text-muted-foreground hover:text-foreground disabled:opacity-25"
                  aria-label={t("moveUp")}
                >
                  <ChevronUp className="size-3.5" />
                </button>
                <button
                  type="button"
                  onClick={() => handleMove(rules, index, 1)}
                  disabled={index === rules.length - 1 || reorderFilters.isPending}
                  className="text-muted-foreground hover:text-foreground disabled:opacity-25"
                  aria-label={t("moveDown")}
                >
                  <ChevronDown className="size-3.5" />
                </button>
              </div>

              <input
                type="checkbox"
                checked={rule.enabled}
                onChange={() => handleToggleEnabled(rule)}
                disabled={rule.raw !== undefined}
                title={rule.raw !== undefined ? t("editSieveToChange") : undefined}
                className="rounded border-border disabled:opacity-40"
                aria-label={rule.enabled ? t("disableRule", { name: rule.name }) : t("enableRule", { name: rule.name })}
              />

              <div className="flex-1 min-w-0">
                <div className="flex items-center gap-2">
                  <span className="text-sm font-medium truncate">{rule.name}</span>
                  {rule.stop_processing && (
                    <span className="shrink-0 rounded px-1 py-0.5 text-xs bg-muted text-muted-foreground">{t("stops")}</span>
                  )}
                  {rule.agent && (
                    <span className="shrink-0 rounded px-1 py-0.5 text-xs bg-muted text-muted-foreground" title={t("agentMadeHint")}>
                      {t("agentMade")}
                    </span>
                  )}
                </div>
                <div className="text-xs text-muted-foreground truncate">{ruleDescription(rule, tagNames, t)}</div>
              </div>

              <button
                type="button"
                onClick={() => setDialogMode({ type: "edit", rule })}
                className="text-muted-foreground hover:text-foreground"
                aria-label={t("editRule")}
              >
                <Pencil className="size-4" />
              </button>
              <button
                type="button"
                onClick={() => handleDelete(rule)}
                className={cn("text-muted-foreground hover:text-destructive", deleteFilter.isPending && "opacity-50 pointer-events-none")}
                aria-label={t("deleteRule")}
              >
                <Trash2 className="size-4" />
              </button>
            </div>
          ))}
        </SettingsCard>
      )}
      </SettingsSection>

      <FilterSuggestionsSettings />

      {dialogMode && (
        <FilterRuleDialog mode={dialogMode} folders={folders} tags={tags} sieveMode={sieveMode} sievePush={!!data?.sieve_push} rules={rules} onClose={() => setDialogMode(null)} />
      )}
    </SettingsPage>
  );
}

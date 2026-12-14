"use client";

import { useState } from "react";
import { Plus, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { useCreateFilter, useUpdateFilter } from "@/hooks/useFilters";
import type { FilterRule, FilterCondition, FilterAction, CreateFilterRule } from "@/types/filter";
import { cn } from "@/lib/utils";
import { decodeImapUtf7 } from "@/lib/imapUtf7";
import { useTranslations } from "@/lib/i18n";

// ---------------------------------------------------------------------------
// Label maps
// ---------------------------------------------------------------------------

export type FiltersT = ReturnType<typeof useTranslations<"settings.filters">>;

const FIELD_KEYS = {
  from: "from",
  to: "to",
  cc: "cc",
  subject: "subject",
  body: "body",
  has_attachment: "hasAttachment",
  is_reply: "isReply",
  size: "size",
} as const;

const OP_KEYS = {
  contains: "contains",
  not_contains: "notContains",
  equals: "equals",
  not_equals: "notEquals",
  starts_with: "startsWith",
  ends_with: "endsWith",
  matches_regex: "matchesRegex",
  greater_than: "greaterThan",
  less_than: "lessThan",
  domain_contains: "domainContains",
  domain_equals: "domainEquals",
} as const;

const ACTION_KEYS = {
  move: "move",
  mark_read: "markRead",
  mark_starred: "markStarred",
  delete: "delete",
  tag: "tag",
  forward: "forward",
} as const;

export const fieldLabel = (t: FiltersT, field: string) =>
  field in FIELD_KEYS ? t(`fields.${FIELD_KEYS[field as keyof typeof FIELD_KEYS]}`) : field;
export const opLabel = (t: FiltersT, op: string) => (op in OP_KEYS ? t(`ops.${OP_KEYS[op as keyof typeof OP_KEYS]}`) : op);
export const actionLabel = (t: FiltersT, action: string) =>
  action in ACTION_KEYS ? t(`actions.${ACTION_KEYS[action as keyof typeof ACTION_KEYS]}`) : action;

// Fields that have no op/value inputs (boolean checks)
const BOOLEAN_FIELDS = new Set(["has_attachment", "is_reply"]);
// Fields that use numeric ops only
const NUMERIC_FIELDS = new Set(["size"]);
// Address fields (domain ops apply)
const ADDRESS_FIELDS = new Set(["from", "to", "cc"]);

// ---------------------------------------------------------------------------
// Size value helpers (store bytes, display in KB/MB)
// ---------------------------------------------------------------------------

type SizeUnit = "KB" | "MB";

function bytesToDisplay(bytes: string): { value: string; unit: SizeUnit } {
  const n = parseInt(bytes, 10) || 0;
  if (n >= 1_000_000 && n % 1_000_000 === 0) return { value: String(n / 1_000_000), unit: "MB" };
  return { value: String(Math.round(n / 1024) || 1), unit: "KB" };
}

function displayToBytes(value: string, unit: SizeUnit): string {
  const n = parseInt(value, 10) || 0;
  return String(unit === "MB" ? n * 1_000_000 : n * 1024);
}

// ---------------------------------------------------------------------------
// ConditionRow
// ---------------------------------------------------------------------------

function ConditionRow({
  condition,
  onChange,
  onRemove,
  sieveMode,
}: {
  condition: FilterCondition;
  onChange: (c: FilterCondition) => void;
  onRemove: () => void;
  /** Server-side Sieve: only what Sieve can test on headers is offered. */
  sieveMode: boolean;
}) {
  const t = useTranslations("settings.filters");
  const isBoolean = BOOLEAN_FIELDS.has(condition.field);
  const isNumeric = NUMERIC_FIELDS.has(condition.field);

  // Local size display state
  const sizeDisplay = isNumeric ? bytesToDisplay(condition.value || "0") : null;

  return (
    <div className="flex flex-wrap items-center gap-2">
      {/* Field selector */}
      <select
        value={condition.field}
        onChange={(e) => {
          const field = e.target.value as FilterCondition["field"];
          const op: FilterCondition["op"] = NUMERIC_FIELDS.has(field)
            ? "greater_than"
            : BOOLEAN_FIELDS.has(field)
              ? "contains"
              : "contains";
          onChange({ field, op, value: NUMERIC_FIELDS.has(field) ? "1048576" : "" });
        }}
        aria-label={t("field")}
        className="rounded-md border border-border bg-background px-2 py-1.5 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
      >
        <option value="from">{t("fields.from")}</option>
        <option value="to">{t("fields.to")}</option>
        <option value="cc">{t("fields.cc")}</option>
        <option value="subject">{t("fields.subject")}</option>
        {!sieveMode && <option value="body">{t("fields.body")}</option>}
        <option value="has_attachment">{t("fields.hasAttachment")}</option>
        <option value="is_reply">{t("fields.isReply")}</option>
        <option value="size">{t("fields.size")}</option>
      </select>

      {/* Operator - string fields only */}
      {!isBoolean && !isNumeric && (
        <select
          value={condition.op}
          onChange={(e) => onChange({ ...condition, op: e.target.value as FilterCondition["op"] })}
          className="rounded-md border border-border bg-background px-2 py-1.5 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
        >
          <option value="contains">{t("ops.contains")}</option>
          <option value="not_contains">{t("ops.notContains")}</option>
          <option value="equals">{t("ops.equals")}</option>
          <option value="not_equals">{t("ops.notEquals")}</option>
          <option value="starts_with">{t("ops.startsWith")}</option>
          <option value="ends_with">{t("ops.endsWith")}</option>
          {ADDRESS_FIELDS.has(condition.field) && <option value="domain_contains">{t("ops.domainContains")}</option>}
          {ADDRESS_FIELDS.has(condition.field) && <option value="domain_equals">{t("ops.domainEquals")}</option>}
          {!sieveMode && <option value="matches_regex">{t("ops.matchesRegex")}</option>}
        </select>
      )}

      {/* Operator - size field */}
      {isNumeric && (
        <select
          value={condition.op}
          onChange={(e) => onChange({ ...condition, op: e.target.value as FilterCondition["op"] })}
          className="rounded-md border border-border bg-background px-2 py-1.5 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
        >
          <option value="greater_than">{t("ops.greaterThan")}</option>
          <option value="less_than">{t("ops.lessThan")}</option>
        </select>
      )}

      {/* Value - string fields */}
      {!isBoolean && !isNumeric && (
        <input
          type="text"
          value={condition.value}
          onChange={(e) => onChange({ ...condition, value: e.target.value })}
          placeholder={condition.op === "matches_regex" ? t("regexPlaceholder") : t("valuePlaceholder")}
          aria-label={t("value")}
          className="flex-1 min-w-32 rounded-md border border-border bg-background px-2 py-1.5 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
        />
      )}

      {/* Value - size field: number + unit */}
      {isNumeric && sizeDisplay && (
        <>
          <input
            type="number"
            min="1"
            value={sizeDisplay.value}
            onChange={(e) => {
              const bytes = displayToBytes(e.target.value, sizeDisplay.unit);
              onChange({ ...condition, value: bytes });
            }}
            className="w-20 rounded-md border border-border bg-background px-2 py-1.5 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
          />
          <select
            value={sizeDisplay.unit}
            onChange={(e) => {
              const unit = e.target.value as SizeUnit;
              const bytes = displayToBytes(sizeDisplay.value, unit);
              onChange({ ...condition, value: bytes });
            }}
            className="rounded-md border border-border bg-background px-2 py-1.5 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
          >
            <option value="KB">kB</option>
            <option value="MB">MB</option>
          </select>
        </>
      )}

      <button
        type="button"
        onClick={onRemove}
        className="text-muted-foreground hover:text-destructive"
        aria-label={t("removeCondition")}
      >
        <Trash2 className="size-3.5" />
      </button>
    </div>
  );
}

// ---------------------------------------------------------------------------
// ActionRow
// ---------------------------------------------------------------------------

function ActionRow({
  action,
  folders,
  tags,
  onChange,
  onRemove,
  canRemove,
}: {
  action: FilterAction;
  folders: string[];
  tags: { id: string; name: string }[];
  onChange: (a: FilterAction) => void;
  onRemove: () => void;
  canRemove: boolean;
}) {
  const t = useTranslations("settings.filters");
  return (
    <div className="flex flex-wrap items-center gap-2">
      <select
        value={action.action_type}
        onChange={(e) =>
          onChange({ action_type: e.target.value as FilterAction["action_type"], action_value: null })
        }
        className="rounded-md border border-border bg-background px-2 py-1.5 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
      >
        <option value="move">{t("actions.move")}</option>
        <option value="mark_read">{t("actions.markRead")}</option>
        <option value="mark_starred">{t("actions.markStarred")}</option>
        <option value="delete">{t("actions.delete")}</option>
        {/* In Sieve mode a tag is written as `addflag "<keyword>"`. */}
        <option value="tag">{t("actions.tag")}</option>
        <option value="forward">{t("actions.forward")}</option>
      </select>

      {action.action_type === "move" && (
        <select
          value={action.action_value ?? ""}
          onChange={(e) => onChange({ ...action, action_value: e.target.value || null })}
          className="rounded-md border border-border bg-background px-2 py-1.5 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
        >
          <option value="">{t("selectFolder")}</option>
          {folders.map((f) => (
            <option key={f} value={f}>{decodeImapUtf7(f)}</option>
          ))}
        </select>
      )}

      {action.action_type === "tag" && (
        <select
          value={action.action_value ?? ""}
          onChange={(e) => onChange({ ...action, action_value: e.target.value || null })}
          className="rounded-md border border-border bg-background px-2 py-1.5 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
        >
          <option value="">{t("selectTag")}</option>
          {tags.map((tag) => (
            <option key={tag.id} value={tag.id}>{tag.name}</option>
          ))}
        </select>
      )}

      {action.action_type === "forward" && (
        <input
          type="email"
          value={action.action_value ?? ""}
          onChange={(e) => onChange({ ...action, action_value: e.target.value || null })}
          placeholder="email@example.com"
          className="flex-1 min-w-44 rounded-md border border-border bg-background px-2 py-1.5 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
        />
      )}

      {canRemove && (
        <button
          type="button"
          onClick={onRemove}
          className="text-muted-foreground hover:text-destructive"
          aria-label={t("removeAction")}
        >
          <Trash2 className="size-3.5" />
        </button>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Dialog
// ---------------------------------------------------------------------------

export type DialogMode = { type: "create" } | { type: "edit"; rule: FilterRule };

export function FilterRuleDialog({
  mode,
  folders,
  tags,
  onClose,
  sieveMode,
}: {
  mode: DialogMode;
  folders: string[];
  tags: { id: string; name: string }[];
  onClose: () => void;
  sieveMode: boolean;
}) {
  const t = useTranslations("settings.filters");
  const tc = useTranslations("common");
  const createFilter = useCreateFilter();
  const updateFilter = useUpdateFilter();

  const initial = mode.type === "edit" ? mode.rule : null;

  const [name, setName] = useState(initial?.name ?? "");
  const [enabled, setEnabled] = useState(initial?.enabled ?? true);
  const [matchMode, setMatchMode] = useState<"all" | "any">(initial?.match_mode ?? "all");
  const [stopProcessing, setStopProcessing] = useState(initial?.stop_processing ?? false);
  const [conditions, setConditions] = useState<FilterCondition[]>(
    initial?.conditions ?? [{ field: "from", op: "contains", value: "" }],
  );
  const [actions, setActions] = useState<FilterAction[]>(
    initial?.actions?.length ? initial.actions : [{ action_type: "move", action_value: null }],
  );
  // A rule kept as Sieve text (server-side Sieve mode) is edited as text.
  const [rawText, setRawText] = useState<string | null>(initial?.raw ?? null);

  const addCondition = () =>
    setConditions((p) => [...p, { field: "from", op: "contains", value: "" }]);

  const updateCondition = (i: number, c: FilterCondition) =>
    setConditions((p) => p.map((x, idx) => (idx === i ? c : x)));

  const removeCondition = (i: number) =>
    setConditions((p) => p.filter((_, idx) => idx !== i));

  const addAction = () =>
    setActions((p) => [...p, { action_type: "mark_read", action_value: null }]);

  const updateAction = (i: number, a: FilterAction) =>
    setActions((p) => p.map((x, idx) => (idx === i ? a : x)));

  const removeAction = (i: number) =>
    setActions((p) => p.filter((_, idx) => idx !== i));

  const handleSave = () => {
    if (!name.trim()) { toast.error(t("nameRequired")); return; }
    if (rawText !== null) {
      if (!rawText.trim()) { toast.error(t("sieveEmpty")); return; }
      const data = { name, raw: rawText };
      const opts = {
        onSuccess: () => { toast.success(t("savedToast")); onClose(); },
        onError: (e: Error) => toast.error(t("failed", { reason: e.message })),
      };
      if (mode.type === "create") {
        createFilter.mutate({ ...data, conditions: [], actions: [] }, opts);
      } else {
        updateFilter.mutate({ id: mode.rule.id, data }, opts);
      }
      return;
    }
    // In Sieve mode a rule without conditions applies to every message (`if true`).
    if (conditions.length === 0 && !sieveMode) { toast.error(t("conditionRequired")); return; }
    for (const action of actions) {
      if ((action.action_type === "move" || action.action_type === "tag") && !action.action_value) {
        toast.error(t("actionNeedsSelection", { action: actionLabel(t, action.action_type) }));
        return;
      }
      if (action.action_type === "forward") {
        const addr = action.action_value ?? "";
        if (!addr || !addr.includes("@")) {
          toast.error(t("forwardNeedsAddress"));
          return;
        }
      }
    }

    const payload: CreateFilterRule = { name, enabled, match_mode: matchMode, stop_processing: stopProcessing, conditions, actions };

    if (mode.type === "create") {
      createFilter.mutate(payload, {
        onSuccess: () => { toast.success(t("createdToast")); onClose(); },
        onError: (e) => toast.error(t("failed", { reason: e.message })),
      });
    } else {
      updateFilter.mutate({ id: mode.rule.id, data: payload }, {
        onSuccess: () => { toast.success(t("updatedToast")); onClose(); },
        onError: (e) => toast.error(t("failed", { reason: e.message })),
      });
    }
  };

  const isPending = createFilter.isPending || updateFilter.isPending;

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-background/80 backdrop-blur-sm">
      <div className="w-full max-w-lg rounded-xl border border-border bg-background shadow-xl">
        <div className="border-b border-border px-5 py-4">
          <h2 className="text-base font-semibold">
            {mode.type === "create" ? t("newRuleTitle") : t("editRuleTitle")}
          </h2>
        </div>

        <div className="space-y-5 p-5 max-h-[70vh] overflow-y-auto">
          {/* Name */}
          <div>
            <label className="block text-sm font-medium mb-1" htmlFor="rule-name">{tc("name")}</label>
            <input
              id="rule-name"
              type="text"
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder={t("ruleNamePlaceholder")}
              className="w-full rounded-md border border-border bg-background px-3 py-2 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
            />
            {sieveMode && mode.type === "create" && (
              <label className="mt-2 flex items-center gap-2 text-xs text-muted-foreground cursor-pointer">
                <input
                  type="checkbox"
                  checked={rawText !== null}
                  onChange={(e) => setRawText(e.target.checked ? "if header :contains \"subject\" \"\" {\n    keep;\n}" : null)}
                  className="rounded border-border"
                />
                {t("writeAsSieve")}
              </label>
            )}
          </div>

          {rawText !== null ? (
            <div>
              <label className="block text-sm font-medium mb-1" htmlFor="rule-raw">Sieve</label>
              <textarea
                id="rule-raw"
                value={rawText}
                onChange={(e) => setRawText(e.target.value)}
                rows={10}
                spellCheck={false}
                className="w-full rounded-md border border-border bg-background px-3 py-2 font-mono text-xs focus:outline-none focus:ring-2 focus:ring-primary/50"
              />
              <p className="mt-1 text-xs text-muted-foreground">
                {t("sieveTextHelp")}
              </p>
            </div>
          ) : (<>
          {/* Conditions */}
          <div>
            <div className="flex items-center justify-between mb-2">
              <div className="flex items-center gap-2">
                <span className="text-sm font-medium">{t("conditions")}</span>
                <div className="flex items-center rounded-md border border-border overflow-hidden text-xs">
                  <button
                    type="button"
                    onClick={() => setMatchMode("all")}
                    className={cn(
                      "px-2 py-1 transition-colors",
                      matchMode === "all" ? "bg-primary text-primary-foreground" : "text-muted-foreground hover:text-foreground",
                    )}
                  >{t("matchAll")}</button>
                  <button
                    type="button"
                    onClick={() => setMatchMode("any")}
                    className={cn(
                      "px-2 py-1 transition-colors",
                      matchMode === "any" ? "bg-primary text-primary-foreground" : "text-muted-foreground hover:text-foreground",
                    )}
                  >{t("matchAny")}</button>
                </div>
                <span className="text-xs text-muted-foreground">{t("mustMatch")}</span>
              </div>
              <button type="button" onClick={addCondition} className="flex items-center gap-1 text-xs text-primary hover:underline">
                <Plus className="size-3" /> {tc("add")}
              </button>
            </div>
            <div className="space-y-2">
              {conditions.map((c, i) => (
                <ConditionRow key={i} condition={c} sieveMode={sieveMode} onChange={(u) => updateCondition(i, u)} onRemove={() => removeCondition(i)} />
              ))}
              {conditions.length === 0 && (
                <p className="text-xs text-muted-foreground">{t("noConditions")}</p>
              )}
            </div>
          </div>

          {/* Actions */}
          <div>
            <div className="flex items-center justify-between mb-2">
              <span className="text-sm font-medium">{t("actionsTitle")}</span>
              <button type="button" onClick={addAction} className="flex items-center gap-1 text-xs text-primary hover:underline">
                <Plus className="size-3" /> {tc("add")}
              </button>
            </div>
            <div className="space-y-2">
              {actions.map((a, i) => (
                <ActionRow key={i} action={a} folders={folders} tags={tags}
                  onChange={(u) => updateAction(i, u)} onRemove={() => removeAction(i)} canRemove={actions.length > 1} />
              ))}
            </div>
          </div>
          </>)}

          {/* Options */}
          <div className="space-y-2">
            <label className="flex items-center gap-2 text-sm cursor-pointer">
              <input type="checkbox" checked={enabled} onChange={(e) => setEnabled(e.target.checked)} className="rounded border-border" />
              {t("enabled")}
            </label>
            <label className="flex items-center gap-2 text-sm cursor-pointer">
              <input type="checkbox" checked={stopProcessing} onChange={(e) => setStopProcessing(e.target.checked)} className="rounded border-border" />
              <span>
                {t("stopProcessing")}
                <span className="ml-1 text-xs text-muted-foreground">{t("stopProcessingHint")}</span>
              </span>
            </label>
          </div>
        </div>

        <div className="flex items-center justify-end gap-2 border-t border-border px-5 py-4">
          <button type="button" onClick={onClose} className="rounded-md px-4 py-2 text-sm text-muted-foreground hover:text-foreground">
            {tc("cancel")}
          </button>
          <button
            type="button" onClick={handleSave} disabled={isPending}
            className="rounded-md bg-primary px-4 py-2 text-sm font-medium text-primary-foreground hover:bg-primary/90 disabled:opacity-50"
          >
            {isPending ? t("saving") : t("saveRule")}
          </button>
        </div>
      </div>
    </div>
  );
}

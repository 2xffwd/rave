"use client";

import { useState } from "react";
import { Info, Loader2, Plus, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { useCreateFilter, useUpdateFilter } from "@/hooks/useFilters";
import { useMatchingCount, useStartBulkJob, type AnyMatchingSet } from "@/hooks/useBulkJobs";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import type { FilterRule, FilterCondition, FilterAction, CreateFilterRule } from "@/types/filter";
import { cn } from "@/lib/utils";
import { decodeImapUtf7 } from "@/lib/imapUtf7";
import { errorMessage } from "@/lib/apiErrors";
import { formatNumber } from "@/lib/i18n/format";
import {
  applyFolder,
  applySetFor,
  ruleSummaryName,
  earlierRuleTakes,
  rulesAbove,
  rulesBelowReaching,
  serverRulesFirst,
  senderConditions,
  senderDomain,
  sieveCapable,
  unusedLabel,
  type FilterSource,
} from "@/lib/filterFromSearch";
import { Chip } from "@/components/ui/Chip";
import { Dialog } from "@/components/ui/Dialog";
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
  subject_or_body: "subjectOrBody",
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
        {!sieveMode && <option value="subject_or_body">{t("fields.subjectOrBody")}</option>}
        <option value="has_attachment">{t("fields.hasAttachment")}</option>
        <option value="is_reply">{t("fields.isReply")}</option>
        <option value="size">{t("fields.size")}</option>
      </select>

      {/* Operator - string fields only */}
      {!isBoolean && !isNumeric && (
        <select
          value={condition.op}
          onChange={(e) => onChange({ ...condition, op: e.target.value as FilterCondition["op"] })}
          aria-label={t("comparison")}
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
          aria-label={t("comparison")}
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
            aria-label={t("sizeValue")}
            className="w-20 rounded-md border border-border bg-background px-2 py-1.5 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50"
          />
          <select
            value={sizeDisplay.unit}
            onChange={(e) => {
              const unit = e.target.value as SizeUnit;
              const bytes = displayToBytes(sizeDisplay.value, unit);
              onChange({ ...condition, value: bytes });
            }}
            aria-label={t("sizeUnit")}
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
        aria-label={t("actionType")}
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
          aria-label={t("actionFolder")}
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
          aria-label={t("actionTag")}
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
          aria-label={t("forwardTo")}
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

export type DialogMode = { type: "create"; source?: FilterSource } | { type: "edit"; rule: FilterRule };

export function FilterRuleDialog({
  mode,
  folders,
  tags,
  onClose,
  sieveMode,
  sievePush = false,
  rules = [],
}: {
  mode: DialogMode;
  folders: string[];
  tags: { id: string; name: string }[];
  onClose: () => void;
  sieveMode: boolean;
  /** Rave's own rules are handed to the mail server's Sieve too (see `sieveCapable`). */
  sievePush?: boolean;
  /** The rules there are, in order: one above that takes the same mail is warned about. */
  rules?: FilterRule[];
}) {
  const t = useTranslations("settings.filters");
  const tc = useTranslations("common");
  const createFilter = useCreateFilter();
  const updateFilter = useUpdateFilter();
  const startBulkJob = useStartBulkJob();

  const initial = mode.type === "edit" ? mode.rule : null;
  const source = mode.type === "create" ? mode.source : undefined;

  // A typed name (or the edited rule's) stays; a rule from a search or a
  // message is otherwise named after what it does, as that changes.
  const [typedName, setTypedName] = useState<string | null>(initial ? initial.name : null);
  const [enabled, setEnabled] = useState(initial?.enabled ?? true);
  const [matchMode, setMatchMode] = useState<"all" | "any">(initial?.match_mode ?? "all");
  const [stopChoice, setStopChoice] = useState<boolean | null>(initial ? initial.stop_processing : null);
  const [conditions, setConditions] = useState<FilterCondition[]>(
    initial?.conditions ?? (source?.conditions.length ? source.conditions : [{ field: "from", op: "contains", value: "" }]),
  );
  // From a message: the sender, or anyone at the sender's domain.
  const [byDomain, setByDomain] = useState(!!source?.byDomain);
  const chooseSender = (domain: boolean) => {
    if (!source?.sender) return;
    setByDomain(domain);
    setConditions((p) => [...senderConditions(source.sender!, domain), ...p.slice(1)]);
  };
  const [applyNow, setApplyNow] = useState(false);
  const [actions, setActions] = useState<FilterAction[]>(
    initial?.actions?.length
      ? initial.actions
      : source?.actions?.length
        ? source.actions
        : [{ action_type: "move", action_value: null }],
  );
  // "Stop processing more rules": until the user sets it, on for a rule from
  // a search or a message that files the mail away (a second rule must not
  // file it again), off otherwise.
  const stopProcessing = stopChoice ?? (!!source && actions.some((a) => a.action_type === "move" || a.action_type === "delete"));
  const autoName = source ? ruleSummaryName(conditions, actions, new Map(tags.map((tag) => [tag.id, tag.name]))) || source.name : "";
  const name = typedName ?? autoName;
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
    if (applyPending) return;
    if (!name.trim()) { toast.error(t("nameRequired")); return; }
    if (rawText !== null) {
      if (!rawText.trim()) { toast.error(t("sieveEmpty")); return; }
      const data = { name, raw: rawText, ...(initial?.version ? { version: initial.version } : {}) };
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

    const payload: CreateFilterRule = {
      name,
      enabled,
      match_mode: matchMode,
      stop_processing: stopProcessing,
      conditions,
      actions,
      // From a search or a message: before the other rules, so an earlier
      // rule that files into the inbox does not take its mail first.
      ...(source ? { first: true } : {}),
    };

    if (mode.type === "create") {
      const apply = applyNow && canApply && applySet ? { set: applySet, expected: applyCount ?? undefined } : null;
      createFilter.mutate(payload, {
        onSuccess: () => {
          toast.success(t("createdToast"));
          if (!apply) { onClose(); return; }
          // Its progress shows by the message list (BulkJobProgress).
          startBulkJob.mutate(
            { set: apply.set, action: "filter", actions, filterName: name, expected: apply.expected },
            {
              onError: (e) => toast.error(t("applyNowFailed", { reason: errorMessage(e) })),
              onSettled: onClose,
            },
          );
        },
        onError: (e) => toast.error(t("failed", { reason: e.message })),
      });
    } else {
      updateFilter.mutate({ id: mode.rule.id, data: { ...payload, ...(mode.rule.version ? { version: mode.rule.version } : {}) } }, {
        onSuccess: () => { toast.success(t("updatedToast")); onClose(); },
        onError: (e) => toast.error(t("failed", { reason: e.message })),
      });
    }
  };

  const isPending = createFilter.isPending || updateFilter.isPending || startBulkJob.isPending;

  // "Also apply to the N messages that match now": counted once typing stops.
  const wanted = source && rawText === null ? applySetFor(source, conditions, matchMode) : null;
  const setKey = useDebouncedValue(wanted ? JSON.stringify(wanted) : "", 400);
  // A new object each render is fine: the count is keyed by its JSON.
  const applySet = setKey ? (JSON.parse(setKey) as AnyMatchingSet) : null;
  const settled = setKey === (wanted ? JSON.stringify(wanted) : "");
  const { data: matching, isFetching: counting } = useMatchingCount(applySet, !!applySet);
  // Forwarding is for new mail: old mail is not sent on.
  const actsOnOldMail = actions.some((a) => a.action_type !== "forward");
  const applyCount = settled && applySet && matching ? matching.count : null;
  const canApply = applyCount !== null && applyCount > 0 && actsOnOldMail;
  const above = rulesAbove(rules, { editing: initial?.id, first: !!source, sieveMode });
  const takenAbove = rawText === null ? earlierRuleTakes(above, conditions, matchMode) : null;
  const runsInRaveOnly = !sieveMode && sievePush && rawText === null && !sieveCapable(conditions, actions);
  // ManageSieve push: the server's rules file the mail at delivery, before a rule only Rave runs.
  const takenOnServer = runsInRaveOnly
    ? earlierRuleTakes(serverRulesFirst(rules, { editing: initial?.id, conditions, actions }), conditions, matchMode)
    : null;
  const takenOnServerMoves = takenOnServer?.kind === "moves" ? takenOnServer : null;
  // Stop processing: the rules below that forward or answer (vacation) no longer see this mail.
  const below = stopProcessing && rawText === null ? rulesBelowReaching(rules, { editing: initial?.id, first: !!source, sieveMode }) : [];
  // "Also apply" ticked while the count is still coming: wait for it rather than skip it.
  const applyPending = applyNow && !!wanted && actsOnOldMail && (!settled || counting);

  return (
    <Dialog
      onClose={onClose}
      title={mode.type === "edit" ? t("editRuleTitle") : source ? t("fromSearch.title") : t("newRuleTitle")}
      size="lg"
      mobile="full"
      // A stray click beside the form does not throw the rule away; Escape, × and Cancel close it.
      dismissOnOutside={false}
      // Nothing focused at first: on a phone a field would bring up the keyboard over the form.
      initialFocus={false}
      testId="filter-rule-dialog"
      bodyClassName="space-y-5"
      footer={
        <>
          <button type="button" onClick={onClose} className="rounded-md px-4 py-2 text-sm text-muted-foreground hover:text-foreground">
            {tc("cancel")}
          </button>
          <button
            type="button" onClick={handleSave} disabled={isPending || applyPending}
            className="rounded-md bg-primary px-4 py-2 text-sm font-medium text-primary-foreground hover:bg-primary/90 disabled:opacity-50"
          >
            {isPending ? t("saving") : t("saveRule")}
          </button>
        </>
      }
    >
      {/* Name */}
      <div>
        <label className="block text-sm font-medium mb-1" htmlFor="rule-name">{tc("name")}</label>
        <input
          id="rule-name"
          type="text"
          value={name}
          onChange={(e) => setTypedName(e.target.value)}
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
      {/* From a message: the sender or the sender's domain */}
      {source?.sender && senderDomain(source.sender) && (
        <fieldset className="space-y-1">
          <legend className="mb-1 text-sm font-medium">{t("fromSearch.messagesFrom")}</legend>
          <label className="flex items-center gap-2 text-sm cursor-pointer">
            <input type="radio" name="filter-sender" checked={!byDomain} onChange={() => chooseSender(false)} />
            {t("fromSearch.thisSender", { address: source.sender })}
          </label>
          <label className="flex items-center gap-2 text-sm cursor-pointer">
            <input type="radio" name="filter-sender" checked={byDomain} onChange={() => chooseSender(true)} />
            {t("fromSearch.anyoneAt", { domain: senderDomain(source.sender) })}
          </label>
        </fieldset>
      )}

      {/* From a search: what the filter leaves out */}
      {source?.unused && source.unused.length > 0 && (
        <div data-testid="filter-unused">
          <p className="mb-1 text-xs text-muted-foreground">{t("fromSearch.notUsed")}</p>
          <div className="flex flex-wrap gap-1">
            {source.unused.map((f, i) => (
              <Chip key={`${f.raw}-${i}`} variant="muted">{unusedLabel(f)}</Chip>
            ))}
          </div>
        </div>
      )}

      {/* Conditions */}
      <div>
        <div className="flex items-center justify-between mb-2">
          <div className="flex items-center gap-2">
            <span className="text-sm font-medium">{t("conditions")}</span>
            <div className="flex items-center rounded-md border border-border overflow-hidden text-xs">
              <button
                type="button"
                onClick={() => setMatchMode("all")}
                aria-pressed={matchMode === "all"}
                className={cn(
                  "px-2 py-1 transition-colors",
                  matchMode === "all" ? "bg-primary text-primary-foreground" : "text-muted-foreground hover:text-foreground",
                )}
              >{t("matchAll")}</button>
              <button
                type="button"
                onClick={() => setMatchMode("any")}
                aria-pressed={matchMode === "any"}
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

      {source?.query && conditions.some((c) => c.field === "subject_or_body") && (
        <p className="text-xs text-muted-foreground">{t("fromSearch.bodyHint")}</p>
      )}
      {takenAbove && (
        <p role="alert" className="flex gap-2 rounded-md bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-400">
          <Info className="mt-0.5 size-3.5 shrink-0" />
          <span>
            {takenAbove.kind === "moves"
              ? t("earlierMoves", { name: takenAbove.rule.name })
              : t("earlierStops", { name: takenAbove.rule.name })}
          </span>
        </p>
      )}
      {takenOnServerMoves && (
        <p role="alert" className="flex gap-2 rounded-md bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-400">
          <Info className="mt-0.5 size-3.5 shrink-0" />
          <span>{t("serverMoves", { name: takenOnServerMoves.rule.name })}</span>
        </p>
      )}
      {runsInRaveOnly && (
        <p role="note" className="flex gap-2 rounded-md bg-muted px-3 py-2 text-xs text-muted-foreground">
          <Info className="mt-0.5 size-3.5 shrink-0" />
          <span>{t("runsInRave")}</span>
        </p>
      )}
      </>)}

      {/* Also apply to the messages that match now (a bulk job) */}
      {source && rawText === null && (
        <div className="space-y-1">
          <label className={cn("flex items-center gap-2 text-sm", canApply ? "cursor-pointer" : "text-muted-foreground")}>
            <input
              type="checkbox"
              checked={applyNow && canApply}
              disabled={!canApply}
              onChange={(e) => setApplyNow(e.target.checked)}
              className="rounded border-border"
            />
            {applyCount === null
              ? t("applyNowAny")
              : matching?.capped
                ? t("applyNowFirst", { count: applyCount, shown: formatNumber(applyCount) })
                : t("applyNow", { count: applyCount, shown: formatNumber(applyCount) })}
            {(counting || !settled) && wanted && <Loader2 className="size-3.5 animate-spin text-muted-foreground" />}
          </label>
          {/* Only what the filter would have seen on arrival: the inbox (and the search's folder), never the user's own mail. */}
          <p className="text-xs text-muted-foreground" data-testid="apply-scope">
            {applyFolder(source) ? t("applyNowScopeFolder", { folder: decodeImapUtf7(applyFolder(source)!) }) : t("applyNowScope")}
          </p>
          {!actsOnOldMail && <p className="text-xs text-muted-foreground">{t("applyNowForwardOnly")}</p>}
          {actsOnOldMail && actions.some((a) => a.action_type === "forward") && (
            <p className="text-xs text-muted-foreground">{t("applyNowNoForward")}</p>
          )}
        </div>
      )}

      {/* Options */}
      <div className="space-y-2">
        <label className="flex items-center gap-2 text-sm cursor-pointer">
          <input type="checkbox" checked={enabled} onChange={(e) => setEnabled(e.target.checked)} className="rounded border-border" />
          {t("enabled")}
        </label>
        <label className="flex items-center gap-2 text-sm cursor-pointer">
          <input type="checkbox" checked={stopProcessing} onChange={(e) => setStopChoice(e.target.checked)} className="rounded border-border" />
          <span>
            {t("stopProcessing")}
            <span className="ml-1 text-xs text-muted-foreground">{t("stopProcessingHint")}</span>
          </span>
        </label>
        {below.length > 0 && (
          <p className="text-xs text-amber-700 dark:text-amber-400" data-testid="stop-hides">
            {t("stopHidesBelow", { name: below[0].name })}
          </p>
        )}
      </div>
    </Dialog>
  );
}

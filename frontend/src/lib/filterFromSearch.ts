/**
 * "Create filter" from a mail search or a message (#88): the search's
 * operators as filter conditions, the ones a filter has no use for, and
 * where the rule will run.
 */
import type { FilterAction, FilterCondition, FilterRule } from "@/types/filter";
import type { AnyMatchingSet } from "@/hooks/useBulkJobs";
import { getFilterLabel, normalizeSearchQuery, parseSearchQuery, type ParsedFilter } from "@/lib/search-parser";
import { decodeImapUtf7 } from "@/lib/imapUtf7";
import { translate } from "@/lib/i18n";

/**
 * A new rule made from a search or a message ("Create filter", #88): the
 * dialog starts with its conditions and offers to run the rule over the
 * mail that matches now.
 */
export interface FilterSource {
  /** The rule's name to start with. */
  name: string;
  conditions: FilterCondition[];
  /** The search's operators the filter does not use (folders, dates, ...). */
  unused?: ParsedFilter[];
  /** From a message: its sender's address, offered as itself or its domain. */
  sender?: string;
  /** With `sender`: start with anyone at its domain. */
  byDomain?: boolean;
  /** The actions to start with (a suggestion's move or tag, #89); else "Move to". */
  actions?: FilterAction[];
  /**
   * The search, when the rule came from one: "Also apply to the N that match
   * now" takes its results while the conditions are still the search's.
   */
  query?: string;
}

export interface FilterFromSearch {
  /** The conditions (all must match). */
  conditions: FilterCondition[];
  /** Operators with no filter equivalent, as their raw tokens (`in:Sent`). */
  unused: ParsedFilter[];
}

/** Conditions on the message text: only Rave's own filters can check them. */
export const TEXT_FIELDS: ReadonlySet<string> = new Set(["body", "subject_or_body"]);

/** Header operators: `from:x` is "From contains x", `-from:x` "does not contain". */
const HEADER_FIELDS: Record<string, FilterCondition["field"]> = { from: "from", to: "to", cc: "cc", subject: "subject" };

/**
 * Split free text into words, keeping a quoted phrase as one ("monthly
 * report" stays together). Each becomes its own condition, as a search
 * wants every word.
 */
function words(text: string): string[] {
  const out: string[] = [];
  const re = /"([^"]*)"?|(\S+)/g;
  let m: RegExpExecArray | null;
  while ((m = re.exec(text)) !== null) {
    const word = (m[1] ?? m[2] ?? "").trim();
    // A lone "-word" (not an operator) would mean "without": listed as not used.
    if (word && !(m[2] && word.startsWith("-"))) out.push(word);
  }
  return out;
}

/**
 * The filter a search stands for. Header operators become "contains" (or,
 * negated, "does not contain") conditions, `has:attachment` the attachment
 * check, and the free text one "subject or body contains" per word (as a
 * search's free text looks at both). Folders, dates, read state, tags, attachment
 * names and invitations have no filter equivalent: they come back in
 * `unused`, as do the free text's "-words".
 */
export function searchToFilter(query: string): FilterFromSearch {
  const parsed = parseSearchQuery(normalizeSearchQuery(query));
  const conditions: FilterCondition[] = [];
  const unused: ParsedFilter[] = [];
  for (const f of parsed.filters) {
    const field = HEADER_FIELDS[f.operator];
    if (field) {
      conditions.push({ field, op: f.negated ? "not_contains" : "contains", value: f.value });
    } else if (f.operator === "has" && f.value.toLowerCase() === "attachment" && !f.negated) {
      conditions.push({ field: "has_attachment", op: "contains", value: "" });
    } else {
      unused.push(f);
    }
  }
  for (const word of words(parsed.text)) {
    conditions.push({ field: "subject_or_body", op: "contains", value: word });
  }
  for (const raw of parsed.text.match(/(^|\s)-\S+/g) ?? []) {
    const token = raw.trim();
    unused.push({ operator: "text", value: token, raw: token });
  }
  return { conditions, unused };
}

/** An unused operator as the search bar's chips show it. */
export function unusedLabel(f: ParsedFilter): string {
  return f.operator === "text" ? f.raw : getFilterLabel(f);
}

/** The address in a From value (`Alice <alice@example.com>` → `alice@example.com`). */
export function senderAddress(from: string): string {
  const m = /<([^>]+)>/.exec(from);
  return (m ? m[1] : from).trim().toLowerCase();
}

/** The domain of an address, or "" when it has none. */
export function senderDomain(address: string): string {
  const at = address.lastIndexOf("@");
  return at >= 0 ? address.slice(at + 1) : "";
}

/** "Filter messages like this": the sender, or anyone at the sender's domain. */
export function senderConditions(address: string, byDomain: boolean): FilterCondition[] {
  const domain = senderDomain(address);
  return byDomain && domain
    ? [{ field: "from", op: "domain_equals", value: domain }]
    : [{ field: "from", op: "contains", value: address }];
}

/** A name for a new rule: the search as typed, or the sender (shortened). */
export function suggestedName(source: string): string {
  const s = normalizeSearchQuery(source);
  return s.length > 60 ? `${s.slice(0, 59)}…` : s;
}

/**
 * Whether the rule can be handed to the mail server's Sieve (mirrors the
 * server's `is_sieve_capable`): it has conditions, none on the body (or
 * subject or body) or by a
 * regular expression, and it does not tag. Other rules run only in Rave,
 * while it is connected to the account.
 */
export function sieveCapable(conditions: FilterCondition[], actions: FilterAction[]): boolean {
  return (
    conditions.length > 0 &&
    conditions.every((c) => !TEXT_FIELDS.has(c.field) && c.op !== "matches_regex") &&
    actions.every((a) => a.action_type !== "tag")
  );
}

/** Same conditions, in the same order. */
export function sameConditions(a: FilterCondition[], b: FilterCondition[]): boolean {
  return a.length === b.length && a.every((c, i) => c.field === b[i].field && c.op === b[i].op && c.value === b[i].value);
}

/** Every condition that needs a value has one. */
export function conditionsComplete(conditions: FilterCondition[]): boolean {
  return (
    conditions.length > 0 &&
    conditions.every((c) => c.field === "has_attachment" || c.field === "is_reply" || c.value.trim() !== "")
  );
}

/** The search operators that only narrow which messages there are (folders, dates, ...), as a query. */
export function scopeQuery(unused: ParsedFilter[]): string {
  return unused.filter((f) => f.operator !== "text").map((f) => f.raw).join(" ");
}

/** The dialog's start for a search. */
export function sourceFromSearch(query: string): FilterSource {
  const { conditions, unused } = searchToFilter(query);
  return { name: suggestedName(query), conditions, unused, query: normalizeSearchQuery(query) };
}

/**
 * For filters kept in the server's Sieve script (`source` "sieve"), which
 * cannot look at the body: the free text is listed as not used instead.
 * The search's results are then no longer what the rule matches, so the
 * messages that match now are found by the conditions (`query` dropped).
 */
export function withoutBodyConditions(source: FilterSource): FilterSource {
  const body = source.conditions.filter((c) => TEXT_FIELDS.has(c.field));
  if (body.length === 0) return source;
  const text: ParsedFilter[] = body.map((c) => {
    const raw = /\s/.test(c.value) ? `"${c.value}"` : c.value;
    return { operator: "text", value: c.value, raw };
  });
  return {
    ...source,
    conditions: source.conditions.filter((c) => !TEXT_FIELDS.has(c.field)),
    unused: [...(source.unused ?? []), ...text],
    query: undefined,
  };
}

/** The dialog's start for "Filter messages like this": the message's sender. */
export function sourceFromSender(from: string): FilterSource {
  const address = senderAddress(from);
  return { name: address, conditions: senderConditions(address, false), sender: address };
}

/**
 * The messages "Also apply to the N that match now" takes: the search itself
 * while the conditions are the ones it gave, otherwise the messages the
 * conditions match (within the search's folders and dates, if any). Either
 * way only what the filter would have seen on arrival (`asFilter`): mail in
 * the inbox, or in the folder the search names with `in:`, and none from the
 * user's own addresses (the server decides).
 */
export function applySetFor(source: FilterSource, conditions: FilterCondition[], matchMode: "all" | "any"): AnyMatchingSet | null {
  if (!conditionsComplete(conditions)) return null;
  if (source.query && matchMode === "all" && sameConditions(conditions, source.conditions)) {
    return { asFilter: true, query: normalizeSearchQuery(source.query) };
  }
  const scope = scopeQuery(source.unused ?? []);
  return { asFilter: true, ...(scope ? { query: scope } : {}), rule: { conditions, match_mode: matchMode } };
}

/** The folder the search names with `in:` (or `folder:`), which "Also apply" takes besides the inbox. */
export function applyFolder(source: FilterSource): string | null {
  const f = (source.unused ?? []).find((u) => (u.operator === "in" || u.operator === "folder") && !u.negated);
  return f ? f.value.replace(/^"|"$/g, "") : null;
}

/**
 * The dialog's start for a filter suggestion (#89): the sender or its domain,
 * and the move or tag the user kept doing.
 */
export function sourceFromSuggestion(s: {
  key: string;
  by_domain: boolean;
  sender: string;
  kind: "folder" | "tag";
  target: string;
}): FilterSource {
  const address = senderAddress(s.sender);
  const byDomain = s.by_domain && senderDomain(address) !== "";
  return {
    name: byDomain ? senderDomain(address) : address,
    conditions: senderConditions(address, byDomain),
    sender: address,
    byDomain,
    actions: [{ action_type: s.kind === "tag" ? "tag" : "move", action_value: s.target }],
  };
}

/** The rule Rave keeps first in a server-side Sieve script ("Mark as junk" senders). */
export const JUNK_SENDERS_RULE = "Spam senders";

/**
 * The rules that run before the one in the editor: those above it when it
 * is edited; before a new rule from a search or a message (which goes
 * first) only the junk senders' rule kept on top of a Sieve script; before
 * a new rule from Settings (which goes last) all of them.
 */
export function rulesAbove(rules: FilterRule[], where: { editing?: string; first: boolean; sieveMode: boolean }): FilterRule[] {
  if (where.editing !== undefined) {
    const i = rules.findIndex((r) => r.id === where.editing);
    return i < 0 ? [] : rules.slice(0, i);
  }
  if (where.first) return where.sieveMode && rules[0]?.name === JUNK_SENDERS_RULE ? [rules[0]] : [];
  return rules;
}

/**
 * With Rave's rules handed to the mail server's Sieve (ManageSieve push), the
 * server runs every rule it can hold when mail arrives, before Rave sees the
 * mail: for a rule only Rave can run (`sieveCapable` false) all of those come
 * first, wherever they are listed. Its own place in the list only orders it
 * among the other Rave-only rules. None for a rule the server runs too.
 */
export function serverRulesFirst(
  rules: FilterRule[],
  rule: { editing?: string; conditions: FilterCondition[]; actions: FilterAction[] },
): FilterRule[] {
  if (sieveCapable(rule.conditions, rule.actions)) return [];
  return rules.filter((r) => r.id !== rule.editing && r.raw === undefined && r.enabled && sieveCapable(r.conditions, r.actions));
}

/**
 * The rules after the one in the editor that send mail on or answer it
 * (forward, or Sieve text with `redirect` or `vacation`): with "Stop
 * processing further rules" they no longer see the mail this rule takes.
 */
export function rulesBelowReaching(rules: FilterRule[], where: { editing?: string; first: boolean; sieveMode: boolean }): FilterRule[] {
  let below: FilterRule[];
  if (where.editing !== undefined) {
    const i = rules.findIndex((r) => r.id === where.editing);
    below = i < 0 ? [] : rules.slice(i + 1);
  } else if (where.first) {
    const above = rulesAbove(rules, where);
    below = rules.filter((r) => !above.includes(r));
  } else {
    below = [];
  }
  return below.filter(
    (r) => r.enabled && (r.actions.some((a) => a.action_type === "forward") || (r.raw !== undefined && /\b(redirect|vacation)\b/i.test(r.raw))),
  );
}

/** Whether condition `c` holds for every message the condition `n` holds for. */
function implies(n: FilterCondition, c: FilterCondition): boolean {
  if (n.field !== c.field) return false;
  const nv = n.value.trim().toLowerCase();
  const cv = c.value.trim().toLowerCase();
  if (n.op === c.op && nv === cv) return true;
  // "from contains alice@example.com" lies within "from's domain is example.com".
  if (c.op === "domain_equals" && (n.op === "contains" || n.op === "equals") && nv.includes("@")) {
    return senderDomain(nv) === cv;
  }
  return false;
}

/**
 * The first rule above that already takes every message the new conditions
 * match: it moves or deletes them ("moves"), or stops further rules
 * ("stops"). Only certain cases count (its conditions are among the new
 * rule's, or it has none), so the warning is never wrong; rules kept as
 * Sieve text and disabled ones are left out.
 */
export function earlierRuleTakes(
  above: FilterRule[],
  conditions: FilterCondition[],
  matchMode: "all" | "any",
): { rule: FilterRule; kind: "moves" | "stops" } | null {
  if (!conditionsComplete(conditions)) return null;
  const covered = (c: FilterCondition) => matchMode === "all" && conditions.some((n) => implies(n, c));
  for (const rule of above) {
    if (!rule.enabled || rule.raw !== undefined) continue;
    const moves = rule.actions.some((a) => a.action_type === "move" || a.action_type === "delete");
    if (!moves && !rule.stop_processing) continue;
    const takes =
      rule.conditions.length === 0 ||
      (rule.match_mode === "any" ? rule.conditions.some(covered) : rule.conditions.every(covered));
    if (takes) return { rule, kind: moves ? "moves" : "stops" };
  }
  return null;
}

/** Longest name made up for a rule. */
const MAX_AUTO_NAME = 80;

/**
 * A readable name for a rule from its conditions and actions, in the
 * language shown: "From news@example.com → News", "From @example.com → tag
 * Receipts". Conditions it has no words for are left out; "" when none is left.
 */
export function ruleSummaryName(
  conditions: FilterCondition[],
  actions: FilterAction[],
  tagNames: ReadonlyMap<string, string> = new Map(),
): string {
  const t = translate("settings.filters.autoName");
  const parts = conditions.flatMap((c) => {
    const value = c.value.trim();
    let part: string | null = null;
    if (c.field === "has_attachment") part = t("attachment");
    else if (!value) part = null;
    else if (c.field === "from" && (c.op === "domain_equals" || c.op === "domain_contains")) part = t("fromDomain", { value });
    else if (c.field === "from" || c.field === "to" || c.field === "cc") part = t(c.field, { value });
    else if (c.field === "subject") part = t("subject", { value });
    else if (c.field === "body" || c.field === "subject_or_body") part = t("text", { value });
    if (part && (c.op === "not_contains" || c.op === "not_equals")) part = t("not", { condition: part });
    return part ? [part] : [];
  });
  const did = actions.flatMap((a) => {
    const value = a.action_value?.trim() ?? "";
    switch (a.action_type) {
      case "move": return value ? [decodeImapUtf7(value)] : [];
      case "tag": return value ? [t("tag", { name: tagNames.get(value) ?? value })] : [];
      case "mark_read": return [t("markRead")];
      case "mark_starred": return [t("star")];
      case "delete": return [t("delete")];
      case "forward": return value ? [t("forward", { address: value })] : [];
      default: return [];
    }
  });
  if (parts.length === 0) return "";
  const name = did.length > 0 ? `${parts.join(", ")} → ${did.join(", ")}` : parts.join(", ");
  return name.length > MAX_AUTO_NAME ? `${name.slice(0, MAX_AUTO_NAME - 1)}…` : name;
}

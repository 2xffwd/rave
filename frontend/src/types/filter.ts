/** A single condition in a filter rule. */
export type FilterCondition = {
  /**
   * Message field to match against.
   * Boolean fields (has_attachment, is_reply): op/value ignored.
   * Size field: uses greater_than / less_than ops with byte value.
   */
  field: "from" | "to" | "cc" | "subject" | "body" | "subject_or_body" | "has_attachment" | "is_reply" | "size";
  /**
   * Comparison operator.
   * String fields: contains | not_contains | equals | not_equals | starts_with | ends_with | matches_regex
   * Size field: greater_than | less_than
   * Boolean fields: ignored
   */
  op: "contains" | "not_contains" | "equals" | "not_equals" | "starts_with" | "ends_with" | "matches_regex" | "greater_than" | "less_than" | "domain_contains" | "domain_equals";
  /** Value to match. Empty for boolean fields. Bytes for size field. */
  value: string;
};

/** A single action to take when a rule matches. */
export type FilterAction = {
  /** Action type. */
  action_type: "move" | "mark_read" | "mark_starred" | "delete" | "tag" | "forward";
  /**
   * - move: target folder name
   * - tag: tag id
   * - forward: destination email address
   * - mark_read / mark_starred / delete: null
   */
  action_value: string | null;
};

/** A complete filter rule as returned by the API. */
export type FilterRule = {
  id: string;
  name: string;
  enabled: boolean;
  /** Lower priority runs first. */
  priority: number;
  conditions: FilterCondition[];
  /** "all" = AND (every condition must match), "any" = OR (at least one must match). */
  match_mode: "all" | "any";
  /** Actions executed in order when the rule matches. */
  actions: FilterAction[];
  /** When true, no further rules are evaluated after this one matches. */
  stop_processing: boolean;
  created_at: string;
  updated_at: string;
  /**
   * Server-side Sieve mode: the rule's Sieve text when the editor cannot represent it.
   * Such a rule is edited as text; conditions/actions are empty.
   */
  raw?: string;
  /** Made by an AI agent (MCP `filters.write`): agents may change or delete only these. */
  agent?: boolean;
  /**
   * Server-side Sieve mode: what the rule is now (its ids are its places in
   * the script). Sent back with a change or delete, which the server refuses
   * (`FILTER_CHANGED`) when the script has changed under it.
   */
  version?: string;
};

/** Body for POST /api/filters. */
export type CreateFilterRule = {
  name: string;
  enabled?: boolean;
  priority?: number;
  conditions: FilterCondition[];
  match_mode?: "all" | "any";
  actions: FilterAction[];
  stop_processing?: boolean;
  /** Server-side Sieve mode: store this Sieve text as the rule instead. */
  raw?: string;
  /**
   * Run it before every other rule (made from a search or a message): first
   * in the list, or at the top of the Sieve script after the junk senders.
   * Otherwise it goes last.
   */
  first?: boolean;
};

/** Body for PUT /api/filters/{id}. All fields optional. */
export type UpdateFilterRule = {
  name?: string;
  enabled?: boolean;
  priority?: number;
  conditions?: FilterCondition[];
  match_mode?: "all" | "any";
  actions?: FilterAction[];
  stop_processing?: boolean;
  /** Server-side Sieve mode: replace the rule with this Sieve text. */
  raw?: string;
  /** Server-side Sieve mode: the rule's `version` as listed (see `FilterRule.version`). */
  version?: string;
};

/** Body for PUT /api/filters/reorder. */
export type ReorderFiltersBody = {
  /** Filter rule IDs in the desired order. */
  ids: string[];
};

/** Response shape for GET /api/filters and PUT /api/filters/reorder. */
export type FiltersResponse = {
  rules: FilterRule[];
  /** "sieve": the rules are a Sieve script on the mail server (SIEVE_SCRIPT). */
  source?: "sieve" | "local";
  /**
   * Rave's own rules ("local") are handed to the mail server's Sieve too:
   * those Sieve can hold run there, the others only in Rave while it is
   * connected to the account.
   */
  sieve_push?: boolean;
};

/** Response shape for POST /api/filters/apply. */
export type ApplyFiltersResponse = {
  applied: number;
  errors: string[];
};

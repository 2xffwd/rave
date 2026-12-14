/**
 * Client-side search query parser for display purposes.
 * Mirrors the backend parser so we can show filter chips in the UI.
 */
import { translate } from "@/lib/i18n";

export interface ParsedFilter {
  /** The operator key, e.g. "from", "to", "cc", "subject", "in", "after", "before", "date", "has", "tag" */
  operator: string;
  /** The value, e.g. "alice@example.com" */
  value: string;
  /** The raw token from the query string (used for removal) */
  raw: string;
  /** Whether this filter is negated (prefixed with `-`, e.g. `-from:newsletter@`) */
  negated?: boolean;
}

export interface ParsedSearchQuery {
  /** Remaining free-text after extracting operators */
  text: string;
  /** Extracted filter tokens */
  filters: ParsedFilter[];
}

const KNOWN_OPERATORS = new Set([
  "from",
  "to",
  "cc",
  "subject",
  "in",
  "folder",
  "date",
  "after",
  "before",
  "has",
  "filename",
  "is",
  "tag",
]);

/**
 * Tokenize a query string, respecting quoted values attached to operators.
 * E.g. `from:"John Doe" hello` => [{token: 'from:John Doe', raw: 'from:"John Doe"'}, ...]
 */
function tokenize(input: string): Array<{ token: string; raw: string }> {
  const results: Array<{ token: string; raw: string }> = [];
  let i = 0;

  while (i < input.length) {
    // Skip whitespace
    if (input[i] === " " || input[i] === "\t") {
      i++;
      continue;
    }

    let token = "";
    let raw = "";
    // Read non-whitespace characters
    while (i < input.length && input[i] !== " " && input[i] !== "\t") {
      if (input[i] === '"') {
        raw += '"';
        i++; // skip opening quote
        while (i < input.length && input[i] !== '"') {
          token += input[i];
          raw += input[i];
          i++;
        }
        if (i < input.length) {
          raw += '"';
          i++; // skip closing quote
        }
      } else {
        token += input[i];
        raw += input[i];
        i++;
      }
    }

    if (token) {
      results.push({ token, raw });
    }
  }

  return results;
}

/**
 * Normalize a search query by trimming whitespace and collapsing multiple spaces.
 */
export function normalizeSearchQuery(query: string): string {
  return query.replace(/\s+/g, " ").trim();
}

/**
 * Check if a search query is valid for commitment (length >= 2 after normalization).
 */
export function isValidCommittedSearch(query: string): boolean {
  return normalizeSearchQuery(query).length >= 2;
}

/**
 * Parse a search query string, extracting known operators into filters
 * and leaving the rest as free text.
 */
export function parseSearchQuery(input: string, operators: ReadonlySet<string> = KNOWN_OPERATORS): ParsedSearchQuery {
  const tokens = tokenize(input);
  const filters: ParsedFilter[] = [];
  const textParts: string[] = [];

  for (const { token, raw } of tokens) {
    const negated = token.startsWith("-");
    const bare = negated ? token.slice(1) : token;
    const colonIdx = bare.indexOf(":");
    if (colonIdx > 0) {
      const op = bare.slice(0, colonIdx).toLowerCase();
      const val = bare.slice(colonIdx + 1);
      if (operators.has(op) && val.length > 0) {
        filters.push({ operator: op, value: val, raw, negated });
        continue;
      }
    }
    textParts.push(raw);
  }

  return {
    text: textParts.join(" "),
    filters,
  };
}

/**
 * Remove a specific filter from a query string by its raw token.
 */
export function removeFilterFromQuery(
  query: string,
  filterRaw: string,
): string {
  // Replace the raw token and clean up extra whitespace
  const result = query.replace(filterRaw, "").replace(/\s+/g, " ").trim();
  return result;
}

/**
 * Get a human-readable label for a filter, in the language shown. The
 * operator names stay as typed (they are syntax); "not" and the is: states
 * are translated.
 */
export function getFilterLabel(filter: ParsedFilter): string {
  const t = translate("search");
  const label = filter.operator === "is" ? t("isValue", { value: filter.value }) : plainFilterLabel(filter);
  return filter.negated && filter.operator !== "date" && filter.operator !== "after" && filter.operator !== "before"
    ? t("notFilter", { label })
    : label;
}

function plainFilterLabel(filter: ParsedFilter): string {
  switch (filter.operator) {
    case "from":
      return `from: ${filter.value}`;
    case "to":
      return `to: ${filter.value}`;
    case "cc":
      return `cc: ${filter.value}`;
    case "subject":
      return `subject: ${filter.value}`;
    case "in":
    case "folder":
      return `folder: ${filter.value}`;
    case "date":
      return `date: ${filter.value}`;
    case "after":
      return `after: ${filter.value}`;
    case "before":
      return `before: ${filter.value}`;
    case "has":
      return `has: ${filter.value}`;
    case "tag":
      return `tag: ${filter.value}`;
    case "filename":
      return `filename: ${filter.value}`;
    default:
      return `${filter.operator}: ${filter.value}`;
  }
}

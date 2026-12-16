/*
 * Files (issue #79): the place open in the Files view, as useUiStore keeps
 * it (and the URL shows it): null for the top of My files, a folder's id,
 * "recent", "trash", "mail" (mail attachments), "chat" (chat files), "immich",
 * "shared" (shared with me), "sharing" (shared by me) or "search:<query>".
 */

import { parseSearchQuery, type ParsedSearchQuery } from "@/lib/search-parser";

export type FilesPlace =
  | { kind: "folder"; id: number | null }
  | { kind: "recent" }
  | { kind: "trash" }
  | { kind: "mail" }
  | { kind: "chat" }
  | { kind: "immich" }
  | { kind: "shared" }
  | { kind: "sharing" }
  | { kind: "search"; query: string };

export function parsePlace(raw: string | null): FilesPlace {
  if (!raw) return { kind: "folder", id: null };
  if (raw === "recent" || raw === "trash" || raw === "mail" || raw === "chat" || raw === "immich" || raw === "shared" || raw === "sharing") return { kind: raw };
  if (raw.startsWith("search:")) return { kind: "search", query: raw.slice(7) };
  const id = Number(raw);
  return Number.isInteger(id) && id > 0 ? { kind: "folder", id } : { kind: "folder", id: null };
}

export function placeKey(place: FilesPlace): string | null {
  switch (place.kind) {
    case "folder":
      return place.id === null ? null : String(place.id);
    case "search":
      return `search:${place.query}`;
    default:
      return place.kind;
  }
}

/** The operators of the Files search (backend files/query.rs). */
export const FILES_OPERATORS: ReadonlySet<string> = new Set([
  "tag",
  "label",
  "type",
  "name",
  "content",
  "in",
  "folder",
  "from",
  "larger",
  "smaller",
  "before",
  "after",
]);

/** The operators are syntax (always English); their descriptions are files.search.tip.<desc>. */
export const FILES_SEARCH_TIPS = [
  { operator: "tag:", example: 'tag:receipts  or  -tag:work', desc: "tag" },
  { operator: "type:", example: "type:docs|sheets|slides|pdf|images|other", desc: "type" },
  { operator: "name:", example: "name:budget", desc: "name" },
  { operator: "content:", example: "content:invoice", desc: "content" },
  { operator: "in:", example: "in:Projects/Specs  or  in:trash", desc: "in" },
  { operator: "larger: / smaller:", example: "larger:10M  smaller:500k", desc: "size" },
  { operator: "after: / before:", example: "after:2026-12-01  before:last-week", desc: "date" },
] as const;

export function parseFilesQuery(q: string): ParsedSearchQuery {
  return parseSearchQuery(q, FILES_OPERATORS);
}

/** The `file_type`s a search's `type:` takes, in the order the filters show them. */
export const FILE_TYPES = ["docs", "sheets", "slides", "pdf", "images", "other"] as const;

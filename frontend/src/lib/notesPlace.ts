/**
 * Where the Notes view is (useUiStore's `notesPlace`, mirrored in the URL as
 * #/notes/...): a note, the trash or a search. No imports, so the URL code
 * can use it without loading Notes.
 */

/** A note's id (12 letters and digits; imports keep Trilium's, which may be longer). */
export const NOTE_ID = /^[A-Za-z0-9_]{1,64}$/;

/** What the Notes view shows: a note, the trash, a search; null: nothing chosen yet. */
export type NotesPlace = { kind: "note"; id: string } | { kind: "trash" } | { kind: "search"; query: string } | { kind: "home" };

/** The store's `notesPlace` (a note id, "trash", "search:<q>") read. */
export function parseNotesPlace(place: string | null): NotesPlace {
  if (!place) return { kind: "home" };
  if (place === "trash") return { kind: "trash" };
  if (place.startsWith("search:")) return { kind: "search", query: place.slice(7) };
  return NOTE_ID.test(place) ? { kind: "note", id: place } : { kind: "home" };
}

/** A place for the URL (#/notes/...), or null when the hash holds none of ours. */
export function notesPlaceFromPath(segment: string | undefined, query: string | null): string | null {
  if (segment === "search") return query ? `search:${query}` : null;
  if (segment === "trash") return "trash";
  return segment !== undefined && NOTE_ID.test(segment) ? segment : null;
}

/**
 * The navigable part of the UI state, mirrored in the URL hash so a reload keeps the
 * open folder, message, search or settings tab, and the browser's Back/Forward work.
 *
 *   #/mail/<folder>[/<uid>][?year=<year>][&source=<account id|direct>][&filter=unread,flagged,attachments][&q=<search>]
 *   #/tag/<tagId>[/<uid>][?q=<search>]
 *   #/settings/<tab>
 *   #/contacts[/<contactId>]
 *   #/calendar
 *   #/tasks[/<listId>[/<taskId>]]
 *   #/chat[/<roomId>[/<eventId>]]   (the event is shown once, not kept in the URL)
 *   #/files[/<folderId>|/recent|/trash|/mail|/search?q=<query>]
 *   #/notes[/<noteId>|/trash|/search?q=<query>]
 *
 * Folder names are the raw IMAP names, URI-encoded (a "/" in a path becomes %2F).
 * `year` is one year of the archive (archive by year); it is a parameter, not a
 * path segment, because the segment after the folder is a message's uid.
 * `source` is one connected account's mail (per-account inbox), `filter` the
 * quick filters on the list.
 */

import { normalizeSettingsTab } from "@/lib/settingsRegistry";
import { parseQuickFilters, type QuickFilter } from "@/lib/quickFilters";
import { notesPlaceFromPath } from "@/lib/notesPlace";

export type ViewMode = "mail" | "contacts" | "settings" | "calendar" | "tasks" | "chat" | "files" | "notes";

export interface UrlView {
  viewMode: ViewMode;
  folder: string;
  /** One year of the folder (archive by year), or null for all of it. */
  year: number | null;
  /** One connected account's mail (its id, or "direct"), or null for all of it. */
  source: string | null;
  /** Quick filters on the list. */
  filters: QuickFilter[];
  tagId: string | null;
  uid: number | null;
  query: string | null;
  settingsTab: string | null;
  /** Tasks view: the open list and task. */
  taskListId: number | null;
  taskId: string | null;
  /** Chat view: the open room. */
  chatRoomId: string | null;
  /** Contacts view: the open contact. */
  contactId: string | null;
  /** Chat view: a message of the room a link points to (read from the URL only). */
  chatEventId?: string | null;
  /** Files view: the place open (see useUiStore's filesPlace). */
  filesPlace: string | null;
  /** Notes view: the note open, "trash" or "search:<query>" (see useUiStore's notesPlace). */
  notesPlace: string | null;
}

export const DEFAULT_VIEW: UrlView = {
  viewMode: "mail",
  folder: "INBOX",
  year: null,
  source: null,
  filters: [],
  tagId: null,
  uid: null,
  query: null,
  settingsTab: null,
  taskListId: null,
  taskId: null,
  chatRoomId: null,
  contactId: null,
  filesPlace: null,
  notesPlace: null,
};

export function viewToHash(v: UrlView): string {
  switch (v.viewMode) {
    case "settings":
      return v.settingsTab ? `#/settings/${encodeURIComponent(v.settingsTab)}` : "#/settings";
    case "contacts":
      return v.contactId ? `#/contacts/${encodeURIComponent(v.contactId)}` : "#/contacts";
    case "calendar":
      return "#/calendar";
    case "files": {
      const place = v.filesPlace;
      if (!place) return "#/files";
      if (place.startsWith("search:")) return `#/files/search?q=${encodeURIComponent(place.slice(7))}`;
      return `#/files/${encodeURIComponent(place)}`;
    }
    case "notes": {
      const place = v.notesPlace;
      if (!place) return "#/notes";
      if (place.startsWith("search:")) return `#/notes/search?q=${encodeURIComponent(place.slice(7))}`;
      return `#/notes/${encodeURIComponent(place)}`;
    }
    case "chat":
      return v.chatRoomId ? `#/chat/${encodeURIComponent(v.chatRoomId)}` : "#/chat";
    case "tasks": {
      if (v.taskListId === null) return "#/tasks";
      return v.taskId ? `#/tasks/${v.taskListId}/${encodeURIComponent(v.taskId)}` : `#/tasks/${v.taskListId}`;
    }
    default: {
      let h = v.tagId ? `#/tag/${encodeURIComponent(v.tagId)}` : `#/mail/${encodeURIComponent(v.folder)}`;
      if (v.uid !== null) h += `/${v.uid}`;
      const params: string[] = [];
      if (v.year !== null && !v.tagId) params.push(`year=${v.year}`);
      if (v.source !== null && !v.tagId) params.push(`source=${encodeURIComponent(v.source)}`);
      if (v.filters.length && !v.tagId) params.push(`filter=${v.filters.join(",")}`);
      if (v.query) params.push(`q=${encodeURIComponent(v.query)}`);
      if (params.length) h += `?${params.join("&")}`;
      return h;
    }
  }
}

/** Parse a hash; null when it is not one of ours (then the current view is kept). */
export function hashToView(hash: string): UrlView | null {
  const raw = hash.replace(/^#/, "");
  if (!raw.startsWith("/")) return null;
  const [path, search = ""] = raw.slice(1).split("?", 2);
  const parts = path.split("/").filter(Boolean);
  let decoded: string[];
  try {
    decoded = parts.map(decodeURIComponent);
  } catch {
    return null;
  }
  const searchParams = new URLSearchParams(search);
  const query = searchParams.get("q");
  const yearParam = searchParams.get("year");
  const year = yearParam !== null && /^\d{4}$/.test(yearParam) ? Number(yearParam) : null;
  const sourceParam = searchParams.get("source");
  const source = sourceParam !== null && /^(direct|[1-9]\d{0,15})$/.test(sourceParam) ? sourceParam : null;
  const filters = parseQuickFilters(searchParams.get("filter"));

  switch (decoded[0]) {
    case "settings":
      // Tabs that moved (#/settings/display) open where they went.
      return { ...DEFAULT_VIEW, viewMode: "settings", settingsTab: normalizeSettingsTab(decoded[1]) };
    case "contacts":
      return { ...DEFAULT_VIEW, viewMode: "contacts", contactId: decoded[1] || null };
    case "calendar":
      return { ...DEFAULT_VIEW, viewMode: "calendar" };
    case "files": {
      const p = decoded[1];
      let place: string | null = null;
      if (p === "search") place = query ? `search:${query}` : null;
      else if (p === "recent" || p === "trash" || p === "mail" || p === "chat") place = p;
      else if (p !== undefined && /^[1-9]\d{0,15}$/.test(p)) place = p;
      return { ...DEFAULT_VIEW, viewMode: "files", filesPlace: place };
    }
    case "notes":
      return { ...DEFAULT_VIEW, viewMode: "notes", notesPlace: notesPlaceFromPath(decoded[1], query) };
    case "chat":
      return { ...DEFAULT_VIEW, viewMode: "chat", chatRoomId: decoded[1] || null, ...(decoded[1] && decoded[2] ? { chatEventId: decoded[2] } : {}) };
    case "tasks": {
      const listId = decoded[1] !== undefined && /^[1-9]\d{0,15}$/.test(decoded[1]) ? Number(decoded[1]) : null;
      const taskId = listId !== null && decoded[2] ? decoded[2] : null;
      return { ...DEFAULT_VIEW, viewMode: "tasks", taskListId: listId, taskId };
    }
    case "mail":
    case "tag": {
      if (!decoded[1]) return null;
      const uid = decoded[2] !== undefined && /^\d+$/.test(decoded[2]) ? Number(decoded[2]) : null;
      return {
        ...DEFAULT_VIEW,
        folder: decoded[0] === "mail" ? decoded[1] : DEFAULT_VIEW.folder,
        year: decoded[0] === "mail" ? year : null,
        source: decoded[0] === "mail" ? source : null,
        filters: decoded[0] === "mail" ? filters : [],
        tagId: decoded[0] === "tag" ? decoded[1] : null,
        uid,
        query: query || null,
      };
    }
    default:
      return null;
  }
}

/**
 * The mail app's URL, keeping a view hash from the current address. The server answers
 * any unknown path (including /mail on a reload) with the start page, which redirects
 * here; without this the hash, and with it the open view, would be lost.
 */
export function mailUrlKeepingView(): string {
  const hash = typeof window !== "undefined" ? window.location.hash : "";
  return hashToView(hash) ? `/mail${hash}` : "/mail";
}

/** The start (login) page's URL, keeping a view hash to come back to after sign-in. */
export function loginUrlKeepingView(): string {
  const hash = typeof window !== "undefined" ? window.location.hash : "";
  return hashToView(hash) ? `/${hash}` : "/";
}

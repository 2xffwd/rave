/**
 * Global search (issue #116): one query over mail, chat, files, notes,
 * contacts, calendar and tasks (GET /api/search/all, backend routes/search_all.rs),
 * and what opening a hit or "Show all in …" does in each product.
 */
import { apiGet } from "@/lib/api";
import type { ChatSearchHit } from "@/lib/chatSearch";
import { showMessage } from "@/lib/openMail";
import { viewToHash, DEFAULT_VIEW } from "@/lib/urlState";
import { useCalendarStore } from "@/stores/useCalendarStore";
import { useUiStore } from "@/stores/useUiStore";
import type { CalendarEvent } from "@/types/calendar";
import type { Contact } from "@/types/contact";
import type { FileEntry } from "@/types/generated/FileEntry";
import type { NoteSummary } from "@/types/generated/NoteSummary";
import type { SearchResultItem } from "@/types/message";
import type { Task } from "@/types/task";

export const GLOBAL_SEARCH_KINDS = ["mail", "chat", "files", "notes", "contacts", "calendar", "tasks"] as const;
export type GlobalSearchKind = (typeof GLOBAL_SEARCH_KINDS)[number];

/** ok; off (not on for this user or server); timeout (took too long, left out); error. */
export type GroupStatus = "ok" | "off" | "timeout" | "error";

interface GroupBase<K extends GlobalSearchKind, T> {
  kind: K;
  status: GroupStatus;
  /** How many the product's own search found, where it says (not mail). */
  total: number | null;
  items: T[];
}

export type GlobalSearchGroup =
  | GroupBase<"mail", SearchResultItem>
  | GroupBase<"chat", ChatSearchHit>
  | GroupBase<"files", FileEntry>
  | GroupBase<"notes", NoteSummary>
  | GroupBase<"contacts", Contact>
  | GroupBase<"calendar", CalendarEvent>
  | GroupBase<"tasks", TaskHit>;

/** A task hit names its list or shared board. */
export type TaskHit = Task & { list_name?: string | null };

export interface GlobalSearchResponse {
  query: string;
  groups: GlobalSearchGroup[];
}

/** Hits per group. */
export const GLOBAL_SEARCH_LIMIT = 5;
/** Shortest query sent to the server (the quick jumps work from one letter). */
export const GLOBAL_SEARCH_MIN_CHARS = 2;

export function fetchGlobalSearch(q: string, signal?: AbortSignal): Promise<GlobalSearchResponse> {
  return apiGet<GlobalSearchResponse>(`/search/all?q=${encodeURIComponent(q)}&limit=${GLOBAL_SEARCH_LIMIT}`, signal);
}

/** A hit of any group, as the overlay lists it. */
export type GlobalHit =
  | { kind: "mail"; item: SearchResultItem }
  | { kind: "chat"; item: ChatSearchHit }
  | { kind: "files"; item: FileEntry }
  | { kind: "notes"; item: NoteSummary }
  | { kind: "contacts"; item: Contact }
  | { kind: "calendar"; item: CalendarEvent }
  | { kind: "tasks"; item: TaskHit };

/** The products with a search of their own that "Show all" can hand the query to. */
export function hasShowAll(kind: GlobalSearchKind): boolean {
  return kind !== "calendar";
}

/** Go to a product's own search with the query in its field. */
export function showAllIn(kind: GlobalSearchKind, q: string): void {
  const ui = useUiStore.getState();
  switch (kind) {
    case "mail":
      ui.setViewMode("mail");
      ui.setActiveTag(null);
      ui.setSearchQuery(q);
      ui.setSearchActive(true);
      ui.setMobileSearchOpen(true);
      ui.setMobilePanelView("list");
      break;
    case "chat":
      ui.setChatSearchQuery(q);
      ui.setChatRoom(null);
      ui.setViewMode("chat");
      break;
    case "files":
      ui.setFilesPlace(`search:${q}`, true);
      break;
    case "notes":
      ui.setNotesPlace(`search:${q}`, true);
      break;
    case "contacts":
      ui.setSearchSeed({ view: "contacts", query: q });
      ui.setContact(null, true);
      break;
    case "tasks":
      ui.setSearchSeed({ view: "tasks", query: q });
      ui.setViewMode("tasks");
      break;
    case "calendar":
      ui.setViewMode("calendar");
      break;
  }
}

/** A stored event time (`YYYY-MM-DD[THH:MM:SS][Z]`) as a date to show in the calendar. */
function eventDay(e: CalendarEvent): Date {
  if (e.recurrence_rule) return new Date();
  const d = new Date(e.all_day ? `${e.start_time.slice(0, 10)}T00:00:00` : e.start_time);
  return Number.isNaN(d.getTime()) ? new Date() : d;
}

/** Open a hit in its product. */
export function openHit(hit: GlobalHit): void {
  const ui = useUiStore.getState();
  switch (hit.kind) {
    case "mail":
      showMessage(hit.item.folder_name, hit.item.uid);
      break;
    case "chat":
      ui.setChatFocus(hit.item.event_id);
      ui.setChatRoom(hit.item.room);
      ui.setViewMode("chat");
      break;
    case "files":
      if (hit.item.kind === "folder") {
        ui.setFilesPlace(String(hit.item.id), true);
      } else {
        ui.setFilesFocus(hit.item.id);
        ui.setFilesPlace(hit.item.parent_id === null ? null : String(hit.item.parent_id), true);
      }
      break;
    case "notes":
      ui.setNotesPlace(hit.item.id, true);
      break;
    case "contacts":
      ui.setContact(hit.item.id, true);
      break;
    case "calendar": {
      const cal = useCalendarStore.getState();
      cal.setDate(eventDay(hit.item));
      cal.selectEvent(hit.item.id);
      ui.setViewMode("calendar");
      break;
    }
    case "tasks":
      ui.setTaskSelection(hit.item.list_id, hit.item.id);
      ui.setViewMode("tasks");
      break;
  }
}

/**
 * The address that opens a hit in a new window (#/… as the URL keeps the
 * view), or null when the view has no address for it (a calendar event).
 */
export function hitUrl(hit: GlobalHit): string | null {
  let hash: string;
  switch (hit.kind) {
    case "mail":
      hash = viewToHash({ ...DEFAULT_VIEW, folder: hit.item.folder_name, uid: hit.item.uid });
      break;
    case "chat":
      hash = `#/chat/${encodeURIComponent(hit.item.room)}/${encodeURIComponent(hit.item.event_id)}`;
      break;
    case "files":
      hash = viewToHash({
        ...DEFAULT_VIEW,
        viewMode: "files",
        filesPlace: hit.item.kind === "folder" ? String(hit.item.id) : hit.item.parent_id === null ? null : String(hit.item.parent_id),
      });
      break;
    case "notes":
      hash = viewToHash({ ...DEFAULT_VIEW, viewMode: "notes", notesPlace: hit.item.id });
      break;
    case "contacts":
      hash = viewToHash({ ...DEFAULT_VIEW, viewMode: "contacts", contactId: hit.item.id });
      break;
    case "tasks":
      hash = viewToHash({ ...DEFAULT_VIEW, viewMode: "tasks", taskListId: hit.item.list_id, taskId: hit.item.id });
      break;
    case "calendar":
      return null;
  }
  return `${process.env.NEXT_PUBLIC_BASE_PATH || ""}/mail${hash}`;
}

/** Lower case without accents, so "mo" also finds "Mörk". */
export const fold = (s: string) => s.toLowerCase().normalize("NFD").replace(/\p{M}/gu, "");

/** Whether every word of the query starts a word of `name` (or `name` holds the whole query). */
export function nameMatches(name: string, query: string): boolean {
  const q = fold(query.trim());
  if (!q) return false;
  const n = fold(name);
  if (n.includes(q)) return true;
  const words = n.split(/[^\p{L}\p{N}]+/u).filter(Boolean);
  return q.split(/\s+/).every((term) => words.some((w) => w.startsWith(term)));
}

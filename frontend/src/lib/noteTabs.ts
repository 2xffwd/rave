/**
 * The tabs of open notes in the Notes view, as in Trilium: what each tab
 * shows, which is active, which are pinned and which were closed (to reopen).
 * Pure functions on a plain state, so the store (stores/useNoteTabsStore)
 * and the tests share them. A tab shows one note, or nothing yet (a new
 * tab); a note is open in one tab at most. Pinned tabs come first.
 */
import { NOTE_ID } from "./notesPlace";

export interface NoteTab {
  /** The tab's own id (a note can move from tab to tab; the key stays). */
  key: string;
  /** The note shown; null: a new tab with nothing open yet. */
  noteId: string | null;
  pinned: boolean;
}

/** A closed tab, for Reopen last closed tab. */
export interface ClosedTab {
  noteId: string;
  pinned: boolean;
  /** Where it was in the strip. */
  index: number;
}

export interface NoteTabsState {
  tabs: NoteTab[];
  /** The active tab's key (null: no tabs). */
  active: string | null;
  /** Closed tabs, the last closed first. */
  closed: ClosedTab[];
}

export const EMPTY_TABS: NoteTabsState = { tabs: [], active: null, closed: [] };

/** How many closed tabs are remembered. */
export const MAX_CLOSED = 20;

let counter = 0;
/** A new tab key, unique in this page (and unlikely to repeat one remembered from before). */
export function newTabKey(): string {
  counter += 1;
  return `t${Date.now().toString(36)}${counter.toString(36)}`;
}

export function activeTab(s: NoteTabsState): NoteTab | null {
  return s.tabs.find((t) => t.key === s.active) ?? null;
}

/** Pinned tabs first, otherwise in the same order. */
function ordered(tabs: NoteTab[]): NoteTab[] {
  return [...tabs.filter((t) => t.pinned), ...tabs.filter((t) => !t.pinned)];
}

/** Where a new unpinned tab goes: right of the active one, or after the pinned ones. */
function insertAt(s: NoteTabsState): number {
  const pinnedCount = s.tabs.filter((t) => t.pinned).length;
  const i = s.tabs.findIndex((t) => t.key === s.active);
  return Math.max(pinnedCount, i + 1);
}

function withTab(s: NoteTabsState, tab: NoteTab, at: number, activate: boolean): NoteTabsState {
  const tabs = [...s.tabs];
  tabs.splice(Math.max(0, Math.min(at, tabs.length)), 0, tab);
  return { ...s, tabs: ordered(tabs), active: activate || s.active === null ? tab.key : s.active };
}

/**
 * A note opened the usual way (the tree, a link, search, the URL, Back): its
 * tab if it has one; else the active tab shows it, unless that tab is
 * pinned, when it opens in a new tab.
 */
export function followNote(s: NoteTabsState, noteId: string): NoteTabsState {
  const cur = activeTab(s);
  if (cur?.noteId === noteId) return s;
  const open = s.tabs.find((t) => t.noteId === noteId);
  if (open) return { ...s, active: open.key };
  if (cur && !cur.pinned) return { ...s, tabs: s.tabs.map((t) => (t.key === cur.key ? { ...t, noteId } : t)) };
  return withTab(s, { key: newTabKey(), noteId, pinned: false }, insertAt(s), true);
}

/** A note opened in a new tab (middle click, Ctrl/⌘+click): beside the active one, made active or not. */
export function openInNewTab(s: NoteTabsState, noteId: string, activate: boolean): NoteTabsState {
  const open = s.tabs.find((t) => t.noteId === noteId);
  if (open) return activate ? { ...s, active: open.key } : s;
  return withTab(s, { key: newTabKey(), noteId, pinned: false }, insertAt(s), activate);
}

/** The + button: a new empty tab at the end (the one there already, if any), made active. */
export function newEmptyTab(s: NoteTabsState): NoteTabsState {
  const empty = s.tabs.find((t) => t.noteId === null);
  if (empty) return { ...s, active: empty.key };
  return withTab(s, { key: newTabKey(), noteId: null, pinned: false }, s.tabs.length, true);
}

export function activate(s: NoteTabsState, key: string): NoteTabsState {
  return s.tabs.some((t) => t.key === key) ? { ...s, active: key } : s;
}

/**
 * Takes these tabs away (remembered for reopening unless `forget`); when the
 * active one goes, `fallback` (or the tab right of it, else left) becomes active.
 */
function remove(s: NoteTabsState, keys: Set<string>, opts: { forget?: boolean; fallback?: string | null } = {}): NoteTabsState {
  if (keys.size === 0) return s;
  const gone: ClosedTab[] = [];
  s.tabs.forEach((t, index) => {
    if (keys.has(t.key) && t.noteId && !opts.forget) gone.push({ noteId: t.noteId, pinned: t.pinned, index });
  });
  const tabs = s.tabs.filter((t) => !keys.has(t.key));
  let active = s.active;
  if (active !== null && keys.has(active)) {
    if (opts.fallback !== undefined && opts.fallback !== null && tabs.some((t) => t.key === opts.fallback)) active = opts.fallback;
    else {
      const i = s.tabs.findIndex((t) => t.key === active);
      const right = s.tabs.slice(i + 1).find((t) => !keys.has(t.key));
      const left = [...s.tabs.slice(0, i)].reverse().find((t) => !keys.has(t.key));
      active = (right ?? left)?.key ?? null;
    }
  }
  // The last closed first; the tabs of one action come back left to right, each in its place.
  const closed = [...gone, ...s.closed].slice(0, MAX_CLOSED);
  return { tabs, active, closed };
}

export function closeTab(s: NoteTabsState, key: string): NoteTabsState {
  return remove(s, new Set([key]));
}

/** Close other tabs: the pinned ones stay. */
export function closeOtherTabs(s: NoteTabsState, key: string): NoteTabsState {
  return remove(s, new Set(s.tabs.filter((t) => t.key !== key && !t.pinned).map((t) => t.key)), { fallback: key });
}

/** Close tabs to the right: the pinned ones stay. */
export function closeTabsToRight(s: NoteTabsState, key: string): NoteTabsState {
  const i = s.tabs.findIndex((t) => t.key === key);
  if (i < 0) return s;
  return remove(s, new Set(s.tabs.slice(i + 1).filter((t) => !t.pinned).map((t) => t.key)), { fallback: key });
}

/** Close all tabs: the pinned ones stay (unpin one to close it, or Close it on its own). */
export function closeAllTabs(s: NoteTabsState): NoteTabsState {
  const pinned = s.tabs.filter((t) => t.pinned);
  return remove(s, new Set(s.tabs.filter((t) => !t.pinned).map((t) => t.key)), { fallback: pinned[pinned.length - 1]?.key ?? null });
}

/** Reopen last closed tab: where it was, made active (its note's tab, if it is open again meanwhile). */
export function reopenClosedTab(s: NoteTabsState): NoteTabsState {
  const [last, ...rest] = s.closed;
  if (!last) return s;
  const open = s.tabs.find((t) => t.noteId === last.noteId);
  if (open) return { ...s, active: open.key, closed: rest };
  return withTab({ ...s, closed: rest }, { key: newTabKey(), noteId: last.noteId, pinned: last.pinned }, last.index, true);
}

export function togglePin(s: NoteTabsState, key: string): NoteTabsState {
  const tab = s.tabs.find((t) => t.key === key);
  if (!tab) return s;
  const others = s.tabs.filter((t) => t.key !== key);
  const pinnedCount = others.filter((t) => t.pinned).length;
  const tabs = [...others];
  // Pinned: last of the pinned ones; unpinned: first after them.
  tabs.splice(pinnedCount, 0, { ...tab, pinned: !tab.pinned });
  return { ...s, tabs };
}

/** A tab dragged to another place; it stays among the pinned or the unpinned ones. */
export function moveTab(s: NoteTabsState, key: string, to: number): NoteTabsState {
  const from = s.tabs.findIndex((t) => t.key === key);
  if (from < 0) return s;
  const tab = s.tabs[from];
  const pinnedCount = s.tabs.filter((t) => t.pinned).length;
  const [lo, hi] = tab.pinned ? [0, pinnedCount - 1] : [pinnedCount, s.tabs.length - 1];
  const target = Math.max(lo, Math.min(to, hi));
  if (target === from) return s;
  const tabs = [...s.tabs];
  tabs.splice(from, 1);
  tabs.splice(target, 0, tab);
  return { ...s, tabs };
}

/** A note deleted (or gone): its tab closes, and it cannot be reopened. */
export function dropNote(s: NoteTabsState, noteId: string): NoteTabsState {
  const keys = new Set(s.tabs.filter((t) => t.noteId === noteId).map((t) => t.key));
  const next = remove(s, keys, { forget: true });
  const closed = next.closed.filter((c) => c.noteId !== noteId);
  return closed.length === next.closed.length && next === s ? s : { ...next, closed };
}

/** The tab next to the active one (+1 right, -1 left), round the end. */
export function cycleTab(s: NoteTabsState, step: 1 | -1): NoteTabsState {
  if (s.tabs.length < 2) return s;
  const i = Math.max(0, s.tabs.findIndex((t) => t.key === s.active));
  const next = s.tabs[(i + step + s.tabs.length) % s.tabs.length];
  return { ...s, active: next.key };
}

// ----- Remembered on this device -----

export const NOTE_TABS_KEY = "rave.notes.tabs";

/** What is kept (and what a damaged or old value is cleaned to). */
export function parseNoteTabs(raw: unknown): NoteTabsState {
  if (!raw || typeof raw !== "object") return EMPTY_TABS;
  const r = raw as Partial<Record<keyof NoteTabsState, unknown>>;
  const seen = new Set<string>();
  const tabs: NoteTab[] = [];
  for (const t of Array.isArray(r.tabs) ? r.tabs : []) {
    if (!t || typeof t !== "object") continue;
    const { key, noteId, pinned } = t as Record<string, unknown>;
    if (typeof key !== "string" || !key || seen.has(key)) continue;
    const id = typeof noteId === "string" && NOTE_ID.test(noteId) ? noteId : null;
    if (noteId !== null && id === null) continue;
    if (id !== null && tabs.some((x) => x.noteId === id)) continue;
    seen.add(key);
    tabs.push({ key, noteId: id, pinned: pinned === true });
  }
  const closed: ClosedTab[] = [];
  for (const c of Array.isArray(r.closed) ? r.closed : []) {
    if (!c || typeof c !== "object") continue;
    const { noteId, pinned, index } = c as Record<string, unknown>;
    if (typeof noteId !== "string" || !NOTE_ID.test(noteId)) continue;
    closed.push({ noteId, pinned: pinned === true, index: typeof index === "number" && index >= 0 ? Math.floor(index) : 0 });
  }
  const ordered_ = ordered(tabs);
  const active = typeof r.active === "string" && ordered_.some((t) => t.key === r.active) ? r.active : (ordered_[0]?.key ?? null);
  return { tabs: ordered_, active, closed: closed.slice(0, MAX_CLOSED) };
}

export function loadNoteTabs(): NoteTabsState {
  try {
    if (typeof localStorage === "undefined") return EMPTY_TABS;
    const raw = localStorage.getItem(NOTE_TABS_KEY);
    return raw ? parseNoteTabs(JSON.parse(raw)) : EMPTY_TABS;
  } catch {
    return EMPTY_TABS;
  }
}

export function saveNoteTabs(s: NoteTabsState): void {
  try {
    localStorage.setItem(NOTE_TABS_KEY, JSON.stringify(s));
  } catch {
    // No storage: the tabs are not remembered on this device.
  }
}

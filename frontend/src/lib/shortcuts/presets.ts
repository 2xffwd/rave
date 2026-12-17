/**
 * Keyboard shortcut sets ("presets"): what each action is and which keys do it
 * in the Gmail, Outlook and Thunderbird sets. The keydown handler
 * (hooks/useKeyboardShortcuts) and the ? dialog both read these, so the dialog
 * always shows the keys that work. Binding syntax: lib/shortcuts/engine.ts.
 *
 * An action Rave has no feature for is left out of every set (importance,
 * chat). A set without a key for an action simply has none.
 */
import type { BindingMap } from "./engine";

export const SHORTCUT_ACTIONS = [
  // Compose
  "compose",
  "reply",
  "replyAll",
  "forward",
  "send",
  // Navigation
  "next",
  "prev",
  "nextInThread",
  "prevInThread",
  "open",
  "backToList",
  "globalSearch",
  "search",
  "commandPalette",
  "help",
  // Actions
  "archive",
  "archivePrev",
  "archiveNext",
  "delete",
  "spam",
  "undo",
  "star",
  "markRead",
  "markUnread",
  "toggleRead",
  "moveTo",
  "label",
  "snooze",
  "mute",
  "makeTask",
  // Selection
  "select",
  "selectAll",
  "selectNone",
  "selectRead",
  "selectUnread",
  "selectStarred",
  "selectUnstarred",
  // Jumping
  "goInbox",
  "goStarred",
  "goSnoozed",
  "goSent",
  "goDrafts",
  "goArchive",
  "goContacts",
  "goCalendar",
  "goMail",
  // Notes
  "noteTabClose",
  "noteTabNext",
  "noteTabPrev",
  "noteTabReopen",
  "noteJump",
] as const;

export type ShortcutAction = (typeof SHORTCUT_ACTIONS)[number];

export const SHORTCUT_PRESETS = ["gmail", "outlook", "thunderbird", "off"] as const;
export type ShortcutPresetId = (typeof SHORTCUT_PRESETS)[number];
export const DEFAULT_SHORTCUT_PRESET: ShortcutPresetId = "gmail";

export function isShortcutPreset(v: unknown): v is ShortcutPresetId {
  return typeof v === "string" && (SHORTCUT_PRESETS as readonly string[]).includes(v);
}

export type ShortcutBindings = BindingMap<ShortcutAction>;

/**
 * The Notes view's keys, the same in every set. The tabs of open notes: Ctrl+W,
 * Ctrl+Tab and Ctrl+Shift+T belong to the browser (a page cannot take them,
 * or should not), so Alt it is, as in Trilium's web version's spirit:
 * Alt+W closes, Alt+←/→ switch (on a Mac not while typing, where ⌥+arrow
 * moves by word), Alt+Shift+T reopens the last closed tab. Ctrl/⌘+J opens
 * the jump box, as in Trilium (the browser's Downloads key gives way to it
 * in Notes only; no set uses it elsewhere).
 */
const NOTE_TAB_KEYS: ShortcutBindings = {
  noteTabClose: ["Alt+w"],
  noteTabNext: ["Alt+ArrowRight"],
  noteTabPrev: ["Alt+ArrowLeft"],
  noteTabReopen: ["Alt+Shift+T"],
  noteJump: ["Mod+j"],
};

/**
 * Gmail (support.google.com/mail/answer/6594), as far as Rave has the
 * feature. Ctrl/⌘+K and / (global search), Ctrl/⌘+P (command palette) and
 * the arrow keys are Rave's own and in every set. Gmail's / (its search box)
 * opens the global search, which searches mail too ("Show all in Mail" goes
 * on to the mail search); the mail search field itself has no key here.
 */
const GMAIL: ShortcutBindings = {
  compose: ["c"],
  reply: ["r"],
  replyAll: ["a"],
  forward: ["f"],
  send: ["Mod+Enter"],
  next: ["j", "ArrowDown"],
  prev: ["k", "ArrowUp"],
  nextInThread: ["n"],
  prevInThread: ["p"],
  open: ["o", "Enter"],
  backToList: ["u", "Escape"],
  globalSearch: ["Mod+k", "/"],
  commandPalette: ["Mod+p"],
  help: ["?"],
  archive: ["e"],
  // Gmail: [ archives and goes to the newer conversation, ] to the older.
  archivePrev: ["["],
  archiveNext: ["]"],
  delete: ["#", "Delete", "Backspace"],
  spam: ["!"],
  undo: ["z"],
  star: ["s"],
  markRead: ["Shift+I"],
  markUnread: ["Shift+U"],
  moveTo: ["v"],
  label: ["l"],
  snooze: ["b"],
  mute: ["m"],
  // Gmail: Shift+T adds the conversation to Tasks.
  makeTask: ["Shift+T"],
  select: ["x"],
  selectAll: ["* a"],
  selectNone: ["* n"],
  selectRead: ["* r"],
  selectUnread: ["* u"],
  selectStarred: ["* s"],
  selectUnstarred: ["* t"],
  goInbox: ["g i"],
  goStarred: ["g s"],
  goSnoozed: ["g b"],
  goSent: ["g t"],
  goDrafts: ["g d"],
  goArchive: ["g a"],
  goContacts: ["g c"],
  goCalendar: ["g k"],
  ...NOTE_TAB_KEYS,
};

/**
 * Outlook on the web / new Outlook (support.microsoft.com, "Keyboard shortcuts
 * for Outlook", the Outlook set). Ctrl+N cannot be taken from the browser (it
 * opens a window), so New message is N only. Ctrl+R stays: Outlook on the web
 * uses it in the browser too.
 */
const OUTLOOK: ShortcutBindings = {
  compose: ["n"],
  reply: ["r", "Ctrl+r"],
  replyAll: ["Shift+R", "Ctrl+Shift+R"],
  forward: ["Shift+F", "Ctrl+Shift+F"],
  send: ["Mod+Enter"],
  next: ["ArrowDown", "Ctrl+."],
  prev: ["ArrowUp", "Ctrl+,"],
  open: ["Enter"],
  backToList: ["Escape"],
  globalSearch: ["Mod+k", "/"],
  search: ["Alt+q"],
  commandPalette: ["Mod+p"],
  help: ["?"],
  archive: ["e"],
  delete: ["Delete", "Backspace"],
  undo: ["Ctrl+z"],
  star: ["Insert"],
  markRead: ["q", "Ctrl+q"],
  markUnread: ["u", "Ctrl+u"],
  moveTo: ["Ctrl+Shift+V"],
  // Outlook's own key for a new task (Ctrl+Shift+K) opens the browser's
  // console in Firefox; Shift+T is free in this set and the same as Gmail's.
  makeTask: ["Shift+T"],
  selectAll: ["Ctrl+a"],
  goMail: ["Ctrl+Alt+1"],
  goCalendar: ["Ctrl+Alt+2"],
  goContacts: ["Ctrl+Alt+4"],
  ...NOTE_TAB_KEYS,
};

/**
 * Thunderbird (support.mozilla.org, "Keyboard shortcuts"). Ctrl+N cannot be
 * taken from the browser, so Write is Ctrl+M (Thunderbird's other key for it).
 * Ctrl+Shift+C (calendar) opens the browser's inspector and is left out.
 */
const THUNDERBIRD: ShortcutBindings = {
  compose: ["Ctrl+m"],
  reply: ["Ctrl+r"],
  replyAll: ["Ctrl+Shift+R"],
  forward: ["Ctrl+l"],
  send: ["Mod+Enter"],
  next: ["f", "ArrowDown"],
  prev: ["b", "ArrowUp"],
  open: ["Enter"],
  backToList: ["Escape"],
  globalSearch: ["Mod+k", "/"],
  search: ["Ctrl+Shift+K"],
  commandPalette: ["Mod+p"],
  help: ["?"],
  archive: ["a"],
  delete: ["Delete", "Backspace"],
  spam: ["j"],
  undo: ["Ctrl+z"],
  star: ["s"],
  toggleRead: ["m"],
  // Thunderbird's Ignore Thread (K): new replies in it are not shown as new.
  mute: ["k"],
  // Thunderbird has no default key for a task from a message (its new-task
  // key, Ctrl+D, bookmarks the page in a browser); Shift+T as in Gmail.
  makeTask: ["Shift+T"],
  selectAll: ["Ctrl+a"],
  goContacts: ["Ctrl+Shift+B"],
  ...NOTE_TAB_KEYS,
};

const PRESETS: Record<ShortcutPresetId, ShortcutBindings> = {
  gmail: GMAIL,
  outlook: OUTLOOK,
  thunderbird: THUNDERBIRD,
  off: {},
};

/** Per-action changes to a set (for rebinding later): [] removes an action's keys. */
export type ShortcutOverrides = Partial<Record<ShortcutAction, readonly string[]>>;

/** The keys of a set, with the user's own changes on top. */
export function resolveBindings(preset: ShortcutPresetId, overrides?: ShortcutOverrides): ShortcutBindings {
  const base = PRESETS[preset] ?? PRESETS[DEFAULT_SHORTCUT_PRESET];
  if (preset === "off") return {};
  return { ...base, ...(overrides ?? {}) };
}

/** Actions that may run from a text field (with Ctrl/⌘/Alt): the searches, the command palette and the Notes keys (writing in a note). */
export const ALLOWED_WHILE_TYPING: ReadonlySet<ShortcutAction> = new Set<ShortcutAction>([
  "globalSearch",
  "search",
  "commandPalette",
  "noteTabClose",
  "noteTabNext",
  "noteTabPrev",
  "noteTabReopen",
  "noteJump",
]);

/** Actions of the Notes view only (and its group in the ? dialog, shown there). */
export const NOTES_ONLY: ReadonlySet<ShortcutAction> = new Set<ShortcutAction>(["noteTabClose", "noteTabNext", "noteTabPrev", "noteTabReopen", "noteJump"]);

export type ShortcutGroupId = "compose" | "navigation" | "actions" | "selection" | "jumping" | "notes";

/** How the ? dialog groups the actions (like Gmail's own list). */
export const SHORTCUT_GROUPS: { id: ShortcutGroupId; actions: ShortcutAction[] }[] = [
  { id: "compose", actions: ["compose", "reply", "replyAll", "forward", "send"] },
  {
    id: "navigation",
    actions: ["next", "prev", "nextInThread", "prevInThread", "open", "backToList", "globalSearch", "search", "commandPalette", "help"],
  },
  {
    id: "actions",
    actions: [
      "archive",
      "archivePrev",
      "archiveNext",
      "delete",
      "spam",
      "undo",
      "star",
      "markRead",
      "markUnread",
      "toggleRead",
      "moveTo",
      "label",
      "snooze",
      "mute",
      "makeTask",
    ],
  },
  {
    id: "selection",
    actions: ["select", "selectAll", "selectNone", "selectRead", "selectUnread", "selectStarred", "selectUnstarred"],
  },
  {
    id: "jumping",
    actions: ["goInbox", "goStarred", "goSnoozed", "goSent", "goDrafts", "goArchive", "goMail", "goContacts", "goCalendar"],
  },
  { id: "notes", actions: ["noteJump", "noteTabClose", "noteTabNext", "noteTabPrev", "noteTabReopen"] },
];

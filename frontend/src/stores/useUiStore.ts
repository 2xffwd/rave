"use client";

import { create, type UseBoundStore, type StoreApi } from "zustand";

import type { MessageSelectionKey } from "@/lib/messageSelection";
import type { AnimationMode } from "@/lib/motion/config";
import { isPhoneLayout } from "@/lib/layout";
import { QUICK_FILTERS, type QuickFilter } from "@/lib/quickFilters";
import { DEFAULT_SHORTCUT_PRESET, type ShortcutPresetId } from "@/lib/shortcuts/presets";
import type { SharedContacts } from "@/lib/vcardShare";

const STORAGE_KEY = "rav-ui-settings";


export type ReadingPanePosition = "right" | "bottom" | "off";

/** How the Files view shows a place: the list or the grid. */
export type FilesViewMode = "list" | "grid";

/** The Files places with a List/Grid choice of their own (My files and its folders share `filesView`). */
export type FilesViewPlace = "mail" | "chat";

/** What a view (not mail) says it shows, for the window title. */
export interface WindowPlace {
  view: "contacts" | "calendar" | "tasks" | "chat" | "files" | "notes";
  label: string;
}

/** What the reader shows after Delete or Junk (Settings → Reading). */
export type AfterDelete = "next" | "list";

interface PersistedSettings {
  sidebarWidth: number;
  messageListWidth: number;
  /** Width of the chat list beside the open chat (wider layouts). */
  chatListWidth: number;
  /** Width of the thread panel beside a chat (wider layouts). */
  chatThreadWidth: number;
  /** Tasks view: width of the lists column and of the open task (wider layouts). */
  taskListsWidth: number;
  taskDetailWidth: number;
  filesSidebarWidth: number;
  filesDetailWidth: number;
  filesShowDetails: boolean;
  /** Notes view: width of the tree and of the details panel (wider layouts). */
  notesSidebarWidth: number;
  notesInfoWidth: number;
  /** Notes: the note's text across the whole pane instead of a readable column. */
  notesFullWidth: boolean;
  /** Notes: the side panel (the day-note calendar) shown beside the note. */
  notesSidePanel: boolean;
  /** Task notes edited as Markdown text instead of formatted. */
  taskNotesRaw: boolean;
  /** Files view: the compact list (default) or tiles with thumbnails. */
  filesView: FilesViewMode;
  /** The same for Mail attachments and Chat files, each its own. */
  filesPlaceViews: Record<FilesViewPlace, FilesViewMode>;
  /** Height of the message list when the reading pane is below it. */
  messageListHeight: number;
  /** The account's layout settings as last seen here, so a reload draws the
   *  right layout before the preferences have loaded from the server. */
  readingPane: ReadingPanePosition;
  /** Where the pane goes when it is shown again (the list's pane button). */
  lastReadingPane: "right" | "bottom";
  conversationView: boolean;
}

const DEFAULT_SETTINGS: PersistedSettings = {
  sidebarWidth: 200,
  messageListWidth: 420,
  chatListWidth: 320,
  chatThreadWidth: 380,
  taskListsWidth: 240,
  taskDetailWidth: 360,
  filesSidebarWidth: 240,
  filesDetailWidth: 320,
  filesShowDetails: false,
  notesSidebarWidth: 256,
  notesInfoWidth: 288,
  notesFullWidth: false,
  notesSidePanel: true,
  taskNotesRaw: false,
  filesView: "list",
  filesPlaceViews: { mail: "list", chat: "list" },
  messageListHeight: 320,
  readingPane: "right",
  lastReadingPane: "right",
  conversationView: true,
};

function loadSettings(): PersistedSettings {
  if (typeof window === "undefined") return DEFAULT_SETTINGS;
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (raw) {
      const parsed = JSON.parse(raw);
      const pane = parsed.readingPane;
      return {
        sidebarWidth: parsed.sidebarWidth ?? DEFAULT_SETTINGS.sidebarWidth,
        messageListWidth: parsed.messageListWidth ?? DEFAULT_SETTINGS.messageListWidth,
        messageListHeight: parsed.messageListHeight ?? DEFAULT_SETTINGS.messageListHeight,
        chatListWidth: typeof parsed.chatListWidth === "number" ? parsed.chatListWidth : DEFAULT_SETTINGS.chatListWidth,
        chatThreadWidth:
          typeof parsed.chatThreadWidth === "number" ? parsed.chatThreadWidth : DEFAULT_SETTINGS.chatThreadWidth,
        taskListsWidth: typeof parsed.taskListsWidth === "number" ? parsed.taskListsWidth : DEFAULT_SETTINGS.taskListsWidth,
        taskDetailWidth: typeof parsed.taskDetailWidth === "number" ? parsed.taskDetailWidth : DEFAULT_SETTINGS.taskDetailWidth,
        filesSidebarWidth: typeof parsed.filesSidebarWidth === "number" ? parsed.filesSidebarWidth : DEFAULT_SETTINGS.filesSidebarWidth,
        filesDetailWidth: typeof parsed.filesDetailWidth === "number" ? parsed.filesDetailWidth : DEFAULT_SETTINGS.filesDetailWidth,
        filesShowDetails: typeof parsed.filesShowDetails === "boolean" ? parsed.filesShowDetails : DEFAULT_SETTINGS.filesShowDetails,
        notesSidebarWidth: typeof parsed.notesSidebarWidth === "number" ? parsed.notesSidebarWidth : DEFAULT_SETTINGS.notesSidebarWidth,
        notesInfoWidth: typeof parsed.notesInfoWidth === "number" ? parsed.notesInfoWidth : DEFAULT_SETTINGS.notesInfoWidth,
        notesFullWidth: parsed.notesFullWidth === true,
        notesSidePanel: parsed.notesSidePanel !== false,
        taskNotesRaw: parsed.taskNotesRaw === true,
        filesView: parsed.filesView === "grid" ? "grid" : "list",
        filesPlaceViews: {
          mail: parsed.filesPlaceViews?.mail === "grid" ? "grid" : "list",
          chat: parsed.filesPlaceViews?.chat === "grid" ? "grid" : "list",
        },
        readingPane: pane === "bottom" || pane === "off" ? pane : "right",
        lastReadingPane: parsed.lastReadingPane === "bottom" ? "bottom" : "right",
        conversationView: parsed.conversationView !== false,
      };
    }
  } catch {
    // ignore
  }
  return DEFAULT_SETTINGS;
}

function saveSettings(settings: Partial<PersistedSettings>) {
  try {
    const current = loadSettings();
    localStorage.setItem(
      STORAGE_KEY,
      JSON.stringify({ ...current, ...settings }),
    );
  } catch {
    // ignore
  }
}

/** The message a task is made from ("Make task"). `folder` is the raw IMAP name. */
export interface MakeTaskTarget {
  folder: string;
  uid: number;
  subject: string;
}

export type ThemeMode = "light" | "dark" | "system";

const DEFAULT_EFFECTIVE_ANIMATION_MODE: AnimationMode = "medium";

export interface AnimationModeState {
  storedMode: AnimationMode | null;
  effectiveMode: AnimationMode;
}

export interface UiState {
  activeFolder: string;
  /** The year of the archive shown (archive by year), or null for the whole folder. */
  activeYear: number | null;
  /** One connected account's mail shown (its id, or "direct" for mail that arrived in the mailbox itself), or null. */
  activeSource: string | null;
  /** Quick filters on the list (Unread, Starred, Attachments), in QUICK_FILTERS order. */
  listFilters: QuickFilter[];
  selectedMessageUid: number | null;
  /** The list's keyboard cursor after a message is closed (Escape / u): the row
   *  stays highlighted and j/k go on from it, like Gmail. Null while a message is
   *  open (the open message is the cursor) or after another folder is opened. */
  listCursorUid: number | null;
  /** The selected message was opened automatically (newest on folder open), not by the user. */
  selectedAutoOpened: boolean;
  sidebarWidth: number;
  messageListWidth: number;
  chatListWidth: number;
  chatThreadWidth: number;
  taskListsWidth: number;
  taskDetailWidth: number;
  filesSidebarWidth: number;
  filesDetailWidth: number;
  filesShowDetails: boolean;
  notesSidebarWidth: number;
  notesInfoWidth: number;
  notesFullWidth: boolean;
  notesSidePanel: boolean;
  taskNotesRaw: boolean;
  filesView: FilesViewMode;
  filesPlaceViews: Record<FilesViewPlace, FilesViewMode>;
  messageListHeight: number;
  /** Reading pane right of the list, below it, or off (a message opens in place of the list). */
  readingPane: ReadingPanePosition;
  lastReadingPane: "right" | "bottom";
  /** The list groups messages into conversations (else one row per message). */
  conversationView: boolean;
  /** Seconds before an opened message is marked read: 0 = when opened, -1 = never. */
  markReadDelay: number;
  /** After Delete or Junk in the reader (account setting): open the next message or go back to the list. */
  afterDelete: AfterDelete;
  /** Sender circles in the message list (account setting): phones, wider layouts. */
  listAvatarsPhone: boolean;
  listAvatarsWide: boolean;
  density: "compact" | "comfortable";
  theme: ThemeMode;
  searchQuery: string;
  searchActive: boolean;
  viewMode: "mail" | "contacts" | "settings" | "calendar" | "tasks" | "chat" | "files" | "notes";
  /** Tasks view: the open list (null: the default one) and task (mirrored in the URL). */
  taskListId: number | null;
  taskId: string | null;
  /** Chat view: the open room. */
  chatRoomId: string | null;
  /** A message of the open room to show (a link to it, a saved message), until the room has shown it. */
  chatFocusEventId: string | null;
  /** Contacts view: the open contact (mirrored in the URL, so Back returns to the list). */
  contactId: string | null;
  /**
   * Files view: the place open (lib/filesPlace: a folder's id, "recent",
   * "trash", "mail", "search:<query>"); null: the top of My files.
   */
  filesPlace: string | null;
  /** Notes view: the note open (its id), "trash" or "search:<query>"; null: none chosen. */
  notesPlace: string | null;
  /**
   * Where the open view is, as it names it (the chat's name, the folder, the
   * board, the contact group), for the window title; set by the view itself.
   */
  windowPlace: WindowPlace | null;
  /** Contacts shared to Rave (a vCard from the share sheet), waiting for Contacts to offer them. */
  sharedContacts: SharedContacts | null;
  /** A board invite (its room) to show under Tasks (from the chat list's hint), until Tasks has shown it. */
  boardInviteFocus: string | null;
  /** A shared board (its list) to open with only its changed cards shown (the Tasks icon), until the board has read it. */
  boardChangedFocus: number | null;
  /** Chat view: what is typed in the chat list's search field (also filled by "Show all in Chat" in global search). */
  chatSearchQuery: string;
  /** Global search (issue #116): the overlay is open. */
  globalSearchOpen: boolean;
  /**
   * "Show all in Contacts / Tasks" from global search: the query their own
   * search field starts with; the view takes it and clears it.
   */
  searchSeed: { view: "contacts" | "tasks"; query: string } | null;
  /** Files view: a file to show (selected, its preview open) once its folder has loaded; from global search. */
  filesFocus: number | null;
  /** The "Make task" dialog for this message (null: closed). */
  makeTaskFor: MakeTaskTarget | null;
  /** Active tab of the settings view (mirrored in the URL); "" is the list of
   *  tabs on a phone (a wide screen shows the first tab). */
  settingsTab: string;
  selectedMessageUids: MessageSelectionKey[];
  /**
   * "Select all N matching": the selection it was turned on for. It holds
   * while that very selection does (any change of the selection makes a new
   * array, which ends it); see `selectsAllMatching`.
   */
  selectAllMatchingFor: MessageSelectionKey[] | null;
  bulkSelectMode: boolean;
  activeTagId: string | null;
  shortcutsOpen: boolean;
  /** The reading pane's Snooze picker is open (the snooze shortcut opens it). */
  snoozeMenuOpen: boolean;
  /** The reading pane's Move to and Tags menus are open (their shortcuts open them). */
  moveMenuOpen: boolean;
  tagMenuOpen: boolean;
  /** The keyboard shortcut set (Settings → Reading, saved with the account). */
  shortcutPreset: ShortcutPresetId;
  /** The sidebar's Outbox panel is open (also opened by clicking a scheduled draft). */
  outboxOpen: boolean;
  commandPaletteOpen: boolean;
  keyboardNav: boolean;
  composeFormat: "html" | "text";
  storedAnimationMode: AnimationMode | null;
  effectiveAnimationMode: AnimationMode;
  searchSortOrder: "date_desc" | "date_asc";
  searchResultCount: number | null;
  /** Phones: the search field is open in place of the folder title. */
  mobileSearchOpen: boolean;
  mobilePanelView: "sidebar" | "list" | "reading";
  /** Whether to render the message body as plain text instead of HTML. Persists across messages. */
  readingBodyMode: "html" | "plain";
  /** Whether to show raw email headers. Resets when navigating to a new message. */
  readingShowHeaders: boolean;

  setActiveTag: (tagId: string | null) => void;
  setActiveFolder: (folder: string) => void;
  /** Open one year of a folder (null: the whole folder). */
  setActiveYear: (folder: string, year: number | null) => void;
  /** Open one connected account's mail in a folder (null: the whole folder). */
  setActiveSource: (folder: string, source: string | null) => void;
  /** Switch a quick filter on or off. */
  toggleListFilter: (filter: QuickFilter) => void;
  setListFilters: (filters: readonly QuickFilter[]) => void;
  selectMessage: (uid: number | null, folder?: string) => void;
  /** Close the open message and leave the list's cursor on its row. */
  closeMessage: () => void;
  /** Show a message without the user picking it; it is not marked read until they do. */
  autoOpenMessage: (uid: number) => void;
  setSidebarWidth: (width: number) => void;
  setMessageListWidth: (width: number) => void;
  setChatListWidth: (width: number) => void;
  setChatThreadWidth: (width: number) => void;
  setTaskListsWidth: (width: number) => void;
  setFilesSidebarWidth: (width: number) => void;
  setFilesDetailWidth: (width: number) => void;
  setFilesShowDetails: (show: boolean) => void;
  setNotesSidebarWidth: (width: number) => void;
  setNotesInfoWidth: (width: number) => void;
  setNotesFullWidth: (full: boolean) => void;
  setNotesSidePanel: (open: boolean) => void;
  setTaskDetailWidth: (width: number) => void;
  setTaskNotesRaw: (raw: boolean) => void;
  setFilesView: (view: FilesViewMode) => void;
  setFilesPlaceView: (place: FilesViewPlace, view: FilesViewMode) => void;
  setMessageListHeight: (height: number) => void;
  setReadingPane: (position: ReadingPanePosition) => void;
  setConversationView: (on: boolean) => void;
  setMarkReadDelay: (seconds: number) => void;
  setAfterDelete: (choice: AfterDelete) => void;
  setListAvatars: (phone: boolean, wide: boolean) => void;
  setDensity: (density: "compact" | "comfortable") => void;
  setTheme: (theme: ThemeMode) => void;
  setSearchQuery: (query: string) => void;
  setSearchActive: (active: boolean) => void;
  setMobileSearchOpen: (open: boolean) => void;
  clearSearch: () => void;
  setViewMode: (mode: "mail" | "contacts" | "settings" | "calendar" | "tasks" | "chat" | "files" | "notes") => void;
  setSettingsTab: (tab: string) => void;
  /** Open a list (and a task in it) in the Tasks view. */
  setTaskSelection: (listId: number | null, taskId: string | null) => void;
  setChatRoom: (roomId: string | null) => void;
  setChatFocus: (eventId: string | null) => void;
  setBoardInviteFocus: (room: string | null) => void;
  setBoardChangedFocus: (listId: number | null) => void;
  /** Open a contact (null: the list); `show` also goes to the Contacts view. */
  setContact: (id: string | null, show?: boolean) => void;
  setSharedContacts: (shared: SharedContacts | null) => void;
  /** Open a place of Files; `show` also goes to the Files view. */
  setFilesPlace: (place: string | null, show?: boolean) => void;
  /** Open a note (or the trash, a search) in Notes; `show` also goes to the Notes view. */
  setNotesPlace: (place: string | null, show?: boolean) => void;
  setWindowPlace: (place: WindowPlace | null) => void;
  setChatSearchQuery: (query: string) => void;
  setGlobalSearchOpen: (open: boolean) => void;
  setSearchSeed: (seed: { view: "contacts" | "tasks"; query: string } | null) => void;
  setFilesFocus: (id: number | null) => void;
  setMakeTaskFor: (target: MakeTaskTarget | null) => void;
  toggleBulkSelect: (uid: MessageSelectionKey) => void;
  selectAllMessages: (uids: MessageSelectionKey[]) => void;
  clearBulkSelection: () => void;
  /** Turn "Select all N matching" on (for the selection now) or off. */
  setSelectAllMatching: (on: boolean) => void;
  setBulkSelectMode: (mode: boolean) => void;
  setShortcutsOpen: (open: boolean) => void;
  setSnoozeMenuOpen: (open: boolean) => void;
  setMoveMenuOpen: (open: boolean) => void;
  setTagMenuOpen: (open: boolean) => void;
  setShortcutPreset: (preset: ShortcutPresetId) => void;
  setOutboxOpen: (open: boolean) => void;
  setCommandPaletteOpen: (open: boolean) => void;
  setKeyboardNav: (active: boolean) => void;
  setComposeFormat: (format: "html" | "text") => void;
  setAnimationModeState: (state: AnimationModeState) => void;
  isAnimationOff: () => boolean;
  setSearchSortOrder: (order: "date_desc" | "date_asc") => void;
  setSearchResultCount: (count: number | null) => void;
  setMobilePanelView: (view: "sidebar" | "list" | "reading") => void;
  setReadingBodyMode: (mode: "html" | "plain") => void;
  toggleReadingBodyMode: () => void;
  toggleReadingShowHeaders: () => void;
}

const initial = loadSettings();


// The task list or board open in Tasks, so a reload opens it again (this browser only).
const OPEN_TASK_LIST_KEY = "rave.tasks.openList";
function readOpenTaskList(): number | null {
  try {
    if (typeof localStorage === "undefined") return null;
    const v = Number(localStorage.getItem(OPEN_TASK_LIST_KEY));
    return Number.isInteger(v) && v > 0 ? v : null;
  } catch {
    return null;
  }
}
function rememberOpenTaskList(id: number | null) {
  try {
    if (id === null) localStorage.removeItem(OPEN_TASK_LIST_KEY);
    else localStorage.setItem(OPEN_TASK_LIST_KEY, String(id));
  } catch {
    // No storage: the first list next time.
  }
}

export const useUiStore: UseBoundStore<StoreApi<UiState>> = create<UiState>((set, get) => ({
  activeFolder: "INBOX",
  activeYear: null,
  activeSource: null,
  listFilters: [],
  selectedMessageUid: null,
  listCursorUid: null,
  selectedAutoOpened: false,
  sidebarWidth: initial.sidebarWidth,
  messageListWidth: initial.messageListWidth,
  chatListWidth: initial.chatListWidth,
  chatThreadWidth: initial.chatThreadWidth,
  taskListsWidth: initial.taskListsWidth,
  taskDetailWidth: initial.taskDetailWidth,
  filesSidebarWidth: initial.filesSidebarWidth,
  filesDetailWidth: initial.filesDetailWidth,
  filesShowDetails: initial.filesShowDetails,
  notesSidebarWidth: initial.notesSidebarWidth,
  notesInfoWidth: initial.notesInfoWidth,
  notesFullWidth: initial.notesFullWidth,
  notesSidePanel: initial.notesSidePanel,
  taskNotesRaw: initial.taskNotesRaw,
  filesView: initial.filesView,
  filesPlaceViews: initial.filesPlaceViews,
  messageListHeight: initial.messageListHeight,
  readingPane: initial.readingPane,
  lastReadingPane: initial.lastReadingPane,
  conversationView: initial.conversationView,
  markReadDelay: 0,
  afterDelete: "next",
  listAvatarsPhone: true,
  listAvatarsWide: false,
  density: "comfortable",
  theme: "system",
  searchQuery: "",
  searchActive: false,
  viewMode: "mail",
  settingsTab: "",
  selectedMessageUids: [],
  selectAllMatchingFor: null,
  bulkSelectMode: false,
  activeTagId: null,
  shortcutsOpen: false,
  snoozeMenuOpen: false,
  moveMenuOpen: false,
  tagMenuOpen: false,
  shortcutPreset: DEFAULT_SHORTCUT_PRESET,
  outboxOpen: false,
  commandPaletteOpen: false,
  keyboardNav: false,
  composeFormat: "html",
  storedAnimationMode: null,
  effectiveAnimationMode: DEFAULT_EFFECTIVE_ANIMATION_MODE,
  searchSortOrder: "date_desc",
  searchResultCount: null,
  mobileSearchOpen: false,
  mobilePanelView: "list",
  readingBodyMode: "html",
  readingShowHeaders: false,

  setActiveTag: (tagId) =>
    set({ activeTagId: tagId, activeYear: null, activeSource: null, listFilters: [], selectedMessageUid: null, listCursorUid: null, selectedMessageUids: [], bulkSelectMode: false, mobilePanelView: "list" }),
  setActiveFolder: (folder) =>
    set({ activeFolder: folder, activeYear: null, activeSource: null, listFilters: [], activeTagId: null, selectedMessageUid: null, listCursorUid: null, selectedMessageUids: [], bulkSelectMode: false, mobilePanelView: "list" }),
  setActiveYear: (folder, year) =>
    set({ activeFolder: folder, activeYear: year, activeSource: null, listFilters: [], activeTagId: null, selectedMessageUid: null, listCursorUid: null, selectedMessageUids: [], bulkSelectMode: false, mobilePanelView: "list" }),
  setActiveSource: (folder, source) =>
    set({ activeFolder: folder, activeYear: null, activeSource: source, listFilters: [], activeTagId: null, selectedMessageUid: null, listCursorUid: null, selectedMessageUids: [], bulkSelectMode: false, mobilePanelView: "list" }),
  toggleListFilter: (filter) =>
    set((s) => {
      const on = s.listFilters.includes(filter);
      const next = QUICK_FILTERS.filter((f) => (f === filter ? !on : s.listFilters.includes(f)));
      return { listFilters: next, selectedMessageUids: [], bulkSelectMode: false };
    }),
  setListFilters: (filters) =>
    set({ listFilters: QUICK_FILTERS.filter((f) => filters.includes(f)), selectedMessageUids: [], bulkSelectMode: false }),
  selectMessage: (uid, folder) => set({ ...(folder === undefined ? {} : { activeFolder: folder }), selectedMessageUid: uid, listCursorUid: null, selectedAutoOpened: false, mobilePanelView: uid !== null ? "reading" : "list", readingShowHeaders: false, moveMenuOpen: false, tagMenuOpen: false }),
  closeMessage: () =>
    set((s) => ({
      selectedMessageUid: null,
      listCursorUid: s.selectedMessageUid ?? s.listCursorUid,
      selectedAutoOpened: false,
      mobilePanelView: "list",
      readingShowHeaders: false,
      moveMenuOpen: false,
      tagMenuOpen: false,
    })),
  autoOpenMessage: (uid) => set({ selectedMessageUid: uid, listCursorUid: null, selectedAutoOpened: true, readingShowHeaders: false }),
  setSidebarWidth: (width) => {
    saveSettings({ sidebarWidth: width });
    set({ sidebarWidth: width });
  },
  setMessageListWidth: (width) => {
    saveSettings({ messageListWidth: width });
    set({ messageListWidth: width });
  },
  setChatListWidth: (width) => {
    saveSettings({ chatListWidth: width });
    set({ chatListWidth: width });
  },
  setChatThreadWidth: (width) => {
    saveSettings({ chatThreadWidth: width });
    set({ chatThreadWidth: width });
  },
  setTaskListsWidth: (width) => {
    saveSettings({ taskListsWidth: width });
    set({ taskListsWidth: width });
  },
  setFilesSidebarWidth: (width) => {
    saveSettings({ filesSidebarWidth: width });
    set({ filesSidebarWidth: width });
  },
  setFilesDetailWidth: (width) => {
    saveSettings({ filesDetailWidth: width });
    set({ filesDetailWidth: width });
  },
  setFilesShowDetails: (show) => {
    saveSettings({ filesShowDetails: show });
    set({ filesShowDetails: show });
  },
  setNotesSidebarWidth: (width) => {
    saveSettings({ notesSidebarWidth: width });
    set({ notesSidebarWidth: width });
  },
  setNotesInfoWidth: (width) => {
    saveSettings({ notesInfoWidth: width });
    set({ notesInfoWidth: width });
  },
  setNotesFullWidth: (full) => {
    saveSettings({ notesFullWidth: full });
    set({ notesFullWidth: full });
  },
  setNotesSidePanel: (open) => {
    saveSettings({ notesSidePanel: open });
    set({ notesSidePanel: open });
  },
  setTaskDetailWidth: (width) => {
    saveSettings({ taskDetailWidth: width });
    set({ taskDetailWidth: width });
  },
  setFilesView: (view) => {
    saveSettings({ filesView: view });
    set({ filesView: view });
  },
  setFilesPlaceView: (place, view) => {
    const views = { ...get().filesPlaceViews, [place]: view };
    saveSettings({ filesPlaceViews: views });
    set({ filesPlaceViews: views });
  },
  setTaskNotesRaw: (raw) => {
    saveSettings({ taskNotesRaw: raw });
    set({ taskNotesRaw: raw });
  },
  setMessageListHeight: (height) => {
    saveSettings({ messageListHeight: height });
    set({ messageListHeight: height });
  },
  setReadingPane: (position) => {
    const last = position === "off" ? undefined : position;
    saveSettings({ readingPane: position, ...(last ? { lastReadingPane: last } : {}) });
    set({ readingPane: position, ...(last ? { lastReadingPane: last } : {}) });
  },
  setConversationView: (on) => {
    saveSettings({ conversationView: on });
    set({ conversationView: on });
  },
  setMarkReadDelay: (seconds) => set({ markReadDelay: seconds }),
  setAfterDelete: (choice) => set({ afterDelete: choice }),
  setListAvatars: (phone, wide) => set({ listAvatarsPhone: phone, listAvatarsWide: wide }),
  setDensity: (density) => set({ density }),
  setTheme: (theme) => set({ theme }),
  // A selection belongs to the list it was made in: a new search, or going in
  // or out of the search results, ends it.
  setSearchQuery: (query) =>
    set((s) => (s.searchQuery === query ? {} : { searchQuery: query, selectedMessageUids: [], bulkSelectMode: false })),
  setSearchActive: (active) =>
    set((s) => (s.searchActive === active ? {} : { searchActive: active, selectedMessageUids: [], bulkSelectMode: false })),
  setMobileSearchOpen: (open) => set({ mobileSearchOpen: open }),
  clearSearch: () =>
    set((s) => ({
      searchQuery: "",
      searchActive: false,
      searchResultCount: null,
      ...(s.searchActive ? { selectedMessageUids: [], bulkSelectMode: false } : {}),
    })),
  // On a phone, Settings opens at its list of tabs.
  setViewMode: (mode) =>
    set((s) =>
      mode === "settings" && s.viewMode !== "settings" && isPhoneLayout()
        ? { viewMode: mode, settingsTab: "" }
        : { viewMode: mode },
    ),
  setSettingsTab: (tab) => set({ settingsTab: tab }),
  taskListId: readOpenTaskList(),
  taskId: null,
  makeTaskFor: null,
  setTaskSelection: (listId, taskId) => {
    rememberOpenTaskList(listId);
    set({ taskListId: listId, taskId });
  },
  chatRoomId: null,
  setChatRoom: (roomId) => set({ chatRoomId: roomId }),
  chatFocusEventId: null,
  setChatFocus: (eventId) => set({ chatFocusEventId: eventId }),
  boardInviteFocus: null,
  setBoardInviteFocus: (room) => set({ boardInviteFocus: room }),
  boardChangedFocus: null,
  setBoardChangedFocus: (listId) => set({ boardChangedFocus: listId }),
  contactId: null,
  setContact: (id, show = false) => set(show ? { contactId: id, viewMode: "contacts" } : { contactId: id }),
  sharedContacts: null,
  setSharedContacts: (shared) => set({ sharedContacts: shared }),
  filesPlace: null,
  setFilesPlace: (place, show = false) => set(show ? { filesPlace: place, viewMode: "files" } : { filesPlace: place }),
  notesPlace: null,
  setNotesPlace: (place, show = false) => set(show ? { notesPlace: place, viewMode: "notes" } : { notesPlace: place }),
  windowPlace: null,
  setWindowPlace: (place) =>
    set((s) =>
      s.windowPlace?.view === place?.view && s.windowPlace?.label === place?.label ? s : { windowPlace: place },
    ),
  chatSearchQuery: "",
  setChatSearchQuery: (query) => set({ chatSearchQuery: query }),
  globalSearchOpen: false,
  setGlobalSearchOpen: (open) => set({ globalSearchOpen: open }),
  searchSeed: null,
  setSearchSeed: (seed) => set({ searchSeed: seed }),
  filesFocus: null,
  setFilesFocus: (id) => set({ filesFocus: id }),
  setMakeTaskFor: (target) => set({ makeTaskFor: target }),
  toggleBulkSelect: (uid) =>
    set((state) => {
      const exists = state.selectedMessageUids.includes(uid);
      const next = exists
        ? state.selectedMessageUids.filter((id) => id !== uid)
        : [...state.selectedMessageUids, uid];
      return {
        selectedMessageUids: next,
        bulkSelectMode: next.length > 0 ? true : state.bulkSelectMode,
      };
    }),
  selectAllMessages: (uids) => set({ selectedMessageUids: uids, bulkSelectMode: true }),
  clearBulkSelection: () => set({ selectedMessageUids: [], bulkSelectMode: false }),
  setSelectAllMatching: (on) =>
    set((s) => ({ selectAllMatchingFor: on && s.selectedMessageUids.length > 0 ? s.selectedMessageUids : null })),
  setBulkSelectMode: (mode) =>
    set({ bulkSelectMode: mode, selectedMessageUids: mode ? [] : [] }),
  setShortcutsOpen: (open) => set({ shortcutsOpen: open }),
  setSnoozeMenuOpen: (open) => set({ snoozeMenuOpen: open }),
  setMoveMenuOpen: (open) => set({ moveMenuOpen: open }),
  setTagMenuOpen: (open) => set({ tagMenuOpen: open }),
  setShortcutPreset: (preset) => set({ shortcutPreset: preset }),
  setOutboxOpen: (open) => set({ outboxOpen: open }),
  setCommandPaletteOpen: (open) => set({ commandPaletteOpen: open }),
  setKeyboardNav: (active) => set({ keyboardNav: active }),
  setComposeFormat: (format) => set({ composeFormat: format }),
  setAnimationModeState: ({ storedMode, effectiveMode }) =>
    set({
      storedAnimationMode: storedMode,
      effectiveAnimationMode: effectiveMode,
    }),
  isAnimationOff: () => useUiStore.getState().effectiveAnimationMode === "off",
  setSearchSortOrder: (order) => set({ searchSortOrder: order }),
  setSearchResultCount: (count) => set({ searchResultCount: count }),
  setMobilePanelView: (view) => set({ mobilePanelView: view }),
  setReadingBodyMode: (mode) => set({ readingBodyMode: mode, readingShowHeaders: false }),
  toggleReadingBodyMode: () =>
    set((s) => ({ readingBodyMode: s.readingBodyMode === "html" ? "plain" : "html", readingShowHeaders: false })),
  toggleReadingShowHeaders: () =>
    set((s) => ({ readingShowHeaders: !s.readingShowHeaders })),
}));

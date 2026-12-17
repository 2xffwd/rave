/**
 * The settings: their tabs (grouped as in the settings sidebar), the links that
 * moved, and a declarative index of the settings that the search in Settings
 * finds. Each indexed setting names the tab it lives on and the id of its row,
 * which the tab's component puts on that row so a search result can scroll to it.
 *
 * Labels, descriptions and search keywords are in the messages files
 * (settings.groups, settings.tabs, settings.index.<key>), read when asked for,
 * so they follow the language. Keep the index labels the same as the row
 * labels in the components. Search matches the language shown and English.
 */
import { translate } from "@/lib/i18n";
import { EN_MESSAGES } from "@/lib/i18n/messages";
import { getI18nState } from "@/lib/i18n/runtime";

export type SettingsTabId =
  | "appearance"
  | "reading"
  | "composing"
  | "mobile"
  | "search"
  | "notifications"
  | "accounts"
  | "templates"
  | "tags"
  | "filters"
  | "vacation"
  | "calendars"
  | "contacts"
  | "chat"
  | "notes"
  | "signin"
  | "security"
  | "agents"
  | "webhooks"
  | "pgp"
  | "status"
  | "users"
  | "about";

/**
 * Server features a tab or setting needs (see /api/health capabilities).
 * "admin" also needs the signed-in account to be an administrator.
 */
/** "browser": not in the Android app (it has settings of its own there). */
/** "chat": chat is set up on this server (GET /api/chat/state). */
/** "webhooks": outgoing webhooks are on (not in the demo, nor with WEBHOOKS_ENABLED=false). */
/** "files_webdav": Files over WebDAV (FILES_ENABLED, not in the demo). */
/** "notebook": Notes (NOTES_ENABLED, not in the demo). */
export type SettingsRequirement = "pgp" | "password_change" | "fetch_accounts" | "identity_smtp" | "admin" | "browser" | "mcp" | "chat" | "webhooks" | "files_webdav" | "notebook";

export type SettingsGroupId = "myAccount" | "general" | "mail" | "calendar" | "contacts" | "chat" | "notes" | "server" | "admin" | "help";

export interface SettingsTab {
  id: SettingsTabId;
  label: string;
  requires?: SettingsRequirement;
}

export interface SettingsGroup {
  id: SettingsGroupId;
  label: string;
  tabs: SettingsTab[];
}

type TabDef = Omit<SettingsTab, "label">;

const GROUPS: { id: SettingsGroupId; tabs: TabDef[] }[] = [
  {
    // Everything about you: your accounts (the mailbox you sign in to, your
    // other accounts and the servers mail goes out through, with every
    // address), how you sign in.
    id: "myAccount",
    tabs: [
      { id: "accounts" },
      { id: "signin" },
      { id: "security" },
      // AI agents (MCP): off with MCP_ENABLED=false; locked in the demo.
      { id: "agents", requires: "mcp" },
      // Webhooks: Home Assistant, n8n and agent runners hear of new mail and chat messages.
      { id: "webhooks", requires: "webhooks" },
      { id: "pgp", requires: "pgp" },
    ],
  },
  {
    id: "general",
    tabs: [
      { id: "appearance" },
      { id: "reading" },
      { id: "composing" },
      { id: "mobile" },
      { id: "search" },
      { id: "notifications" },
    ],
  },
  {
    id: "mail",
    tabs: [{ id: "templates" }, { id: "tags" }, { id: "filters" }, { id: "vacation" }],
  },
  {
    id: "calendar",
    tabs: [{ id: "calendars" }],
  },
  {
    // How contacts are compared (duplicates); their address books are under Accounts.
    id: "contacts",
    tabs: [{ id: "contacts" }],
  },
  {
    // Only where the server has chat (Matrix and its bridges).
    id: "chat",
    tabs: [{ id: "chat", requires: "chat" }],
  },
  {
    // Notes: importing from Trilium and exporting as Markdown (only where Notes are on).
    id: "notes",
    tabs: [{ id: "notes", requires: "notebook" }],
  },
  {
    // About the install, not about you.
    id: "server",
    tabs: [{ id: "status" }],
  },
  {
    // Only for administrators (RAVE_ADMINS) on a server with a user directory.
    id: "admin",
    tabs: [{ id: "users", requires: "admin" }],
  },
  {
    // About Rave itself: version, docs, where to report, credits. Last, for everyone.
    id: "help",
    tabs: [{ id: "about" }],
  },
];

const tabWithLabel = (tab: TabDef): SettingsTab => ({ ...tab, label: translate("settings.tabs")(tab.id) });

/** The groups and tabs, labelled in the language shown. */
export function settingsGroups(): SettingsGroup[] {
  const t = translate("settings.groups");
  return GROUPS.map((g) => ({ id: g.id, label: t(g.id), tabs: g.tabs.map(tabWithLabel) }));
}

export const DEFAULT_SETTINGS_TAB: SettingsTabId = "appearance";

/** Tabs that were renamed or split: old #/settings/<tab> links land here. */
export const LEGACY_SETTINGS_TABS: Record<string, SettingsTabId> = {
  display: "appearance",
  // Identities, Other accounts, the Google accounts, then Mailbox and
  // Connected accounts all became Accounts (straight there, no chains); the
  // Account tab (Rave sign-ins) became Sign-in.
  identities: "accounts",
  otherAccounts: "accounts",
  mailbox: "accounts",
  connected: "accounts",
  account: "signin",
};

const ALL_TABS: TabDef[] = GROUPS.flatMap((g) => g.tabs);

/** A tab, labelled in the language shown. */
export function settingsTab(id: string): SettingsTab | undefined {
  const tab = ALL_TABS.find((t) => t.id === id);
  return tab && tabWithLabel(tab);
}

/** A tab id from a URL, with moved tabs mapped to where they went. */
export function normalizeSettingsTab(tab: string | null | undefined): string | null {
  if (!tab) return null;
  return LEGACY_SETTINGS_TABS[tab] ?? tab;
}

/** The groups with the tabs this server offers. */
export function availableGroups(has: (r: SettingsRequirement) => boolean): SettingsGroup[] {
  return settingsGroups().map((g) => ({ ...g, tabs: g.tabs.filter((t) => !t.requires || has(t.requires)) })).filter(
    (g) => g.tabs.length > 0,
  );
}

/** Keys of settings.index in the messages: label, description, keywords. */
type IndexKey = keyof (typeof EN_MESSAGES)["settings"]["index"];

interface IndexDef {
  tab: SettingsTabId;
  /** Id of the setting's row (scrolled to and highlighted). */
  id: string;
  key: IndexKey;
  requires?: SettingsRequirement;
}

export interface SettingsEntry extends IndexDef {
  label: string;
  description?: string;
  /** Other words people search for. */
  keywords?: string[];
}

export const SETTINGS_INDEX: IndexDef[] = [
  // Appearance
  { tab: "appearance", id: "setting-theme", key: "theme" },
  { tab: "appearance", id: "setting-palette", key: "palette" },
  { tab: "appearance", id: "setting-density", key: "density" },
  { tab: "appearance", id: "setting-reading-buttons", key: "readingButtons" },
  { tab: "appearance", id: "setting-animations", key: "animations" },
  { tab: "appearance", id: "setting-language", key: "language" },
  { tab: "appearance", id: "setting-date-format", key: "dateFormat" },
  // Reading
  { tab: "reading", id: "setting-reading-pane", key: "readingPane" },
  { tab: "reading", id: "setting-conversation-view", key: "conversationView" },
  { tab: "reading", id: "setting-archive-by-year", key: "archiveByYear" },
  { tab: "reading", id: "setting-inbox-by-account", key: "inboxByAccount" },
  { tab: "reading", id: "setting-account-dots", key: "accountDots" },
  { tab: "reading", id: "setting-darken-light-emails", key: "darkenLightEmails" },
  { tab: "reading", id: "setting-mark-read", key: "markRead" },
  { tab: "reading", id: "setting-after-delete", key: "afterDelete" },
  { tab: "reading", id: "setting-quick-filters", key: "quickFilters" },
  { tab: "reading", id: "setting-sender-images", key: "senderImages" },
  { tab: "reading", id: "setting-list-avatars", key: "listAvatars" },
  { tab: "reading", id: "setting-remote-images", key: "remoteImages" },
  // Composing
  { tab: "composing", id: "setting-compose-format", key: "composeFormat" },
  { tab: "composing", id: "setting-undo-send", key: "undoSend" },
  { tab: "composing", id: "setting-inserted-images", key: "insertedImages" },
  // Mobile
  { tab: "mobile", id: "setting-swipe-list", key: "swipeList" },
  { tab: "mobile", id: "setting-swipe-reader", key: "swipeReader" },
  { tab: "mobile", id: "setting-mobile-nav", key: "mobileNav" },
  { tab: "mobile", id: "setting-mobile-compose", key: "mobileCompose" },
  // Search
  { tab: "search", id: "setting-search-indexing", key: "searchIndexing" },
  // Notifications
  { tab: "notifications", id: "setting-notifications", key: "notifications" },
  { tab: "notifications", id: "setting-notifications-this-device", key: "notificationsThisDevice", requires: "browser" },
  { tab: "notifications", id: "setting-notification-sound", key: "notificationSound" },
  { tab: "notifications", id: "setting-notification-pictures", key: "notificationPictures" },
  { tab: "notifications", id: "setting-notify-folders", key: "notifyFolders" },
  { tab: "notifications", id: "setting-quiet-hours", key: "quietHours" },
  { tab: "notifications", id: "setting-test-notification", key: "testNotification" },
  // Reading (keyboard)
  { tab: "reading", id: "setting-shortcut-set", key: "shortcutSet" },
  { tab: "reading", id: "setting-shortcuts", key: "shortcuts" },
  // Accounts
  { tab: "accounts", id: "setting-accounts-overview", key: "accountsOverview" },
  { tab: "accounts", id: "setting-accounts-overview", key: "identities" },
  { tab: "accounts", id: "setting-accounts-overview", key: "signatures" },
  { tab: "accounts", id: "setting-accounts-overview", key: "replyTo" },
  { tab: "accounts", id: "setting-accounts-overview", key: "sendThrough", requires: "identity_smtp" },
  { tab: "accounts", id: "setting-mailbox", key: "mailbox" },
  { tab: "accounts", id: "setting-auto-empty", key: "autoEmpty" },
  { tab: "accounts", id: "setting-connected-accounts", key: "connectedAccounts" },
  { tab: "accounts", id: "setting-connected-accounts", key: "addAccount" },
  { tab: "accounts", id: "setting-connected-accounts", key: "otherAccounts", requires: "fetch_accounts" },
  { tab: "accounts", id: "setting-connected-accounts", key: "accountSmtp", requires: "identity_smtp" },
  { tab: "accounts", id: "setting-connected-accounts", key: "deliverFolder", requires: "fetch_accounts" },
  { tab: "accounts", id: "setting-connected-accounts", key: "googleCalendars" },
  { tab: "accounts", id: "setting-outgoing-servers", key: "outgoingServers", requires: "identity_smtp" },
  // Mail
  { tab: "templates", id: "setting-templates", key: "templates" },
  { tab: "tags", id: "setting-tags", key: "tags" },
  { tab: "tags", id: "setting-tags", key: "tagsSidebar" },
  { tab: "tags", id: "setting-archive-as-tags", key: "archiveAsTags" },
  { tab: "filters", id: "setting-filters", key: "filters" },
  { tab: "filters", id: "setting-filter-suggestions", key: "filterSuggestions" },
  { tab: "vacation", id: "setting-vacation", key: "vacation" },
  // Calendar
  { tab: "calendars", id: "setting-week-start", key: "weekStart" },
  { tab: "calendars", id: "setting-week-numbers", key: "weekNumbers" },
  // Contacts
  { tab: "contacts", id: "setting-phone-country", key: "phoneCountry" },
  // Chat
  { tab: "notes", id: "setting-notes-import", key: "notesImport", requires: "notebook" },
  { tab: "notes", id: "setting-notes-export", key: "notesExport", requires: "notebook" },
  { tab: "chat", id: "setting-chat", key: "chat", requires: "chat" },
  { tab: "chat", id: "setting-chat-networks", key: "chatNetworks", requires: "chat" },
  { tab: "chat", id: "setting-chat-layout", key: "chatLayout", requires: "chat" },
  { tab: "chat", id: "setting-chat-typing", key: "chatTyping", requires: "chat" },
  { tab: "chat", id: "setting-chat-notifications", key: "chatNotifications", requires: "chat" },
  { tab: "chat", id: "setting-chat-search", key: "chatSearch", requires: "chat" },
  { tab: "chat", id: "setting-chat-keep-deleted", key: "chatKeepDeleted", requires: "chat" },
  // Security and status
  { tab: "signin", id: "setting-accounts", key: "accounts" },
  { tab: "signin", id: "setting-sign-out", key: "signOut" },
  { tab: "security", id: "setting-password", key: "password", requires: "password_change" },
  { tab: "security", id: "setting-authenticator", key: "authenticator" },
  { tab: "security", id: "setting-passkeys", key: "passkeys" },
  { tab: "security", id: "setting-second-factor-passkeys", key: "secondFactorPasskeys" },
  { tab: "security", id: "setting-sessions", key: "sessions" },
  { tab: "security", id: "setting-push-devices", key: "pushDevices" },
  { tab: "security", id: "setting-app-tokens", key: "appTokens" },
  { tab: "security", id: "setting-files-webdav", key: "filesWebdav", requires: "files_webdav" },
  { tab: "agents", id: "setting-mcp", key: "mcp", requires: "mcp" },
  { tab: "webhooks", id: "setting-webhooks", key: "webhooks", requires: "webhooks" },
  { tab: "pgp", id: "setting-pgp-keys", key: "pgpKeys", requires: "pgp" },
  { tab: "status", id: "setting-sync-status", key: "syncStatus" },
  { tab: "status", id: "setting-storage", key: "storage" },
  { tab: "status", id: "setting-rebuild-index", key: "rebuildIndex" },
  { tab: "status", id: "setting-clear-cache", key: "clearCache" },
  { tab: "status", id: "setting-version", key: "version" },
  // Administration
  { tab: "users", id: "setting-admin-users", key: "adminUsers", requires: "admin" },
  { tab: "users", id: "setting-admin-users", key: "adminAddUser", requires: "admin" },
  { tab: "users", id: "setting-admin-log", key: "adminLog", requires: "admin" },
  // About
  { tab: "about", id: "setting-about", key: "about" },
  // Not in the Android app (Google Play payments policy; see AboutSettings).
  { tab: "about", id: "setting-about-sponsor", key: "sponsor", requires: "browser" },
  { tab: "about", id: "setting-about-license", key: "license" },
];

type IndexText = { label: string; description?: string; keywords?: string };

const splitKeywords = (s: string | undefined) => (s ?? "").split(",").map((k) => k.trim()).filter(Boolean);

/** An indexed setting with its texts in the language shown. */
export function settingsEntry(def: IndexDef): SettingsEntry {
  const text = (getI18nState().messages.settings.index as Record<IndexKey, IndexText>)[def.key];
  return { ...def, label: text.label, description: text.description, keywords: splitKeywords(text.keywords) };
}

/** Lower case, accents kept apart so "morkt" also finds "mörkt". */
const fold = (s: string) => s.toLowerCase().normalize("NFD").replace(/\p{M}/gu, "");
const words = (s: string) => fold(s).split(/[^\p{L}\p{N}]+/u).filter(Boolean);

/**
 * Settings matching a search: every word typed must start a word of the
 * setting's label, description, keywords or tab name, in the language shown
 * (or English, so "dark" still finds Theme in Swedish). The best matches (by
 * the label) come first.
 */
export function searchSettings(query: string, has: (r: SettingsRequirement) => boolean = () => true): SettingsEntry[] {
  const terms = words(query);
  if (terms.length === 0) return [];
  const english = EN_MESSAGES.settings.index as Record<IndexKey, IndexText>;
  const scored: { entry: SettingsEntry; score: number; order: number }[] = [];
  SETTINGS_INDEX.forEach((def, order) => {
    if (def.requires && !has(def.requires)) return;
    const tab = settingsTab(def.tab);
    if (tab?.requires && !has(tab.requires)) return;
    const entry = settingsEntry(def);
    const en = english[def.key];
    const label = words(entry.label);
    const keywords = [...(entry.keywords ?? []), ...splitKeywords(en.keywords), en.label].flatMap(words);
    const rest = [
      ...words(entry.description ?? ""),
      ...words(tab?.label ?? ""),
      ...words(en.description ?? ""),
      ...words(EN_MESSAGES.settings.tabs[def.tab]),
    ];
    let score = 0;
    for (const term of terms) {
      // In the label and one of its keywords as well: ahead of a label that only has the word
      // ("konto" finds Connected accounts before "Visa inkorgen per konto").
      if (label.some((w) => w.startsWith(term))) score += (label[0].startsWith(term) ? 4 : 3) + (keywords.includes(term) ? 0.5 : 0);
      else if (keywords.some((w) => w === term)) score += 2.5;
      else if (keywords.some((w) => w.startsWith(term))) score += 2;
      else if (rest.some((w) => w.startsWith(term))) score += 1;
      else return;
    }
    scored.push({ entry, score, order });
  });
  return scored.sort((a, b) => b.score - a.score || a.order - b.order).map((s) => s.entry);
}

"use client";

import { useEffect, useCallback, useMemo, useRef } from "react";
import { useUiStore } from "@/stores/useUiStore";
import { useUpdateFlags, useMessages } from "@/hooks/useMessages";
import { messageSelectionKey, selectsAcrossFolders } from "@/lib/messageSelection";
import { useTagMessages } from "@/hooks/useTags";
import { useSearch } from "@/hooks/useSearch";
import { useListScope } from "@/hooks/useFolderSources";
import { useReplyToOpenMessage } from "@/hooks/useReplyToOpenMessage";
import { isValidCommittedSearch, normalizeSearchQuery } from "@/lib/search-parser";
import type { MessageHeader } from "@/types/message";
import { useComposeStore } from "@/stores/useComposeStore";
import { createMatcher, isMacPlatform, isTypingTarget } from "@/lib/shortcuts/engine";
import { ALLOWED_WHILE_TYPING, NOTES_ONLY, resolveBindings, type ShortcutAction } from "@/lib/shortcuts/presets";
import { runLastUndo, runShortcutHandler } from "@/lib/shortcuts/handlers";
import { snoozedFolderName } from "@/lib/snoozedFolder";
import { focusMailSearch } from "@/lib/crossView";
import { useConversationRowsStore } from "@/stores/useConversationRowsStore";

/** Focus the settings search on screen; on a phone's tab page, go to the list first. */
function focusSettingsSearch() {
  const visible = () =>
    Array.from(document.querySelectorAll<HTMLInputElement>("[data-settings-search]")).find((el) => el.offsetParent !== null);
  const input = visible();
  if (input) {
    input.focus();
    input.select();
    return;
  }
  useUiStore.getState().setSettingsTab("");
  setTimeout(() => visible()?.focus(), 50);
}

const hasFlag = (m: { flags: string }, flag: string) => m.flags.includes(flag);

/** A focused control that Enter or Space presses (a button, a link, a menu item). */
function isPressable(el: Element | null): boolean {
  if (!el || el === document.body) return false;
  return !!el.closest("button, a[href], summary, [role=button], [role=link], [role=menuitem], [role=option], [role=tab], [role=checkbox], [role=switch]");
}

/** Actions on the open message or the list only make sense in the mail view. */
const MAIL_ONLY = new Set<ShortcutAction>([
  "reply", "replyAll", "forward", "next", "prev", "nextInThread", "prevInThread", "open", "archive",
  "archivePrev", "archiveNext", "delete", "spam", "star", "markRead", "markUnread", "toggleRead",
  "moveTo", "label", "snooze", "mute", "makeTask", "select", "selectAll", "selectNone", "selectRead", "selectUnread",
  "selectStarred", "selectUnstarred",
]);

/** While messages are selected, these act on the selection instead of the open message. */
const BULK_ACTIONS = new Set<ShortcutAction>(["archive", "delete", "star", "markRead", "markUnread", "moveTo", "label", "snooze", "mute"]);

type Target = { folder: string; uid: number };

/**
 * The app's keyboard shortcuts: one keydown handler, driven by the shortcut
 * set chosen in Settings → Reading (lib/shortcuts/presets.ts). Keys for what
 * an action bar does run that bar's own code (lib/shortcuts/handlers.ts).
 */
export function useKeyboardShortcuts() {
  const preset = useUiStore((s) => s.shortcutPreset);
  const activeFolder = useUiStore((s) => s.activeFolder);
  const scope = useListScope();
  const activeTagId = useUiStore((s) => s.activeTagId);
  const { data: tagData } = useTagMessages(activeTagId);
  const selectedMessageUid = useUiStore((s) => s.selectedMessageUid);
  const listCursorUid = useUiStore((s) => s.listCursorUid);
  const selectMessage = useUiStore((s) => s.selectMessage);
  const setActiveFolder = useUiStore((s) => s.setActiveFolder);
  const searchActive = useUiStore((s) => s.searchActive);
  const searchQuery = useUiStore((s) => s.searchQuery);
  const searchSortOrder = useUiStore((s) => s.searchSortOrder);

  const updateFlags = useUpdateFlags();
  const { data, isPlaceholderData } = useMessages(activeFolder, scope);
  const reply = useReplyToOpenMessage();

  const hasActiveSearch = searchActive && isValidCommittedSearch(normalizeSearchQuery(searchQuery));

  const { data: searchData } = useSearch(hasActiveSearch ? searchQuery : "", undefined, searchSortOrder);
  const searchResults = useMemo(() => searchData?.pages.flatMap((p) => p.results) ?? [], [searchData?.pages]);
  const folderMessages = useMemo(() => {
    if (activeTagId) return tagData?.messages ?? [];
    return isPlaceholderData ? [] : (data?.pages.flatMap((page) => page.messages) ?? []);
  }, [activeTagId, tagData, data?.pages, isPlaceholderData]);

  const selectSearchResult = useCallback(
    (result: Target) => {
      // A selection in the results stays (its keys carry each hit's folder).
      const kept = useUiStore.getState().selectedMessageUids;
      setActiveFolder(result.folder);
      if (kept.length > 0) useUiStore.getState().selectAllMessages(kept);
      selectMessage(result.uid);
      (document.activeElement as HTMLElement)?.blur?.();
      useUiStore.getState().setKeyboardNav(true);
    },
    [setActiveFolder, selectMessage],
  );

  /**
   * The message after / before the open one in the list on screen (search
   * results or the folder), or after / before the list's cursor when the
   * message was closed. With neither: the first (next) or, in search
   * results, the last (previous); in a folder the first either way.
   * In conversation view the folder's order is the list's lines
   * (useConversationRowsStore): an expanded conversation's messages are
   * stepped through one by one; in the search results likewise the
   * messages of the open message's conversation listed under its hit (when
   * the open message is no hit), from SearchResults.
   */
  const neighbour = useCallback(
    (direction: "next" | "prev"): Target | null => {
      const anchor = selectedMessageUid ?? listCursorUid;
      if (hasActiveSearch) {
        const { searchOrder, searchOrderAt } = useConversationRowsStore.getState();
        if (searchOrder && searchOrder.length > 0) {
          let i = anchor === null ? -1 : searchOrder.findIndex((r) => r.folder === activeFolder && r.uid === anchor);
          if (i === -1 && anchor !== null) i = searchOrderAt;
          if (i !== -1) return searchOrder[direction === "next" ? i + 1 : i - 1] ?? null;
        }
        if (searchResults.length === 0) return null;
        const i =
          anchor === null
            ? -1
            : searchResults.findIndex((r) => r.folder_name === activeFolder && r.uid === anchor);
        const r =
          i === -1
            ? direction === "next"
              ? searchResults[0]
              : searchResults[searchResults.length - 1]
            : searchResults[direction === "next" ? i + 1 : i - 1];
        return r ? { folder: r.folder_name, uid: r.uid } : null;
      }
      const { order, orderAt } = useConversationRowsStore.getState();
      if (order && !activeTagId) {
        if (order.length === 0) return null;
        let i = anchor === null ? -1 : order.findIndex((r) => r.folder === activeFolder && r.uid === anchor);
        // A message shown by its conversation's (collapsed) row.
        if (i === -1 && anchor !== null) i = orderAt;
        if (i === -1) return order[0];
        return order[direction === "next" ? i + 1 : i - 1] ?? null;
      }
      if (folderMessages.length === 0) return null;
      const i = anchor === null ? -1 : folderMessages.findIndex((m) => m.uid === anchor && m.folder_name === activeFolder);
      if (i === -1) return { folder: folderMessages[0].folder_name, uid: folderMessages[0].uid };
      const m = folderMessages[direction === "next" ? i + 1 : i - 1];
      return m ? { folder: m.folder_name, uid: m.uid } : null;
    },
    [hasActiveSearch, searchResults, folderMessages, selectedMessageUid, listCursorUid, activeFolder, activeTagId],
  );

  const goTo = useCallback(
    (target: Target | null) => {
      if (!target) return;
      if (hasActiveSearch) {
        // A hit, or a message listed under one (useConversationRowsStore.searchOrder).
        const onScreen =
          searchResults.some((x) => x.folder_name === target.folder && x.uid === target.uid) ||
          !!useConversationRowsStore.getState().searchOrder?.some((x) => x.folder === target.folder && x.uid === target.uid);
        if (onScreen) selectSearchResult(target);
        return;
      }
      if (activeTagId) selectMessage(target.uid, target.folder);
      else selectMessage(target.uid);
      (document.activeElement as HTMLElement)?.blur?.();
      useUiStore.getState().setKeyboardNav(true);
    },
    [hasActiveSearch, searchResults, selectSearchResult, selectMessage, activeTagId],
  );

  // What the handler reads, current when the key is pressed.
  const current = { activeFolder, selectedMessageUid, folderMessages, searchResults, hasActiveSearch, neighbour, goTo, reply, updateFlags };
  const state = useRef(current);
  useEffect(() => {
    state.current = current;
  });

  const matcher = useMemo(
    () => createMatcher(resolveBindings(preset), { allowWhileTyping: ALLOWED_WHILE_TYPING }),
    [preset],
  );

  useEffect(() => {
    function setFlag(uid: number, flag: string, add: boolean) {
      const { updateFlags, activeFolder } = state.current;
      updateFlags.mutate({ folder: activeFolder, uid, flags: [flag], add });
    }

    function goFolder(folder: string) {
      const ui = useUiStore.getState();
      ui.setViewMode("mail");
      ui.setActiveFolder(folder);
    }

    /** Select the rows on screen that match: the search results while searching, else the list. */
    function selectWhere(pred: (m: { flags: string }) => boolean) {
      const ui = useUiStore.getState();
      const { hasActiveSearch, searchResults, folderMessages } = state.current;
      const rows: Pick<MessageHeader, "uid" | "folder_name" | "flags">[] = hasActiveSearch ? searchResults : folderMessages;
      const uids = rows.filter(pred).map((m) => messageSelectionKey(m, selectsAcrossFolders(ui)));
      if (uids.length) ui.selectAllMessages(uids);
      else ui.clearBulkSelection();
    }

    /** Carry out an action; false when it did nothing (the key then keeps its usual meaning). */
    function run(action: ShortcutAction): boolean {
      const ui = useUiStore.getState();
      const { activeFolder, selectedMessageUid: uid, folderMessages, searchResults, hasActiveSearch, neighbour, goTo, reply } = state.current;
      if (MAIL_ONLY.has(action) && ui.viewMode !== "mail") return false;
      if (NOTES_ONLY.has(action)) {
        if (ui.viewMode !== "notes") return false;
        // ⌥+←/→ moves by word in a text field on a Mac: it keeps doing that there.
        if ((action === "noteTabNext" || action === "noteTabPrev") && isMacPlatform() && isTypingTarget(document.activeElement)) return false;
        return runShortcutHandler("notes", action);
      }

      if (BULK_ACTIONS.has(action) && ui.selectedMessageUids.length > 0) {
        return runShortcutHandler("bulk", action);
      }

      switch (action) {
        case "help":
          ui.setShortcutsOpen(true);
          return true;
        case "commandPalette":
          ui.setCommandPaletteOpen(true);
          return true;
        case "globalSearch":
          ui.setGlobalSearchOpen(true);
          return true;
        case "search":
          // In Settings the mail search is not on screen; the settings search is.
          if (ui.viewMode === "settings") {
            focusSettingsSearch();
            return true;
          }
          // The mail search, from any other view too (lib/crossView switches to Mail first).
          void focusMailSearch();
          return true;
        case "compose":
          useComposeStore.getState().openCompose();
          return true;
        case "undo":
          return runLastUndo();

        case "goInbox":
          goFolder("INBOX");
          return true;
        case "goSent":
          goFolder("Sent");
          return true;
        case "goDrafts":
          goFolder("Drafts");
          return true;
        case "goArchive":
          goFolder("Archive");
          return true;
        case "goSnoozed":
          goFolder(snoozedFolderName());
          return true;
        case "goMail":
          ui.setViewMode("mail");
          return true;
        case "goStarred":
          // Starred mail of every folder, like Gmail's Starred: a search.
          ui.setViewMode("mail");
          ui.setActiveTag(null);
          ui.setSearchQuery("is:starred");
          ui.setSearchActive(true);
          ui.setMobileSearchOpen(true);
          ui.setMobilePanelView("list");
          return true;
        case "goContacts":
          ui.setViewMode("contacts");
          return true;
        case "goCalendar":
          ui.setViewMode("calendar");
          return true;

        case "next":
        case "prev": {
          const target = neighbour(action);
          goTo(target);
          return target !== null;
        }
        case "open":
          if (uid === null) {
            // The row under the list's cursor (a message just closed), else the first.
            const cursor = ui.listCursorUid;
            const order = useConversationRowsStore.getState().order;
            const onScreen = (u: number) =>
              hasActiveSearch
                ? searchResults.some((r) => r.folder_name === activeFolder && r.uid === u) ||
                  !!useConversationRowsStore.getState().searchOrder?.some((r) => r.folder === activeFolder && r.uid === u)
                : folderMessages.some((m) => m.uid === u && m.folder_name === activeFolder) ||
                  (!!order && order.some((r) => r.folder === activeFolder && r.uid === u));
            if (cursor !== null && onScreen(cursor)) {
              goTo({ folder: activeFolder, uid: cursor });
              return true;
            }
            const first = neighbour("next");
            goTo(first);
            return first !== null;
          }
          // Picked by the user: a message shown automatically now counts as opened.
          ui.selectMessage(uid);
          return true;
        case "backToList":
          // Without a reading pane the open message covers the list (or the
          // search results): back to them first. Closing a message leaves the
          // list's cursor on its row (Gmail's u), and clearing the search keeps
          // the open message open, so the folder list comes back at it.
          if (uid !== null && ui.readingPane === "off") ui.closeMessage();
          else if (ui.searchActive) ui.clearSearch();
          else if (uid !== null) ui.closeMessage();
          else return false;
          return true;

        case "selectAll":
          selectWhere(() => true);
          return true;
        case "selectNone":
          ui.clearBulkSelection();
          return true;
        case "selectRead":
          selectWhere((m) => hasFlag(m, "\\Seen"));
          return true;
        case "selectUnread":
          selectWhere((m) => !hasFlag(m, "\\Seen"));
          return true;
        case "selectStarred":
          selectWhere((m) => hasFlag(m, "\\Flagged"));
          return true;
        case "selectUnstarred":
          selectWhere((m) => !hasFlag(m, "\\Flagged"));
          return true;
        default:
          break;
      }

      // The rest act on the open message.
      if (uid === null) return false;
      const row = folderMessages.find((m) => m.uid === uid && m.folder_name === activeFolder);

      switch (action) {
        case "reply":
          if (runShortcutHandler("reader", "reply")) return true;
          reply?.();
          return !!reply;
        case "makeTask":
        case "mute":
        case "replyAll":
        case "forward":
        case "archive":
        case "delete":
        case "spam":
          return runShortcutHandler("reader", action);
        case "archivePrev":
        case "archiveNext": {
          // Gmail: archive, then on to the newer ([) or older (]) conversation.
          const target = neighbour(action === "archiveNext" ? "next" : "prev");
          if (!runShortcutHandler("reader", "archive")) return false;
          if (target) goTo(target);
          return true;
        }
        case "nextInThread":
        case "prevInThread":
          return runShortcutHandler("thread", action);
        case "star":
          if (runShortcutHandler("reader", "star")) return true;
          if (row) setFlag(uid, "\\Flagged", !hasFlag(row, "\\Flagged"));
          return !!row;
        case "markRead":
          setFlag(uid, "\\Seen", true);
          return true;
        case "markUnread":
          setFlag(uid, "\\Seen", false);
          return true;
        case "toggleRead":
          if (row) setFlag(uid, "\\Seen", !hasFlag(row, "\\Seen"));
          return !!row;
        case "moveTo":
          ui.setMoveMenuOpen(true);
          return true;
        case "label":
          ui.setTagMenuOpen(true);
          return true;
        case "snooze":
          if (activeFolder === "Trash") return false;
          ui.setSnoozeMenuOpen(true);
          return true;
        case "select":
          ui.toggleBulkSelect(messageSelectionKey({ uid, folder_name: activeFolder }, selectsAcrossFolders(ui)));
          return true;
        default:
          return false;
      }
    }

    function handleKeyDown(e: KeyboardEvent) {
      if (e.defaultPrevented) return;
      const ui = useUiStore.getState();
      const searchInput = document.querySelector("[data-search-input]") as HTMLInputElement | null;
      const inSearchField = !!searchInput && document.activeElement === searchInput;
      const hasActiveSearch = ui.searchActive && isValidCommittedSearch(normalizeSearchQuery(ui.searchQuery));

      // Arrow keys leave the search field for the results.
      if (hasActiveSearch && inSearchField && (e.key === "ArrowDown" || e.key === "ArrowUp")) {
        searchInput.blur();
      }

      // Ctrl/⌘+A in search results selects the search text (Rave's own), unless
      // the shortcut set selects all with it (Outlook, Thunderbird): then it
      // selects the results, as in a folder, outside the search field.
      const ctrlASelectsAll = !inSearchField && !!resolveBindings(ui.shortcutPreset).selectAll?.includes("Ctrl+a");
      if ((e.metaKey || e.ctrlKey) && !e.altKey && !e.shiftKey && e.key === "a" && ui.searchActive && searchInput && !ctrlASelectsAll) {
        e.preventDefault();
        searchInput.focus();
        searchInput.select();
        return;
      }

      // The shortcut list, the command palette and the global search take the keys while open,
      // and an attachment preview: arrows page through it or scroll a PDF,
      // not the list behind it (also with the focus out of it, after a click
      // into a PDF).
      if (ui.shortcutsOpen || ui.commandPaletteOpen || ui.globalSearchOpen) return;
      if (document.querySelector("[data-attachment-preview]")) return;
      // Enter and Space on a focused button or link press it.
      if ((e.key === "Enter" || e.key === " ") && isPressable(document.activeElement)) return;

      const result = matcher.match(e, isTypingTarget(document.activeElement));
      if (result.kind === "pending") {
        e.preventDefault();
        return;
      }
      if (result.kind === "action" && run(result.action)) e.preventDefault();
    }

    document.addEventListener("keydown", handleKeyDown);
    return () => {
      document.removeEventListener("keydown", handleKeyDown);
      matcher.reset();
    };
  }, [matcher]);
}

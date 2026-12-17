"use client";

import { useEffect } from "react";
import { useUiStore, type UiState } from "@/stores/useUiStore";
import { hashToView, viewToHash, type UrlView } from "@/lib/urlState";

function currentView(s: UiState): UrlView {
  return {
    viewMode: s.viewMode,
    folder: s.activeFolder,
    year: s.activeYear,
    source: s.activeSource,
    filters: s.listFilters,
    tagId: s.activeTagId,
    uid: s.selectedMessageUid,
    query: s.searchActive && s.searchQuery ? s.searchQuery : null,
    settingsTab: s.settingsTab,
    taskListId: s.taskListId,
    taskId: s.taskId,
    chatRoomId: s.chatRoomId,
    contactId: s.contactId,
    filesPlace: s.filesPlace,
    notesPlace: s.notesPlace,
  };
}

/**
 * Apply the view in the current URL hash to the store, if it holds one. The start page
 * calls this before redirecting to /mail: the store survives the client-side redirect,
 * so the view is right even before the new URL (with its hash) is in place.
 */
export function applyViewFromHash(): void {
  const v = hashToView(window.location.hash);
  if (v) applyView(v);
}

/** Put the store into the state described by the URL. */
function applyView(v: UrlView) {
  const s = useUiStore.getState();
  if (v.viewMode !== s.viewMode) s.setViewMode(v.viewMode);
  if (v.viewMode === "settings") {
    // No tab: the list of tabs (phones), or the first tab.
    const tab = v.settingsTab ?? "";
    if (tab !== s.settingsTab) s.setSettingsTab(tab);
    return;
  }
  if (v.viewMode === "tasks") {
    if (v.taskListId !== s.taskListId || v.taskId !== s.taskId) s.setTaskSelection(v.taskListId, v.taskId);
    return;
  }
  if (v.viewMode === "files") {
    if (v.filesPlace !== s.filesPlace) s.setFilesPlace(v.filesPlace);
    return;
  }
  if (v.viewMode === "notes") {
    if (v.notesPlace !== s.notesPlace) s.setNotesPlace(v.notesPlace);
    return;
  }
  if (v.viewMode === "contacts") {
    if (v.contactId !== s.contactId) s.setContact(v.contactId);
    return;
  }
  if (v.viewMode === "chat") {
    if (v.chatRoomId !== s.chatRoomId) s.setChatRoom(v.chatRoomId);
    if (v.chatEventId) s.setChatFocus(v.chatEventId);
    return;
  }
  if (v.viewMode !== "mail") return;

  // Changing folder/tag clears the selection, so only do it when it differs.
  if (v.tagId) {
    if (v.tagId !== s.activeTagId) s.setActiveTag(v.tagId);
  } else if (v.folder !== s.activeFolder || v.year !== s.activeYear || v.source !== s.activeSource || s.activeTagId) {
    if (v.year !== null) s.setActiveYear(v.folder, v.year);
    else if (v.source !== null) s.setActiveSource(v.folder, v.source);
    else s.setActiveFolder(v.folder);
  }
  if (!v.tagId && v.filters.join(",") !== useUiStore.getState().listFilters.join(",")) s.setListFilters(v.filters);
  if (v.query) {
    if (v.query !== s.searchQuery || !s.searchActive) {
      s.setSearchQuery(v.query);
      s.setSearchActive(true);
    }
  } else if (s.searchActive) {
    s.clearSearch();
  }
  if (useUiStore.getState().selectedMessageUid !== v.uid) s.selectMessage(v.uid);
}

/**
 * Mirror the open view (folder, message, search, settings tab, ...) in the URL hash:
 * a reload restores it, and Back/Forward move between views. Mount once.
 */
export function useUrlSync() {
  useEffect(() => {
    let applying = false;

    const fromUrl = () => {
      const v = hashToView(window.location.hash);
      if (!v) return;
      applying = true;
      try {
        applyView(v);
      } finally {
        applying = false;
      }
      // A moved settings tab (#/settings/display): show where it went.
      const now = viewToHash(currentView(useUiStore.getState()));
      if (v.viewMode === "settings" && now !== window.location.hash) {
        window.history.replaceState(window.history.state, "", now);
      }
    };

    // Restore the view in the URL on load (the start page may already have applied it
    // to the store before redirecting here), then make the URL reflect the state.
    fromUrl();
    window.history.replaceState(window.history.state, "", viewToHash(currentView(useUiStore.getState())));

    const unsubscribe = useUiStore.subscribe((state, prev) => {
      if (applying) return;
      const next = viewToHash(currentView(state));
      if (next === window.location.hash) return;
      const before = currentView(prev);
      const after = currentView(state);
      // Typing a search refines the current entry; anything else is a new step.
      const onlySearch =
        before.viewMode === after.viewMode &&
        before.folder === after.folder &&
        before.year === after.year &&
        before.source === after.source &&
        before.filters.join(",") === after.filters.join(",") &&
        before.tagId === after.tagId &&
        before.uid === after.uid &&
        before.settingsTab === after.settingsTab &&
        before.taskListId === after.taskListId &&
        before.taskId === after.taskId &&
        before.chatRoomId === after.chatRoomId &&
        before.contactId === after.contactId &&
        before.filesPlace === after.filesPlace &&
        before.notesPlace === after.notesPlace &&
        before.query !== null &&
        after.query !== null;
      // Typing a Files search likewise.
      const filesSearch =
        before.viewMode === "files" &&
        after.viewMode === "files" &&
        !!before.filesPlace?.startsWith("search:") &&
        !!after.filesPlace?.startsWith("search:");
      // And a Notes search.
      const notesSearch =
        before.viewMode === "notes" &&
        after.viewMode === "notes" &&
        !!before.notesPlace?.startsWith("search:") &&
        !!after.notesPlace?.startsWith("search:");
      if (onlySearch || filesSearch || notesSearch) {
        window.history.replaceState(window.history.state, "", next);
      } else {
        window.history.pushState(window.history.state, "", next);
      }
    });

    window.addEventListener("popstate", fromUrl);
    return () => {
      unsubscribe();
      window.removeEventListener("popstate", fromUrl);
    };
  }, []);
}

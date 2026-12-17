"use client";

import { useCallback } from "react";
import { useMutation, useQueryClient } from "@tanstack/react-query";
import { apiPost } from "@/lib/api";
import { totalUnread } from "@/lib/unreadBadge";
import { useFolders } from "@/hooks/useFolders";
import { useUiStore } from "@/stores/useUiStore";

/**
 * Unread mail on the Mail icon: the folder list's counts (kept live by the
 * WebSocket), as the tab title counts them (`totalUnread`). 0 until loaded.
 */
export function useMailUnread(): number {
  const { data } = useFolders();
  return data ? totalUnread(data.folders) : 0;
}

/** What `POST /folders/mark-all-read` answers. */
export interface MarkAllFoldersReadResult {
  /** Folders marked read. */
  folders: number;
  /** Unread messages they had. */
  marked: number;
  /** Folders the mail server refused. */
  failed: number;
}

/**
 * Mark read every folder the Mail icon counts (not spam, trash, drafts or
 * sent), on the server, one folder after another.
 */
export function useMarkAllMailRead() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: () => apiPost<MarkAllFoldersReadResult>("/folders/mark-all-read", {}),
    onSettled: () => {
      queryClient.invalidateQueries({ queryKey: ["folders"] });
      queryClient.invalidateQueries({ queryKey: ["messages"] });
      // The tags' unread counts.
      queryClient.invalidateQueries({ queryKey: ["tags"] });
    },
  });
}

/** What `POST /folders/oldest-unread` answers: a message, or null. */
export type OldestUnread = { folder: string; uid: number } | null;

/**
 * Tapping the Mail icon with unread mail while Mail is shown: open the oldest
 * unread message the icon counts, so repeated taps work through them oldest
 * first. The message open now is skipped (it may be unread only until the
 * read delay runs out). Resolves false from another view (the first tap shows
 * Mail as it was left, as the Chat and Tasks icons do) and when there is none
 * (or the server could not say): the caller then does what the icon always did.
 */
/**
 * What the taps of a run opened (they may stay unread while the read delay
 * runs, or for good when it is off), skipped by the next tap so it goes on
 * instead of back. A pause of a few minutes starts a new run.
 */
const RUN_PAUSE_MS = 5 * 60 * 1000;
const mailRun: { at: number; seen: { folder: string; uid: number }[] } = { at: 0, seen: [] };

export function useOpenOldestUnread(): () => Promise<boolean> {
  return useCallback(async () => {
    const ui = useUiStore.getState();
    if (ui.viewMode !== "mail") return false;
    const skip =
      ui.selectedMessageUid !== null ? { folder: ui.activeFolder, uid: ui.selectedMessageUid } : null;
    if (Date.now() - mailRun.at > RUN_PAUSE_MS) mailRun.seen = [];
    mailRun.at = Date.now();
    let next: OldestUnread;
    try {
      next = await apiPost<OldestUnread>("/folders/oldest-unread", { ...(skip ? { skip } : {}), skips: mailRun.seen.slice(-100) });
    } catch {
      return false;
    }
    if (!next) return false;
    mailRun.seen.push(next);
    const now = useUiStore.getState();
    now.clearSearch();
    now.setViewMode("mail");
    if (next.folder !== now.activeFolder || now.activeTagId !== null || now.activeYear !== null || now.activeSource !== null || now.listFilters.length > 0) {
      now.setActiveFolder(next.folder);
    }
    useUiStore.getState().selectMessage(next.uid);
    return true;
  }, []);
}

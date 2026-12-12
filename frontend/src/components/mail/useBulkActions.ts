"use client";

import { useState } from "react";
import { messageSelectionKey, selectedMessageRef, selectsAcrossFolders, selectsAllMatching } from "@/lib/messageSelection";
import { toast } from "sonner";
import { useUiStore } from "@/stores/useUiStore";
import {
  useBulkUpdateFlags,
  useBulkMoveMessages,
  useBulkDeleteMessages,
} from "@/hooks/useMessages";
import { useFolders } from "@/hooks/useFolders";
import { useTags, useBulkAddTag, useBulkRemoveTag } from "@/hooks/useTags";
import { useReportSpam } from "@/hooks/useSpamReport";
import { useCurrentMatchingSet, useMatchingCount, useStartBulkJob, type StartBulkJob } from "@/hooks/useBulkJobs";
import { ApiRequestError, errorMessage } from "@/lib/apiErrors";
import { useSnoozedFolder } from "@/hooks/useSnooze";
import { useSnoozeWithUndo, useUnsnoozeNow } from "./SnoozeMenu";
import { mutedKey, useMutedMessages, useMuteWithUndo, useUnmuteNow } from "@/hooks/useMute";
import { useTranslations } from "@/lib/i18n";
import { useShortcutHandlers } from "@/lib/shortcuts/handlers";
import { findSpecialFolder } from "@/lib/swipe";
import type { BulkMessageOpResponse } from "@/types/generated/BulkMessageOpResponse";
import { confirmDialog } from "@/components/shared/ConfirmDialog";
import { useExportMbox } from "@/hooks/useExportMbox";

/** What the keyboard shortcuts open in whichever selection bar is showing. */
export type BulkMenuOpeners = {
  openMove: () => void;
  openTags: () => void;
  openSnooze: () => void;
};

/**
 * The actions on the selected messages, shared by the desktop's bar above the
 * list (or the search results) and the phone's selection app bar. Each
 * selected message is acted on in its own folder, as tag lists and search
 * results span folders; the mutations then reload the search results. It also answers the keyboard
 * shortcuts while there is a selection, so only one of the two bars may be
 * mounted at a time.
 *
 * With "Select all N matching" on, every action (but snoozing) runs on the
 * server over the whole folder list or search instead, as a background job
 * with its progress shown by BulkJobProgress.
 */
export function useBulkActions(openers: BulkMenuOpeners) {
  const t = useTranslations("bulk");
  // Tag lists and search results span folders: their selection keys carry the folder.
  const acrossFolders = useUiStore(selectsAcrossFolders);
  const selectedUids = useUiStore((s) => s.selectedMessageUids);
  const activeFolder = useUiStore((s) => s.activeFolder);
  const clearBulkSelection = useUiStore((s) => s.clearBulkSelection);
  const selectedMessageUid = useUiStore((s) => s.selectedMessageUid);
  const selectMessage = useUiStore((s) => s.selectMessage);
  const allMatching = useUiStore(selectsAllMatching);
  const shownSet = useCurrentMatchingSet();
  const matchingSet = allMatching ? shownSet : null;
  const { data: matchingCount } = useMatchingCount(matchingSet, allMatching);
  const startBulkJob = useStartBulkJob();

  const bulkUpdateFlags = useBulkUpdateFlags();
  const bulkMoveMessages = useBulkMoveMessages();
  const bulkDeleteMessages = useBulkDeleteMessages();
  const bulkAddTag = useBulkAddTag();
  const bulkRemoveTag = useBulkRemoveTag();
  const reportSpam = useReportSpam();
  const snoozedFolder = useSnoozedFolder();
  const snoozeWithUndo = useSnoozeWithUndo();
  const unsnoozeNow = useUnsnoozeNow();
  const mutedMessages = useMutedMessages();
  const muteWithUndo = useMuteWithUndo();
  const unmuteNow = useUnmuteNow();
  const exportMbox = useExportMbox();

  const { data: foldersData } = useFolders();
  const folders = foldersData?.folders ?? [];
  const { data: tagsData } = useTags();
  const allTags = tagsData?.tags ?? [];

  const [isBusy, setIsBusy] = useState(false);

  const selectedMessages = selectedUids.map((key) => selectedMessageRef(key, activeFolder));
  const byFolder = new Map<string, number[]>();
  for (const { folder, uid } of selectedMessages) {
    const uids = byFolder.get(folder);
    if (uids) uids.push(uid);
    else byFolder.set(folder, [uid]);
  }

  const runBulkAction = async (
    action: (folder: string, uids: number[]) => Promise<BulkMessageOpResponse>,
  ) => {
    setIsBusy(true);
    try {
      const results = await Promise.allSettled(
        Array.from(byFolder, ([folder, uids]) => action(folder, uids)),
      );
      const skipped = results.reduce((count, result) =>
        count + (result.status === "fulfilled" ? result.value.failed_uids.length : 0), 0);
      for (const result of results) {
        if (result.status === "rejected") toast.error(String(result.reason));
      }
      if (skipped > 0) toast.warning(t("skipped", { count: skipped }));
    } finally {
      setIsBusy(false);
      clearBulkSelection();
    }
  };

  /**
   * All N matching: the server runs the action over the whole set, the one
   * whose count the user saw. When mail came or went since, the server says
   * so with the new count, and the user is asked again.
   */
  const runOnAllMatching = (job: Omit<StartBulkJob, "set" | "expected">, expected = matchingCount?.count) => {
    if (!matchingSet) return;
    if (selectedMessageUid !== null && job.to && job.to !== activeFolder) selectMessage(null);
    setIsBusy(true);
    startBulkJob.mutate(
      { ...job, set: matchingSet, expected },
      {
        onSuccess: () => clearBulkSelection(),
        onError: (e) => {
          const count = e instanceof ApiRequestError && e.code === "BULK_SET_CHANGED" ? Number(e.detail) : NaN;
          if (!Number.isFinite(count)) return void toast.error(errorMessage(e));
          void confirmDialog({
            message: t("setChanged", { count }),
            confirmLabel: job.action === "delete" ? t("delete") : t("goOn"),
            destructive: job.action === "delete",
          }).then((ok) => ok && runOnAllMatching(job, count));
        },
        onSettled: () => setIsBusy(false),
      },
    );
  };

  const setFlag = (flag: string, add: boolean) =>
    runBulkAction((folder, uids) => bulkUpdateFlags.mutateAsync({ folder, uids, flags: [flag], add }));
  const handleMarkRead = () => (allMatching ? runOnAllMatching({ action: "read" }) : setFlag("\\Seen", true));
  const handleMarkUnread = () => (allMatching ? runOnAllMatching({ action: "unread" }) : setFlag("\\Seen", false));
  const handleStar = () => (allMatching ? runOnAllMatching({ action: "star" }) : setFlag("\\Flagged", true));

  // If the message open in the reading pane leaves this folder, close it.
  const closeOpenIfSelected = (targetFolder?: string) => {
    if (selectedMessageUid === null || activeFolder === targetFolder) return;
    const key = messageSelectionKey({ uid: selectedMessageUid, folder_name: activeFolder }, acrossFolders);
    if (selectedUids.includes(key)) selectMessage(null);
  };

  // Delete moves to the trash, as the reading pane does; only mail already in
  // the trash (or an account without one) is deleted for good, after asking.
  const handleDelete = () => {
    const trash = findSpecialFolder(folders, "trash");
    if (allMatching && matchingSet) {
      // The whole trash (or an account without one): for good, after asking.
      // Anything else goes to the trash. A search never shows the trash.
      const inTrash = !trash || ("folder" in matchingSet && matchingSet.folder === trash);
      if (!inTrash) return runOnAllMatching({ action: "trash", to: trash });
      void confirmDialog({
        message: t("confirmDeleteForever", { count: matchingCount?.count ?? selectedUids.length }),
        confirmLabel: t("delete"),
        destructive: true,
      }).then((ok) => ok && runOnAllMatching({ action: "delete", confirmed: true }));
      return;
    }
    const forever = Array.from(byFolder).reduce((n, [folder, uids]) => (!trash || folder === trash ? n + uids.length : n), 0);
    const go = () => {
      closeOpenIfSelected(trash ?? undefined);
      void runBulkAction((folder, uids) =>
        trash && folder !== trash
          ? bulkMoveMessages.mutateAsync({ fromFolder: folder, toFolder: trash, uids })
          : bulkDeleteMessages.mutateAsync({ folder, uids }),
      );
    };
    if (forever === 0) return go();
    void confirmDialog({ message: t("confirmDeleteForever", { count: forever }), confirmLabel: t("delete"), destructive: true }).then(
      (ok) => ok && go(),
    );
  };

  const handleMoveTo = (targetFolder: string) => {
    if (allMatching) return runOnAllMatching({ action: "move", to: targetFolder });
    closeOpenIfSelected(targetFolder);
    void runBulkAction((folder, uids) =>
      folder === targetFolder
        ? Promise.resolve({ failed_uids: [] })
        : bulkMoveMessages.mutateAsync({ fromFolder: folder, toFolder: targetFolder, uids }),
    );
  };

  const archiveFolder = findSpecialFolder(folders, "archive");
  const canArchive = !!archiveFolder && selectedMessages.some(({ folder }) => folder !== archiveFolder);
  const handleArchive = () => {
    if (!archiveFolder || !canArchive) return;
    if (allMatching) return runOnAllMatching({ action: "archive", to: archiveFolder });
    handleMoveTo(archiveFolder);
  };

  // Spam: into the spam folder, telling the spam filter (as a single
  // message's Spam does; for all matching the move alone).
  const spamFolder = findSpecialFolder(folders, "spam");
  const canSpam = !!spamFolder && selectedMessages.some(({ folder }) => folder !== spamFolder);
  const handleSpam = () => {
    if (!spamFolder || !canSpam) return;
    if (allMatching) return runOnAllMatching({ action: "spam", to: spamFolder });
    for (const { folder, uid } of selectedMessages) {
      if (folder !== spamFolder) reportSpam.mutate({ folder, uid });
    }
    handleMoveTo(spamFolder);
  };

  const handleBulkTag = (tagId: string) => {
    if (allMatching) return runOnAllMatching({ action: "tag", tagId });
    bulkAddTag.mutate({ tagId, messages: selectedMessages });
    clearBulkSelection();
  };
  const handleBulkUntag = (tagId: string) => {
    if (allMatching) return runOnAllMatching({ action: "untag", tagId });
    bulkRemoveTag.mutate({ tagId, messages: selectedMessages });
    clearBulkSelection();
  };

  // Snoozing stays with the loaded rows (each gets its own wake-up).
  const canUnsnooze = !allMatching && byFolder.size === 1 && byFolder.has(snoozedFolder);
  const canSnooze = !allMatching && Array.from(byFolder.keys()).every((folder) => folder !== "Trash");
  const handleSnooze = (at: Date) => {
    for (const [folder, uids] of byFolder) {
      snoozeWithUndo(folder, uids, at, clearBulkSelection);
    }
  };
  const handleUnsnooze = () => {
    unsnoozeNow(byFolder.get(snoozedFolder) ?? []);
    clearBulkSelection();
  };

  // Mute the selected conversations; when all of them are muted, unmute.
  const allMuted = selectedMessages.length > 0 && selectedMessages.every(({ folder, uid }) => mutedMessages.has(mutedKey(folder, uid)));
  const handleMute = () => {
    // Only the rows on screen: never over all matching.
    if (allMatching) return;
    if (allMuted) {
      const threadIds = Array.from(new Set(selectedMessages.map(({ folder, uid }) => mutedMessages.get(mutedKey(folder, uid))!)));
      unmuteNow({ threadIds });
      clearBulkSelection();
      return;
    }
    for (const [folder, uids] of byFolder) {
      muteWithUndo(folder, uids, clearBulkSelection);
    }
  };

  // Export as one .mbox file; the selection stays (nothing changes).
  const handleExportMbox = () => {
    const ids = new Map(folders.map((f) => [f.name, f.id]));
    // All N matching: the server works out the whole set.
    if (allMatching && matchingSet) {
      if ("query" in matchingSet) return void exportMbox({ kind: "matching", set: { query: matchingSet.query } });
      const id = ids.get(matchingSet.folder);
      if (id) void exportMbox({ kind: "matching", set: { folder: id, list: matchingSet.list } });
      return;
    }
    const messages = selectedMessages.flatMap(({ folder, uid }) => {
      const id = ids.get(folder);
      return id ? [{ folder: id, uid }] : [];
    });
    if (messages.length > 0) void exportMbox({ kind: "messages", messages });
  };

  // The keyboard shortcuts act on the selection while there is one.
  const { openMove, openTags, openSnooze } = openers;
  useShortcutHandlers("bulk", {
    markRead: handleMarkRead,
    markUnread: handleMarkUnread,
    star: handleStar,
    delete: handleDelete,
    archive: handleArchive,
    moveTo: openMove,
    label: openTags,
    snooze: () => {
      if (canSnooze) openSnooze();
    },
    mute: handleMute,
  });

  return {
    selectedUids,
    /** "Select all N matching" is on: how many (null while counting). */
    allMatching,
    matchingCount: allMatching ? (matchingCount?.count ?? null) : null,
    activeFolder: byFolder.size === 1 ? selectedMessages[0].folder : undefined,
    folders,
    allTags,
    isBusy,
    clearBulkSelection,
    handleMarkRead,
    handleMarkUnread,
    handleStar,
    handleDelete,
    handleMoveTo,
    handleArchive,
    canArchive,
    handleBulkTag,
    handleBulkUntag,
    canSpam,
    handleSpam,
    canSnooze,
    canUnsnooze,
    handleSnooze,
    handleUnsnooze,
    allMuted,
    handleMute,
    handleExportMbox,
  };
}

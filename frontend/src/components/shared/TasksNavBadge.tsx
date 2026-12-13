"use client";

import { useCallback, useState } from "react";
import { toast } from "sonner";
import { CheckCheck, SquareKanban } from "lucide-react";
import { useSetListView, useTaskLists } from "@/hooks/useTasks";
import { changedCards, useSeeBoards } from "@/hooks/useBoardSeen";
import { useTranslations } from "@/lib/i18n";
import { useUiStore } from "@/stores/useUiStore";
import type { TaskList } from "@/types/task";
import { ConfirmReadDialog } from "./NavBadge";
import type { NavBadgeState } from "./NavMarkRead";

/** The user's shared boards with cards others changed since they last looked, in the lists' order. */
function changedBoards(lists: TaskList[] | undefined): TaskList[] {
  return (lists ?? []).filter((l) => (l.shared?.changed ?? 0) > 0);
}

/**
 * Open a shared board in Tasks as a board, only its changed cards shown (the
 * board's Changed filter, see BoardView).
 */
function useOpenChangedBoard(): (list: TaskList) => void {
  const setView = useSetListView();
  return useCallback(
    (list: TaskList) => {
      if (list.view !== "board") setView.mutate({ id: list.id, view: "board" });
      const ui = useUiStore.getState();
      ui.setBoardChangedFocus(list.id);
      ui.setTaskSelection(list.id, null);
      ui.setViewMode("tasks");
    },
    [setView],
  );
}

/**
 * The Tasks icon with a count, in the Tasks view: open the next shared board
 * with changes (the one after the board shown, round to the first). False when
 * the Tasks view is not shown yet (the first click shows it as it was) or there
 * is no board with changes other than the one shown, so the icon does what it
 * does without changes.
 */
export function useOpenNextChangedBoard(): () => boolean {
  const { data } = useTaskLists();
  const openBoard = useOpenChangedBoard();
  return useCallback(() => {
    const ui = useUiStore.getState();
    if (ui.viewMode !== "tasks") return false;
    const lists = data?.lists ?? [];
    const boards = changedBoards(lists);
    const shown = ui.taskListId;
    const at = shown === null ? -1 : lists.findIndex((l) => l.id === shown);
    const next = boards.find((b) => lists.indexOf(b) > at) ?? boards.find((b) => b.id !== shown);
    if (!next || next.id === shown) return false;
    openBoard(next);
    return true;
  }, [data, openBoard]);
}

/**
 * The Tasks icon's count: cards others changed on the user's shared boards
 * since they last looked (backend tasks::seen), as the lists give it. It
 * follows the board events like the lists do; no push. Its menu: "Mark all as
 * seen", which asks first (like Mail's and Chat's), and each board with changes.
 */
export function useTasksNavBadge(): NavBadgeState {
  const t = useTranslations("nav");
  const { data } = useTaskLists();
  const unread = changedCards(data?.lists);
  const boards = changedBoards(data?.lists);
  const openBoard = useOpenChangedBoard();
  // The count when the dialog opened: it stays while the boards are marked.
  const [asked, setAsked] = useState<number | null>(null);
  const mark = useSeeBoards();
  const confirm = () =>
    mark.mutate(
      boards.map((b) => b.id),
      {
        onSuccess: (r) => {
          toast.success(t("markedAllBoardsSeen", { count: r.marked }));
          if (r.failed > 0) toast.error(t("markAllBoardsSeenPartly", { count: r.failed }));
        },
        onError: () => toast.error(t("markAllBoardsSeenFailed")),
        onSettled: () => setAsked(null),
      },
    );
  return {
    unread,
    label: unread > 0 ? t("tasksChanged", { label: t("tasks"), count: unread }) : t("tasks"),
    items: [
      {
        key: "mark-all-seen",
        label: t("markAllBoardsSeen"),
        icon: <CheckCheck className="size-3.5" aria-hidden />,
        disabled: unread === 0 || mark.isPending,
        onSelect: () => setAsked(unread),
      },
      ...boards.map((b) => ({
        key: `board-${b.id}`,
        label: t("openChangedBoard", { name: b.name, count: b.shared?.changed ?? 0 }),
        icon: <SquareKanban className="size-3.5" aria-hidden />,
        onSelect: () => openBoard(b),
      })),
    ],
    dialog: (
      <ConfirmReadDialog
        open={asked !== null}
        onOpenChange={(o) => !o && setAsked(null)}
        title={t("markAllBoardsSeenTitle", { count: asked ?? unread })}
        description={t("markAllBoardsSeenDescription")}
        confirmLabel={t("markAllBoardsSeenConfirm")}
        pendingLabel={t("marking")}
        pending={mark.isPending}
        onConfirm={confirm}
      />
    ),
  };
}

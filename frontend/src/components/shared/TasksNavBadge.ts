"use client";

import { useTaskLists } from "@/hooks/useTasks";
import { changedCards } from "@/hooks/useBoardSeen";
import { useTranslations } from "@/lib/i18n";
import type { NavMenuItem } from "./NavBadge";

/**
 * The Tasks icon's count: cards others changed on the user's shared boards
 * since they last looked (backend tasks::seen), as the lists give it. It
 * follows the board events like the lists do; no push.
 */
export function useTasksNavBadge(): { unread: number; label: string; items: NavMenuItem[] } {
  const t = useTranslations("nav");
  const { data } = useTaskLists();
  const unread = changedCards(data?.lists);
  return { unread, label: unread > 0 ? t("tasksChanged", { label: t("tasks"), count: unread }) : t("tasks"), items: [] };
}

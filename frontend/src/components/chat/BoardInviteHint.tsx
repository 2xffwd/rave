"use client";

import { useState } from "react";
import { ListTodo, X } from "lucide-react";
import { useBoardAccounts } from "@/components/tasks/SharedBoard";
import { useBoardInvites } from "@/hooks/useBoards";
import { useTranslations } from "@/lib/i18n";
import { useUiStore } from "@/stores/useUiStore";

/** Board invites whose hint was hidden (their rooms), kept in this browser. */
const DISMISSED_KEY = "rav-board-invite-hints-dismissed";

function readDismissed(): string[] {
  try {
    const v: unknown = JSON.parse(localStorage.getItem(DISMISSED_KEY) ?? "[]");
    return Array.isArray(v) ? v.filter((x): x is string => typeof x === "string") : [];
  } catch {
    return [];
  }
}

function writeDismissed(rooms: string[]) {
  try {
    localStorage.setItem(DISMISSED_KEY, JSON.stringify(rooms));
  } catch {
    // Private mode and the like: the hint comes back next time.
  }
}

/**
 * Above the chat list: a pending board invite (on either account) is not a
 * chat. Board rooms show under Tasks, so a line says so and leads there,
 * to the invite. Each line can be hidden; that is remembered in the browser.
 */
export function BoardInviteHint() {
  const t = useTranslations("tasks.shared");
  const on = useBoardAccounts().length > 0;
  const { data } = useBoardInvites(on);
  const [dismissed, setDismissed] = useState(readDismissed);
  const invites = (data?.invites ?? []).filter((i) => !dismissed.includes(i.room));
  if (!on || invites.length === 0) return null;

  const open = (room: string) => {
    const ui = useUiStore.getState();
    ui.setBoardInviteFocus(room);
    ui.setViewMode("tasks");
  };
  const hide = (room: string) => {
    // Only invites still pending are kept, so the list does not grow.
    const pending = new Set((data?.invites ?? []).map((i) => i.room));
    const next = [...dismissed.filter((r) => pending.has(r)), room];
    writeDismissed(next);
    setDismissed(next);
  };

  return (
    <ul className="border-b border-border bg-muted/40" data-testid="chat-board-invite-hints">
      {invites.map((i) => {
        const text = t("inviteHint", { board: i.name ?? t("untitledBoard") });
        return (
          <li key={i.room} role="status" className="flex items-center gap-2 px-3 py-1.5 text-xs" data-testid="chat-board-invite-hint">
            <ListTodo className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
            <span className="min-w-0 flex-1 truncate" title={text}>
              {text}
            </span>
            <button type="button" className="shrink-0 font-medium text-primary hover:underline" onClick={() => open(i.room)}>
              {t("inviteHintOpen")}
            </button>
            <button
              type="button"
              aria-label={t("inviteHintHide")}
              title={t("inviteHintHide")}
              className="shrink-0 rounded p-0.5 text-muted-foreground hover:bg-accent hover:text-foreground"
              onClick={() => hide(i.room)}
            >
              <X className="size-3.5" />
            </button>
          </li>
        );
      })}
    </ul>
  );
}

"use client";

import { useMemo } from "react";
import { useRemoveHistory } from "@/hooks/useChatHistory";
import { useDemo } from "@/components/shared/DemoLocked";
import { roomTitle } from "@/lib/chat";
import { usePersonLinkItems } from "./ContactLink";
import { AtSign, BellOff, Check, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { useNavItemMenu, type NavMenuItem } from "@/components/shared/NavBadge";
import { useSetRoomNotify, type ChatNotifyChange } from "@/hooks/useChatNotify";
import { roomNotify } from "@/lib/chatBadge";
import { isSnoozed, notifyMark, SNOOZE_PRESETS, snoozeUntil, type ChatSnoozePreset } from "@/lib/chatNotify";
import { formatDateTime, formatTime } from "@/lib/i18n/format";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { ChatNotifyLevel, ChatRoom } from "@/types/chat";

const PRESET_KEYS: Record<ChatSnoozePreset, "snoozeHour" | "snoozeEight" | "snoozeMorning" | "snoozeWeek"> = {
  hour: "snoozeHour",
  eight: "snoozeEight",
  morning: "snoozeMorning",
  week: "snoozeWeek",
};

/** "until 14:30" today, else with the date. */
export function useSnoozedUntilLabel(): (until: number) => string {
  const t = useTranslations("chat");
  return (until: number) => {
    const d = new Date(until);
    const today = new Date().toDateString() === d.toDateString();
    return t("snoozedUntil", { time: today ? formatTime(d) : formatDateTime(d) });
  };
}

/**
 * A chat's notification menu (its row's right-click or long press, the ⋮ /
 * bell in its header): every message, mentions and replies only, or off; mute
 * for a while; while muted for a while, until when and "Unmute now". In a
 * chat with one person, then Link to contact… (see ContactLink).
 */
export function useRoomNotifyMenu(room: ChatRoom) {
  const t = useTranslations("chat");
  const set = useSetRoomNotify();
  const removeHistory = useRemoveHistory();
  const demo = useDemo();
  const untilLabel = useSnoozedUntilLabel();
  const snoozed = isSnoozed(room);
  const level = roomNotify(room);
  const items = useMemo<NavMenuItem[]>(() => {
    const change = (c: ChatNotifyChange) =>
      set.mutate({ room: room.id, change: c }, { onError: (err) => toast.error(t("notifyFailed", { error: err.message })) });
    const levelItem = (l: ChatNotifyLevel, label: string): NavMenuItem => {
      const on = !snoozed && level === l;
      return {
        key: `level-${l}`,
        label,
        checked: on,
        icon: <Check className={cn("size-4 shrink-0", !on && "invisible")} aria-hidden />,
        onSelect: () => change({ level: l }),
      };
    };
    const out: NavMenuItem[] = [
      levelItem("all", t("notifyAll")),
      levelItem("mentions", t("notifyMentions")),
      levelItem("off", t("notifyOff")),
    ];
    if (snoozed && room.snoozed_until) {
      out.push(
        {
          key: "snoozed",
          label: untilLabel(room.snoozed_until),
          disabled: true,
          icon: <BellOff className="size-4 shrink-0" aria-hidden />,
          onSelect: () => {},
        },
        { key: "unsnooze", label: t("unsnooze"), icon: <span className="size-4 shrink-0" />, onSelect: () => change({ unsnooze: true }) },
      );
    } else {
      for (const p of SNOOZE_PRESETS) {
        out.push({
          key: `snooze-${p}`,
          label: t(PRESET_KEYS[p]),
          icon: <span className="size-4 shrink-0" />,
          onSelect: () => change({ snooze_until: snoozeUntil(p) }),
        });
      }
    }
    const key = room.history_id;
    if (key && !demo) out.push({
      key: "remove-history", label: t("removeConversation"),
      icon: <Trash2 className="size-4 shrink-0 text-destructive" aria-hidden />,
      onSelect: () => void removeHistory([key], roomTitle(room)),
    });
    return out;
  }, [room, removeHistory, demo, snoozed, level, set, t, untilLabel]);
  const person = usePersonLinkItems(room.is_group ? null : room.partner, roomTitle(room));
  const all = useMemo(() => (person.items.length ? [...items, ...person.items] : items), [items, person.items]);
  const menu = useNavItemMenu(all);
  return {
    ...menu,
    menu: (
      <>
        {menu.menu}
        {person.dialog}
      </>
    ),
  };
}

/** The small mark by a chat's name: off (or muted for a while) or mentions only; nothing for every message. */
export function NotifyMark({ room, className }: { room: ChatRoom; className?: string }) {
  const t = useTranslations("chat");
  const mark = notifyMark(room);
  if (!mark) return null;
  const label = mark === "off" ? (isSnoozed(room) ? t("notifySnoozedLabel") : t("notifyOffLabel")) : t("notifyMentionsLabel");
  const Icon = mark === "off" ? BellOff : AtSign;
  return (
    <span role="img" aria-label={label} title={label} data-testid="chat-notify-mark" data-notify={mark} className={cn("shrink-0 text-muted-foreground", className)}>
      <Icon className="size-3.5" aria-hidden />
    </span>
  );
}

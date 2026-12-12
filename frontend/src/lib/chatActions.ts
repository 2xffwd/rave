/**
 * What can be done to a chat message (reactions, edits, deletions, links,
 * reminders), as far as the room's network takes it: its
 * `com.beeper.room_features`. As for replies, a room without features takes
 * everything; one with features only what they name.
 */
import type { ChatMessage, ChatReaction, ChatRoom, RoomFeatures } from "@/types/chat";

type Feature = "reaction" | "edit" | "delete";

/** Whether the room takes reactions, edits or deletions at all. */
export function roomTakes(features: RoomFeatures | null | undefined, what: Feature): boolean {
  if (!features || typeof features !== "object") return true;
  const v = (features as Record<string, unknown>)[what];
  return typeof v === "number" && v > 0;
}

/** The only reactions the room takes (null: any). */
export function allowedReactions(features: RoomFeatures | null | undefined): string[] | null {
  const a = features?.allowed_reactions;
  return Array.isArray(a) && a.length > 0 ? a.filter((k): k is string => typeof k === "string") : null;
}

/** Reactions one person may have on a message (null: no limit). */
export function reactionLimit(features: RoomFeatures | null | undefined): number | null {
  const n = features?.reaction_count;
  return typeof n === "number" && n > 0 ? n : null;
}

/** Whether a reaction with `key` can be sent in the room. */
export function reactionAllowed(features: RoomFeatures | null | undefined, key: string): boolean {
  if (!roomTakes(features, "reaction")) return false;
  const allowed = allowedReactions(features);
  if (allowed && !allowed.includes(key)) return false;
  if (key.startsWith("mxc://") && features && features.custom_emoji_reactions !== true) return false;
  return true;
}

const ageOk = (features: RoomFeatures | null | undefined, what: "edit" | "delete", m: ChatMessage, now: number) => {
  const max = features?.[`${what}_max_age`];
  return !(typeof max === "number" && max > 0 && now - m.ts > max * 1000);
};

/** Whether the user can edit the message: their own text, where the network takes edits (and not too late). */
export function canEdit(m: ChatMessage, features: RoomFeatures | null | undefined, now = Date.now()): boolean {
  return !!m.editable && m.kind === "message" && roomTakes(features, "edit") && ageOk(features, "edit", m, now);
}

/** Whether the user can delete the message for everyone. */
export function canDelete(m: ChatMessage, features: RoomFeatures | null | undefined, now = Date.now()): boolean {
  return !!m.redactable && m.kind !== "redacted" && roomTakes(features, "delete") && ageOk(features, "delete", m, now);
}

/** The user's last message they can still edit (Up arrow in an empty composer). */
export function lastEditable(messages: ChatMessage[], features: RoomFeatures | null | undefined, now = Date.now()): ChatMessage | null {
  for (let i = messages.length - 1; i >= 0; i--) {
    const m = messages[i];
    if (m.own && canEdit(m, features, now)) return m;
  }
  return null;
}

/**
 * The reactions after the user toggles `key` (shown at once, before the server has it): taken
 * back if theirs, else added, and where the network allows fewer per person the oldest of theirs
 * (the first in the list) make way.
 */
export function toggledReactions(
  reactions: ChatReaction[],
  key: string,
  me: { user_id: string; name: string; own?: boolean },
  limit: number | null,
): ChatReaction[] {
  const mine = reactions.find((r) => r.key === key && r.own);
  const without = (list: ChatReaction[], k: string) =>
    list
      .map((r) => (r.key === k && r.own ? { ...r, own: false, count: r.count - 1, senders: r.senders.filter((s) => !s.own && s.user_id !== me.user_id) } : r))
      .filter((r) => r.count > 0);
  if (mine) return without(reactions, key);
  let list = reactions;
  if (limit !== null) {
    const own = list.filter((r) => r.own).map((r) => r.key);
    for (const k of own.slice(0, Math.max(0, own.length + 1 - limit))) list = without(list, k);
  }
  const self = { ...me, own: true };
  const existing = list.find((r) => r.key === key);
  if (existing) return list.map((r) => (r === existing ? { ...r, own: true, count: r.count + 1, senders: [...r.senders, self] } : r));
  return [...list, { key, count: 1, own: true, senders: [self], image: null, shortcode: null }];
}

/** Who reacted, for the tooltip: the user first (as `you`), then the others, and how many more. */
export function reactorNames(r: ChatReaction, you: string, max = 5): { names: string[]; others: number } {
  const others = r.senders.filter((s) => !s.own).map((s) => s.name || s.user_id);
  const listed = r.own ? [you, ...others] : others;
  const shown = listed.slice(0, max);
  return { names: shown, others: Math.max(0, r.count - shown.length) };
}

/** A link to a message that opens it in Rave. */
export function raveMessageLink(room: string, eventId: string, origin = typeof window !== "undefined" ? window.location.origin : ""): string {
  return `${origin}/mail#/chat/${encodeURIComponent(room)}/${encodeURIComponent(eventId)}`;
}

/** A matrix.to link to a message (for others on Matrix). */
export function matrixToLink(room: string, eventId: string): string {
  return `https://matrix.to/#/${encodeURIComponent(room)}/${encodeURIComponent(eventId)}`;
}

/** Whether a link to the room is useful outside Rave (the user's own Matrix account). */
export function sharesMatrixLinks(room: Pick<ChatRoom, "account">): boolean {
  return room.account === "external";
}

export type ReminderPick = "in20m" | "in1h" | "in3h" | "tomorrow" | "nextWeek";

/** When each quick reminder fires, from `now`: tomorrow and next week at 09:00 (next week: Monday). */
export function reminderTime(pick: ReminderPick, now: Date): Date {
  const d = new Date(now);
  switch (pick) {
    case "in20m":
      return new Date(now.getTime() + 20 * 60_000);
    case "in1h":
      return new Date(now.getTime() + 60 * 60_000);
    case "in3h":
      return new Date(now.getTime() + 3 * 60 * 60_000);
    case "tomorrow":
      d.setDate(d.getDate() + 1);
      d.setHours(9, 0, 0, 0);
      return d;
    case "nextWeek": {
      const days = ((8 - d.getDay()) % 7) || 7;
      d.setDate(d.getDate() + days);
      d.setHours(9, 0, 0, 0);
      return d;
    }
  }
}

/** A time as the task API takes it: UTC, to the minute. */
export function taskDue(at: Date): string {
  return `${at.toISOString().slice(0, 16)}Z`;
}

/** A task's title for a message: its first line, shortened. */
export function taskTitle(text: string, max = 120): string {
  const line = text.split("\n").find((l) => l.trim()) ?? "";
  const one = line.replace(/\s+/g, " ").trim();
  return one.length > max ? `${one.slice(0, max - 1)}…` : one;
}

/** The most messages the server removes from Rave per request. */
export const MAX_REMOVE = 500;

/** `items` in parts of at most `size`, in order. */
export function inParts<T>(items: T[], size = MAX_REMOVE): T[][] {
  const parts: T[][] = [];
  for (let i = 0; i < items.length; i += size) parts.push(items.slice(i, i + size));
  return parts;
}

/**
 * Remove messages from Rave a part at a time. Returns the ids still to do:
 * those the server could not remove and, when a request fails, every one
 * not yet sent (with the error).
 */
export async function removeInParts(
  ids: string[],
  send: (part: string[]) => Promise<{ failed: string[] }>,
): Promise<{ left: string[]; error?: unknown }> {
  const left: string[] = [];
  const parts = inParts(ids);
  for (let i = 0; i < parts.length; i++) {
    try {
      left.push(...(await send(parts[i])).failed);
    } catch (error) {
      return { left: [...left, ...parts.slice(i).flat()], error };
    }
  }
  return { left };
}

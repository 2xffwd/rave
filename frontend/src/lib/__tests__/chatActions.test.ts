import { describe, expect, it } from "vitest";
import {
  allowedReactions,
  canDelete,
  canEdit,
  inParts,
  lastEditable,
  MAX_REMOVE,
  matrixToLink,
  raveMessageLink,
  reactionAllowed,
  reactionLimit,
  reactorNames,
  reminderTime,
  removeInParts,
  roomTakes,
  taskDue,
  taskTitle,
  toggledReactions,
} from "@/lib/chatActions";
import type { ChatMessage, ChatReaction, RoomFeatures } from "@/types/chat";

const T0 = new Date(2026, 5, 1, 12, 0).getTime();
const msg = (over: Partial<ChatMessage> = {}): ChatMessage => ({
  event_id: "$e1",
  sender: "@alice:example.com",
  sender_name: "Alice",
  own: true,
  ts: T0,
  body: "hi",
  formatted: null,
  kind: "message",
  msgtype: "m.text",
  editable: true,
  redactable: true,
  ...over,
});
const WA: RoomFeatures = { reaction: 2, reaction_count: 1, edit: 2, edit_max_age: 900, delete: 2, delete_max_age: 172800 };
const me = { user_id: "@alice:example.com", name: "You" };

describe("chat message actions", () => {
  it("takes everything in a room without features, only what features name otherwise", () => {
    expect(roomTakes(null, "reaction")).toBe(true);
    expect(roomTakes({ reply: 2 }, "reaction")).toBe(false);
    expect(roomTakes(WA, "edit")).toBe(true);
    expect(reactionLimit(WA)).toBe(1);
    expect(reactionLimit(null)).toBeNull();
    expect(reactionAllowed(null, "mxc://example.com/x")).toBe(true);
    expect(reactionAllowed(WA, "mxc://example.com/x")).toBe(false);
    expect(reactionAllowed({ reaction: 2, custom_emoji_reactions: true }, "mxc://example.com/x")).toBe(true);
    const set: RoomFeatures = { reaction: 1, allowed_reactions: ["👍", "❤️"] };
    expect(allowedReactions(set)).toEqual(["👍", "❤️"]);
    expect(reactionAllowed(set, "👍")).toBe(true);
    expect(reactionAllowed(set, "😂")).toBe(false);
  });

  it("edits and deletes own messages within the network's time", () => {
    expect(canEdit(msg(), null, T0 + 10 ** 9)).toBe(true);
    expect(canEdit(msg(), WA, T0 + 899_000)).toBe(true);
    expect(canEdit(msg(), WA, T0 + 901_000)).toBe(false);
    expect(canEdit(msg({ editable: false }), null)).toBe(false);
    expect(canEdit(msg({ kind: "media" }), null)).toBe(false);
    expect(canEdit(msg(), { reply: 2 })).toBe(false);
    expect(canDelete(msg(), WA, T0 + 172_800_000)).toBe(true);
    expect(canDelete(msg(), WA, T0 + 172_800_001)).toBe(false);
    expect(canDelete(msg({ kind: "redacted" }), null)).toBe(false);
    expect(canDelete(msg({ redactable: false }), null)).toBe(false);
  });

  it("finds the last own message to edit with the Up arrow", () => {
    const list = [msg({ event_id: "$a" }), msg({ event_id: "$b", kind: "media" }), msg({ event_id: "$c", own: false, editable: false })];
    expect(lastEditable(list, null)?.event_id).toBe("$a");
    expect(lastEditable([], null)).toBeNull();
  });

  it("toggles the user's reaction at once, one per person where the network says so", () => {
    const thumbs: ChatReaction = { key: "👍", count: 1, own: false, senders: [{ user_id: "@bob:example.com", name: "Bob" }] };
    const added = toggledReactions([thumbs], "👍", me, null);
    expect(added[0]).toMatchObject({ key: "👍", count: 2, own: true });
    expect(toggledReactions(added, "👍", me, null)).toEqual([{ ...thumbs, own: false }]);
    // WhatsApp: the new one replaces the old one.
    const mine: ChatReaction = { key: "😂", count: 1, own: true, senders: [{ ...me, own: true }] };
    const replaced = toggledReactions([thumbs, mine], "❤️", me, 1);
    expect(replaced.map((r) => [r.key, r.count, r.own])).toEqual([
      ["👍", 1, false],
      ["❤️", 1, true],
    ]);
    // Without a limit both stay.
    expect(toggledReactions([mine], "❤️", me, null).map((r) => r.key)).toEqual(["😂", "❤️"]);
  });

  it("names who reacted, the user first", () => {
    const r: ChatReaction = {
      key: "👍",
      count: 8,
      own: true,
      senders: [
        { user_id: "@bob:example.com", name: "Bob" },
        { user_id: "@alice:example.com", name: "Alice", own: true },
        { user_id: "@carol:example.com", name: "Carol" },
      ],
    };
    expect(reactorNames(r, "You")).toEqual({ names: ["You", "Bob", "Carol"], others: 5 });
    expect(reactorNames({ ...r, own: false, count: 1, senders: [r.senders[0]] }, "You")).toEqual({ names: ["Bob"], others: 0 });
  });

  it("links to a message in Rave and on matrix.to", () => {
    expect(raveMessageLink("!r:example.com", "$e1", "https://mail.example.com")).toBe("https://mail.example.com/mail#/chat/!r%3Aexample.com/%24e1");
    expect(matrixToLink("!r:example.com", "$e1")).toBe("https://matrix.to/#/!r%3Aexample.com/%24e1");
  });

  it("works out reminder times and task fields", () => {
    const now = new Date(2026, 5, 3, 14, 10); // a Wednesday
    expect(reminderTime("in20m", now).getTime() - now.getTime()).toBe(20 * 60_000);
    expect(reminderTime("in3h", now).getHours()).toBe(17);
    const tomorrow = reminderTime("tomorrow", now);
    expect([tomorrow.getDate(), tomorrow.getHours(), tomorrow.getMinutes()]).toEqual([4, 9, 0]);
    const monday = reminderTime("nextWeek", now);
    expect([monday.getDay(), monday.getDate(), monday.getHours()]).toEqual([1, 8, 9]);
    // From a Monday: the next one.
    expect(reminderTime("nextWeek", new Date(2026, 5, 8, 8, 0)).getDate()).toBe(15);
    expect(taskDue(new Date(Date.UTC(2026, 5, 3, 12, 34, 56)))).toBe("2026-06-03T12:34Z");
    expect(taskTitle("\n  Call   Bob\nabout it")).toBe("Call Bob");
    expect(taskTitle("x".repeat(200), 10)).toBe("xxxxxxxxx…");
  });
});

describe("removing messages in parts", () => {
  const ids = (n: number) => Array.from({ length: n }, (_, i) => `$e${i}`);

  it("splits a selection into parts the server takes", () => {
    expect(inParts(ids(3), 2)).toEqual([["$e0", "$e1"], ["$e2"]]);
    expect(inParts([], 2)).toEqual([]);
    expect(inParts(ids(MAX_REMOVE * 2 + 1)).map((p) => p.length)).toEqual([MAX_REMOVE, MAX_REMOVE, 1]);
  });

  it("sends every part and keeps what the server could not remove", async () => {
    const sent: string[][] = [];
    const out = await removeInParts(ids(MAX_REMOVE + 2), async (part) => {
      sent.push(part);
      return { failed: part.slice(0, 1) };
    });
    expect(sent.map((p) => p.length)).toEqual([MAX_REMOVE, 2]);
    expect(out).toEqual({ left: ["$e0", `$e${MAX_REMOVE}`] });
  });

  it("stops at a failed request, keeping it and the parts not sent", async () => {
    const boom = new Error("down");
    let calls = 0;
    const out = await removeInParts(ids(MAX_REMOVE * 2 + 1), async () => {
      if (++calls === 2) throw boom;
      return { failed: [] };
    });
    expect(calls).toBe(2);
    expect(out.error).toBe(boom);
    expect(out.left).toEqual(ids(MAX_REMOVE * 2 + 1).slice(MAX_REMOVE));
  });
});

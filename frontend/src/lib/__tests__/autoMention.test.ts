import { describe, expect, it } from "vitest";
import { autoMention, mentionTokens } from "../autoMention";
import { toMatrix } from "../chatFormat";
import type { ChatMember } from "@/types/chat";

const MEMBERS: ChatMember[] = [
  { user_id: "@anna:example.com", name: "Anna Berg" },
  { user_id: "@bob:example.com", name: "Bob" },
  { user_id: "@bob2:example.com", name: "Bob Lind" },
  { user_id: "@carol79:example.org", name: "Carol Meyer" },
  { user_id: "@dave:example.com", name: "Dave" },
  { user_id: "@dave2:example.com", name: "Dave" },
];
const OWN = { ids: ["@eva:example.com"], names: ["Eva Holm"] };

const run = (text: string, members = MEMBERS, own = OWN) => {
  const r = autoMention(text, [], members, own);
  return { ...r, out: toMatrix(r.text, { mentions: r.mentions }) };
};

describe("autoMention", () => {
  it("turns a typed whole display name into the mention picking it would make", () => {
    const { text, out } = run("hi @Anna Berg, see you");
    expect(text).toBe("hi @Anna Berg, see you");
    expect(out.formatted).toBe('hi <a href="https://matrix.to/#/@anna:example.com">Anna Berg</a>, see you');
    expect(out.mentions).toEqual(["@anna:example.com"]);
  });

  it("matches however the name is written, and a unique first word, writing the full name", () => {
    expect(run("@anna berg ok").text).toBe("@Anna Berg ok");
    expect(run("thanks @anna!").text).toBe("thanks @Anna Berg!");
    expect(run("thanks @anna!").out.mentions).toEqual(["@anna:example.com"]);
  });

  it("takes the longest whole name first", () => {
    // "@Bob" alone is Bob's whole name and Bob Lind's first word: left as text.
    expect(run("@Bob Lind and @Bob").mentions.map((m) => m.userId)).toEqual(["@bob2:example.com"]);
    expect(run("@Bob Lind and @Bob").text).toBe("@Bob Lind and @Bob");
  });

  it("matches a Matrix ID's local part and a full Matrix ID", () => {
    expect(run("ping @carol79").text).toBe("ping @Carol Meyer");
    const full = run("ping @carol79:example.org.");
    expect(full.text).toBe("ping @Carol Meyer.");
    expect(full.out.mentions).toEqual(["@carol79:example.org"]);
    // An ID that is not in the room stays text.
    expect(run("ping @zed:example.org").mentions).toEqual([]);
  });

  it("leaves ambiguous names and no match as text", () => {
    // Two members called Dave.
    expect(run("@Dave hi").mentions).toEqual([]);
    // A first word two share.
    const twoCarls = [...MEMBERS, { user_id: "@carl1:example.com", name: "Carl A" }, { user_id: "@carl2:example.com", name: "Carl B" }];
    expect(run("@Carl hi", twoCarls).mentions).toEqual([]);
    expect(run("@Nobody hi").mentions).toEqual([]);
    expect(run("@Nobody hi").out.formatted).toBeNull();
    // A longer word that only starts like a name.
    expect(run("@Annabel hi").mentions).toEqual([]);
  });

  it("never mentions the user, and their own name makes a shared one ambiguous", () => {
    expect(run("@Eva Holm hi").mentions).toEqual([]);
    const evas = [...MEMBERS, { user_id: "@eva2:example.com", name: "Eva Lund" }];
    expect(run("@Eva hi", evas).mentions).toEqual([]);
    expect(run("@Eva Lund hi", evas).mentions.map((m) => m.userId)).toEqual(["@eva2:example.com"]);
    // Their own ID in the member list is skipped too.
    expect(run("@eva:example.com", [...MEMBERS, { user_id: "@eva:example.com", name: "Eva Holm" }]).mentions).toEqual([]);
  });

  it("leaves code, addresses and mail addresses alone", () => {
    expect(run("run `@Anna Berg` now").mentions).toEqual([]);
    expect(run("```\n@Anna Berg\n```").mentions).toEqual([]);
    expect(run("mail anna@example.com").mentions).toEqual([]);
    expect(run("see https://example.com/@anna and mailto:x@anna").mentions).toEqual([]);
    expect(run("```\ncode\n```\n@Dave2 after").mentions.map((m) => m.userId)).toEqual(["@dave2:example.com"]);
  });

  it("keeps picked mentions and adds the typed ones once", () => {
    const picked = [{ userId: "@carol79:example.org", name: "Carol Meyer" }];
    const r = autoMention("@Carol Meyer and @Anna and @anna", picked, MEMBERS, OWN);
    expect(r.text).toBe("@Carol Meyer and @Anna Berg and @Anna Berg");
    expect(r.mentions.map((m) => m.userId)).toEqual(["@carol79:example.org", "@anna:example.com"]);
  });

  it("leaves a whole name and a first word that disagree as text", () => {
    const room: ChatMember[] = [
      { user_id: "@ann1:example.com", name: "Ann" },
      { user_id: "@ann2:example.com", name: "Ann Lee" },
    ];
    expect(run("@Ann hi", room).mentions).toEqual([]);
    expect(run("@Ann Lee hi", room).mentions.map((m) => m.userId)).toEqual(["@ann2:example.com"]);
    // Alone in the room, Ann is Ann.
    expect(run("@Ann hi", [room[0]]).mentions.map((m) => m.userId)).toEqual(["@ann1:example.com"]);
  });

  it("does not take a name the next word may go on from", () => {
    const room: ChatMember[] = [
      { user_id: "@bo:example.com", name: "Bo Ek" },
      { user_id: "@bo2:example.com", name: "Bo Ek Lindqvist" },
    ];
    expect(run("@Bo Ek Lindq is late", room).mentions).toEqual([]);
    expect(run("@Bo Ek Lindqvist is late", room).mentions.map((m) => m.userId)).toEqual(["@bo2:example.com"]);
    expect(run("@Bo Ek is late", room).mentions.map((m) => m.userId)).toEqual(["@bo:example.com"]);
    expect(run("@Bo Ek, is late", room).mentions.map((m) => m.userId)).toEqual(["@bo:example.com"]);
  });

  it("needs a space, punctuation or the end after a whole name", () => {
    const room: ChatMember[] = [{ user_id: "@zoe:example.com", name: "Zoe Park" }];
    expect(run("@Zoe Park! hi", room).mentions).toHaveLength(1);
    expect(run("@Zoe Park", room).mentions).toHaveLength(1);
    // A combining mark or a joiner glued on: not her name.
    expect(run("@Zoe Park\u0301 hi", room).text).toBe("@Zoe Park\u0301 hi");
    expect(run("@Zoe Park\u200d hi", room).text).toBe("@Zoe Park\u200d hi");
  });

  it("does not trust a styled-letter match when someone matches as written", () => {
    // Bold math letters fold to "Mia" (NFKD).
    const room: ChatMember[] = [
      { user_id: "@fake:example.com", name: "\u{1D40C}\u{1D422}\u{1D41A}" },
      { user_id: "@mia:example.com", name: "Mia Holm" },
    ];
    expect(run("@Mia hi", room).mentions).toEqual([]);
    // Alone, the styled name still matches.
    expect(run("@Mia hi", [room[0]]).mentions.map((m) => m.userId)).toEqual(["@fake:example.com"]);
  });

  it("never makes @all, @here or @room a member", () => {
    const room: ChatMember[] = [
      { user_id: "@all:example.com", name: "All" },
      { user_id: "@here:example.com", name: "Here Now" },
      { user_id: "@room:example.com", name: "Room" },
    ];
    for (const t of ["@all hi", "@here hi", "@room hi", "@All hi"]) expect(run(t, room).mentions).toEqual([]);
    // The full Matrix ID still is the person.
    expect(run("@here:example.com hi", room).mentions.map((m) => m.userId)).toEqual(["@here:example.com"]);
  });

  it("in a room with more members than listed, only whole names count", () => {
    const r = autoMention("@anna and @Anna Berg", [], MEMBERS, OWN, { truncated: true });
    expect(r.text).toBe("@anna and @Anna Berg");
    expect(r.mentions.map((m) => m.userId)).toEqual(["@anna:example.com"]);
  });

  it("drops an edit inside an earlier one", () => {
    const room: ChatMember[] = [
      { user_id: "@x:example.com", name: "Team (@Lo)" },
      { user_id: "@lo:example.com", name: "Lo" },
    ];
    const r = run("@Team (@Lo) hi", room);
    expect(r.mentions.map((m) => m.userId)).toEqual(["@x:example.com"]);
    expect(r.text).toBe("@Team (@Lo) hi");
  });

  it("finds the @s that could be mentions", () => {
    expect(mentionTokens("a@b.c (@Anna) `@x` @").map((tk) => tk.word)).toEqual(["Anna"]);
    expect(mentionTokens("@Carol Meyer", [{ userId: "@c:example.org", name: "Carol Meyer" }])).toEqual([]);
  });
});

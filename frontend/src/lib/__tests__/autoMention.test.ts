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
    expect(run("@Bob Lind and @Bob").mentions.map((m) => m.userId)).toEqual(["@bob2:example.com", "@bob:example.com"]);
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
    // "Bob" alone is a whole name, so it is Bob, not Bob Lind; a first word two share is not.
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
    expect(run("```\ncode\n```\n@Bob after").mentions.map((m) => m.userId)).toEqual(["@bob:example.com"]);
  });

  it("keeps picked mentions and adds the typed ones once", () => {
    const picked = [{ userId: "@carol79:example.org", name: "Carol Meyer" }];
    const r = autoMention("@Carol Meyer and @Bob and @bob", picked, MEMBERS, OWN);
    expect(r.text).toBe("@Carol Meyer and @Bob and @Bob");
    expect(r.mentions.map((m) => m.userId)).toEqual(["@carol79:example.org", "@bob:example.com"]);
  });

  it("finds the @s that could be mentions", () => {
    expect(mentionTokens("a@b.c (@Anna) `@x` @").map((tk) => tk.word)).toEqual(["Anna"]);
    expect(mentionTokens("@Carol Meyer", [{ userId: "@c:example.org", name: "Carol Meyer" }])).toEqual([]);
  });
});

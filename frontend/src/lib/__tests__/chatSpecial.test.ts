import { describe, expect, it } from "vitest";
import { shownLabel } from "@/lib/chat";
import { contactInput, isSpecial, parseVCards, runSender, sameRun, vcardFileName } from "@/lib/chatSpecial";
import type { ChatMessage } from "@/types/chat";

const msg = (over: Partial<ChatMessage>): ChatMessage => ({
  event_id: "$e",
  sender: "@slackbot:chat.example.com",
  sender_name: "Bot",
  own: false,
  ts: 0,
  body: "x",
  kind: "message",
  msgtype: "m.text",
  ...over,
});

describe("parseVCards", () => {
  it("reads WhatsApp's vCard (grouped, folded lines, escapes)", () => {
    const vcf = [
      "BEGIN:VCARD",
      "VERSION:3.0",
      "N:Svensson;Anna;;;",
      "FN:Anna Svensson",
      "item1.TEL;waid=46700000000:+46 70 000 00 00",
      "item1.X-ABLabel:Mobile",
      "TEL;TYPE=WORK,VOICE:+46 8 000 00",
      "EMAIL;TYPE=INTERNET:anna@exam",
      " ple.com",
      "ORG:Example AB\\, Inc;Sales",
      "END:VCARD",
    ].join("\r\n");
    expect(parseVCards(vcf)).toEqual([
      {
        name: "Anna Svensson",
        phones: [
          { types: [], value: "+46 70 000 00 00" },
          { types: ["work"], value: "+46 8 000 00" },
        ],
        emails: [{ types: [], value: "anna@example.com" }],
        company: "Example AB, Inc",
      },
    ]);
  });

  it("takes the name from N without FN, reads several cards and skips empty ones", () => {
    const vcf = "BEGIN:VCARD\nN:Berg;Bob;;;\nTEL;type=CELL:070\nEND:VCARD\nBEGIN:VCARD\nNOTE:nothing\nEND:VCARD\nBEGIN:VCARD\nFN:Carol\nEND:VCARD\n";
    const cards = parseVCards(vcf);
    expect(cards.map((c) => c.name)).toEqual(["Bob Berg", "Carol"]);
    expect(cards[0].phones).toEqual([{ types: ["cell"], value: "070" }]);
    expect(parseVCards("not a card")).toEqual([]);
  });

  it("reads vCard 2.1 from Android: quoted-printable names, charsets and soft line breaks", () => {
    const vcf = [
      "BEGIN:VCARD",
      "VERSION:2.1",
      "N;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:=C3=85ngstr=C3=B6m;=C3=85sa;;;",
      "FN;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:=C3=85sa =C3=85ngstr=C3=B6m",
      "TEL;CELL;PREF:+46700000001",
      "EMAIL;HOME:asa@example.com",
      "NOTE;ENCODING=QUOTED-PRINTABLE:Tr=C3=A4ffas p=C3=A5 jobbet, ring f=C3=B6rst =",
      "och sedan igen",
      "ADR;HOME;CHARSET=ISO-8859-1;ENCODING=QUOTED-PRINTABLE:;;Storgatan 1;G=F6teborg;;411 01;Sverige",
      "BDAY:1990-04-01",
      "END:VCARD",
      "BEGIN:VCARD",
      "VERSION:2.1",
      "N;QUOTED-PRINTABLE;CHARSET=UTF-8:M=C3=BCller;J=C3=B6rg",
      "TEL;WORK:+49300000000",
      "END:VCARD",
    ].join("\r\n");
    const cards = parseVCards(vcf);
    expect(cards).toHaveLength(2);
    expect(cards[0].name).toBe("Åsa Ångström");
    expect(cards[0].phones).toEqual([{ types: ["cell"], value: "+46700000001" }]);
    expect(cards[0].emails).toEqual([{ types: ["home"], value: "asa@example.com" }]);
    expect(cards[0].notes).toBe("Träffas på jobbet, ring först och sedan igen");
    expect(cards[0].addresses).toEqual([
      { types: ["home"], street: "Storgatan 1", city: "Göteborg", region: "", postal_code: "411 01", country: "Sverige" },
    ]);
    expect(cards[0].birthday).toBe("1990-04-01");
    expect(cards[1].name).toBe("Jörg Müller");
    // A plain value with "=" in it is left as it is.
    expect(parseVCards("BEGIN:VCARD\nFN:A=B=\nTEL:1\nEND:VCARD")[0].name).toBe("A=B=");
  });

  it("saves the first address as the contact's main one", () => {
    const input = contactInput({ name: "Anna", phones: [{ types: ["cell"], value: "070" }], emails: [{ types: ["home"], value: "a@example.com" }, { types: [], value: "b@example.com" }], company: "" });
    expect(input).toEqual({ name: "Anna", email: "a@example.com", email_kind: { types: ["home"] }, emails: [{ types: [], value: "b@example.com" }], phones: [{ types: ["cell"], value: "070" }], company: undefined });
    expect(vcardFileName("Anna.vcf")).toBe("Anna");
  });
});

describe("runs and special kinds", () => {
  it("starts a new run for another bot profile or after a system line", () => {
    const a = msg({ profile_id: "B1" });
    expect(sameRun(a, msg({ profile_id: "B1" }))).toBe(true);
    expect(sameRun(a, msg({ profile_id: "B2" }))).toBe(false);
    expect(sameRun(msg({}), msg({}))).toBe(true);
    expect(sameRun(msg({ kind: "system" }), msg({}))).toBe(false);
    expect(sameRun(undefined, msg({}))).toBe(false);
    expect(runSender(msg({}))).toBe("@slackbot:chat.example.com");
  });

  it("knows which kinds show special content", () => {
    expect(isSpecial(msg({ kind: "waiting" }))).toBe(true);
    expect(isSpecial(msg({ kind: "poll", poll: null }))).toBe(false);
    expect(isSpecial(msg({ kind: "poll", poll: { question: "Q", options: [], max_selections: 1, disclosed: true } }))).toBe(true);
    expect(isSpecial(msg({ kind: "media", contact: true }))).toBe(true);
    expect(isSpecial(msg({ kind: "media" }))).toBe(false);
    expect(isSpecial(msg({ kind: "system" }))).toBe(false);
  });

  it("labels the new kinds in the chat list", () => {
    expect(shownLabel({ kind: "call", call_missed: true, body: "Call missed" })).toEqual({ key: "callMissed" });
    expect(shownLabel({ kind: "call", call_missed: true, call_type: "video", body: "x" })).toEqual({ key: "callMissedVideo" });
    expect(shownLabel({ kind: "system", system: "timer", body: "Turned off disappearing messages" })).toBeNull();
    expect(shownLabel({ kind: "waiting", body: "Decrypting message from WhatsApp failed" })).toEqual({ key: "waitingMessage" });
    expect(shownLabel({ kind: "unsupported", body: "x" })).toEqual({ key: "unsupportedInApp" });
    expect(shownLabel({ kind: "view_once", body: "x" })).toEqual({ key: "viewOnce" });
    expect(shownLabel({ kind: "media", msgtype: "m.file", filename: "Anna.vcf", contact: true, body: null })).toEqual({ key: "contactNamed", name: "Anna" });
  });
});

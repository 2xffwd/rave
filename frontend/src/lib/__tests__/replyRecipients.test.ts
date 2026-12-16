import { describe, expect, it } from "vitest";
import { formatRecipients, parseAddressList, replyRecipients, type ReplyRecipientSource } from "../replyRecipients";

const ME = ["me@example.com", "alias@example.org", "me@fetched.example.net"];

function msg(over: Partial<ReplyRecipientSource> = {}): ReplyRecipientSource {
  return {
    from_address: "anna@example.com",
    from_name: "Anna",
    to_addresses: [{ address: "me@example.com", name: "Me" }],
    cc_addresses: [],
    raw_headers: "Message-ID: <m@example.com>",
    ...over,
  };
}

const addrs = (list: { address: string }[]) => list.map((a) => a.address);

describe("parseAddressList", () => {
  it("reads names, quoted names with commas and escaped quotes, and bare addresses", () => {
    expect(parseAddressList('Anna <anna@example.com>, "Svensson, Bo \\"B\\"" <bo@example.com>, cy@example.com')).toEqual([
      { name: "Anna", address: "anna@example.com" },
      { name: 'Svensson, Bo "B"', address: "bo@example.com" },
      { name: null, address: "cy@example.com" },
    ]);
  });

  it("reads groups and drops comments and empty groups", () => {
    expect(parseAddressList("Team: a@example.com, B <b@example.com>;, undisclosed-recipients:;, c@example.com (Cy)")).toEqual([
      { name: null, address: "a@example.com" },
      { name: "B", address: "b@example.com" },
      { name: null, address: "c@example.com" },
    ]);
  });

  it("decodes encoded words in names", () => {
    expect(parseAddressList("=?utf-8?Q?Bj=C3=B6rn?= <bjorn@example.com>")).toEqual([{ name: "Björn", address: "bjorn@example.com" }]);
    expect(parseAddressList("=?UTF-8?B?w4VzYQ==?= <asa@example.com>")).toEqual([{ name: "Åsa", address: "asa@example.com" }]);
  });

  it("is empty for nothing or no address", () => {
    expect(parseAddressList(null)).toEqual([]);
    expect(parseAddressList("")).toEqual([]);
    expect(parseAddressList("nobody")).toEqual([]);
  });
});

describe("replyRecipients", () => {
  it("other sender: Reply goes to From", () => {
    expect(replyRecipients(msg(), ME)).toEqual({ to: [{ name: "Anna", address: "anna@example.com" }], cc: [] });
  });

  it("other sender: Reply all adds To and Cc without you", () => {
    const m = msg({
      to_addresses: [{ address: "me@example.com", name: "Me" }, { address: "bo@example.com", name: "Bo" }],
      cc_addresses: [{ address: "cy@example.com", name: null }, { address: "anna@example.com", name: "Anna" }],
    });
    const r = replyRecipients(m, ME, { all: true });
    expect(addrs(r.to)).toEqual(["anna@example.com"]);
    expect(r.cc).toEqual([{ name: "Bo", address: "bo@example.com" }, { name: null, address: "cy@example.com" }]);
  });

  it("other sender with Reply-To: Reply goes to Reply-To", () => {
    const m = msg({ raw_headers: "Message-ID: <m@x>\r\nReply-To: Help Desk <help@example.com>\r\nSubject: x" });
    expect(replyRecipients(m, ME).to).toEqual([{ name: "Help Desk", address: "help@example.com" }]);
  });

  it("mailing list Reply-To different from From: Reply all goes to the list and drops the duplicate", () => {
    const m = msg({
      raw_headers: "Reply-To: \"Dev, list\"\r\n <dev@lists.example.com>",
      to_addresses: [{ address: "DEV@lists.example.com", name: null }],
      cc_addresses: [{ address: "me@example.com", name: null }, { address: "bo@example.com", name: null }],
    });
    expect(replyRecipients(m, ME).to).toEqual([{ name: "Dev, list", address: "dev@lists.example.com" }]);
    const all = replyRecipients(m, ME, { all: true });
    expect(addrs(all.to)).toEqual(["dev@lists.example.com"]);
    expect(addrs(all.cc)).toEqual(["bo@example.com"]);
  });

  it("own sent message to one person: Reply goes to that person", () => {
    const m = msg({ from_address: "me@example.com", from_name: "Me", to_addresses: [{ address: "bo@example.com", name: "Bo" }] });
    expect(replyRecipients(m, ME)).toEqual({ to: [{ name: "Bo", address: "bo@example.com" }], cc: [] });
    expect(replyRecipients(m, ME, { all: true })).toEqual({ to: [{ name: "Bo", address: "bo@example.com" }], cc: [] });
  });

  it("own message ignores its Reply-To", () => {
    const m = msg({
      from_address: "me@example.com",
      to_addresses: [{ address: "bo@example.com", name: null }],
      raw_headers: "Reply-To: me@example.com",
    });
    expect(addrs(replyRecipients(m, ME).to)).toEqual(["bo@example.com"]);
  });

  it("own message with To and Cc: Reply to To, Reply all keeps Cc, both without you", () => {
    const m = msg({
      from_address: "me@example.com",
      to_addresses: [{ address: "bo@example.com", name: null }, { address: "cy@example.com", name: null }, { address: "alias@example.org", name: null }],
      cc_addresses: [{ address: "di@example.com", name: null }, { address: "Me@Example.com", name: null }, { address: "bo@example.com", name: null }],
    });
    expect(addrs(replyRecipients(m, ME).to)).toEqual(["bo@example.com", "cy@example.com"]);
    const all = replyRecipients(m, ME, { all: true });
    expect(addrs(all.to)).toEqual(["bo@example.com", "cy@example.com"]);
    expect(addrs(all.cc)).toEqual(["di@example.com"]);
  });

  it("note to self: replying goes back to you", () => {
    const m = msg({ from_address: "me@example.com", from_name: "Me", to_addresses: [{ address: "me@example.com", name: "Me" }] });
    expect(replyRecipients(m, ME)).toEqual({ to: [{ name: "Me", address: "me@example.com" }], cc: [] });
    expect(replyRecipients(m, ME, { all: true })).toEqual({ to: [{ name: "Me", address: "me@example.com" }], cc: [] });
  });

  it("from you to you with someone else's Reply-To (a website form): Reply goes to the Reply-To", () => {
    const m = msg({
      from_address: "me@example.com",
      from_name: "Website",
      to_addresses: [{ address: "me@example.com", name: null }],
      raw_headers: "Reply-To: Visitor <visitor@example.net>",
    });
    expect(replyRecipients(m, ME)).toEqual({ to: [{ name: "Visitor", address: "visitor@example.net" }], cc: [] });
    expect(replyRecipients(m, ME, { all: true })).toEqual({ to: [{ name: "Visitor", address: "visitor@example.net" }], cc: [] });
  });

  it("from you to you with only your own addresses in Reply-To stays a note to self", () => {
    const m = msg({
      from_address: "me@example.com",
      from_name: "Me",
      to_addresses: [{ address: "me@example.com", name: "Me" }],
      raw_headers: "Reply-To: alias@example.org",
    });
    expect(addrs(replyRecipients(m, ME).to)).toEqual(["me@example.com"]);
  });

  it("alias identity or connected account as From counts as yours", () => {
    const alias = msg({ from_address: "Alias@Example.org", to_addresses: [{ address: "bo@example.com", name: null }] });
    expect(addrs(replyRecipients(alias, ME).to)).toEqual(["bo@example.com"]);
    const fetched = msg({ from_address: "me@fetched.example.net", to_addresses: [{ address: "cy@example.com", name: null }] });
    expect(addrs(replyRecipients(fetched, ME).to)).toEqual(["cy@example.com"]);
  });

  it("Reply all leaves out every one of your addresses", () => {
    const m = msg({
      to_addresses: [{ address: "ALIAS@example.org", name: null }, { address: "me@fetched.example.net", name: null }],
      cc_addresses: [{ address: "me@example.com", name: null }],
    });
    expect(replyRecipients(m, ME, { all: true }).cc).toEqual([]);
  });

  it("duplicates differing in case appear once, keeping a display name", () => {
    const m = msg({
      to_addresses: [{ address: "Bo@Example.com", name: null }, { address: "bo@example.com", name: "Bo" }],
      cc_addresses: [{ address: "BO@EXAMPLE.COM", name: null }, { address: "ANNA@example.com", name: null }],
    });
    expect(replyRecipients(m, ME, { all: true })).toEqual({
      to: [{ name: "Anna", address: "anna@example.com" }],
      cc: [{ name: "Bo", address: "Bo@Example.com" }],
    });
  });
});

describe("formatRecipients", () => {
  it("keeps safe names, quotes names with specials and drops names that would split on commas", () => {
    expect(
      formatRecipients([
        { name: "Anna Svensson", address: "anna@example.com" },
        { name: "Björn", address: "bjorn@example.com" },
        { name: "A. B.", address: "ab@example.com" },
        { name: "Svensson, Bo", address: "bo@example.com" },
        { name: 'Cy "C"', address: "cy@example.com" },
        { name: null, address: "di@example.com" },
        { name: "ev@example.com", address: "ev@example.com" },
      ]),
    ).toBe(
      'Anna Svensson <anna@example.com>, Björn <bjorn@example.com>, "A. B." <ab@example.com>, bo@example.com, cy@example.com, di@example.com, ev@example.com',
    );
  });
});

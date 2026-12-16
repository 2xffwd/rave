import { describe, expect, it } from "vitest";
import type { Identity } from "@/types/identity";
import { fetchedFromValue, looseAddress, replyIdentityId, stripPlus } from "../replyIdentity";

const identity = (id: number, email: string, patch: Partial<Identity> = {}): Identity => ({
  id,
  email,
  display_name: "",
  signature_html: "",
  is_default: false,
  created_at: "",
  updated_at: "",
  account_id: null,
  ...patch,
});

const identities = [
  identity(1, "anna@example.com", { is_default: true }),
  identity(2, "info@example.com"),
  identity(3, "anna@gmail.example", { account_id: 7 }),
  identity(4, "news@gmail.example", { account_id: 7 }),
  identity(5, "anna@work.example", { account_id: 8 }),
];
const accounts = [
  { id: 7, name: "Gmail", username: "anna@gmail.example" },
  { id: 8, name: "Jobb åäö", username: "anna@work.example" },
];
const message = (to: string[], cc: string[] = [], raw_headers = "") => ({
  to_addresses: to.map((address) => ({ address })),
  cc_addresses: cc.map((address) => ({ address })),
  raw_headers,
});

describe("the identity a reply is sent from", () => {
  it("is the address the mail was sent to (To or Cc), in any case", () => {
    expect(replyIdentityId(message(["someone@else.example"], ["INFO@example.com"]), identities, accounts)).toBe(2);
    expect(replyIdentityId(message(["Anna@Gmail.example"]), identities, accounts)).toBe(3);
  });

  it("falls back to an identity on the same domain, the mailbox's own first", () => {
    expect(replyIdentityId(message(["sales@example.com"]), identities, accounts)).toBe(1);
    expect(replyIdentityId(message(["support@work.example"]), identities, accounts)).toBe(5);
    expect(replyIdentityId(message(["x@other.example", "team@gmail.example"]), identities, accounts)).toBe(3);
  });

  it("prefers your own domain over the account that fetched it (forwarded to Gmail, fetched from there)", () => {
    expect(replyIdentityId(message(["sales@example.com"], [], "X-Rave-Fetched-From: Gmail\r\n"), identities, accounts)).toBe(1);
    // A connected account's domain does not win over the fetching account.
    expect(replyIdentityId(message(["boss@work.example"], [], "X-Rave-Fetched-From: Gmail\r\n"), identities, accounts)).toBe(3);
  });

  it("drops a sub-address when nothing matches exactly", () => {
    expect(stripPlus("Anna+News@Example.com")).toBe("anna@example.com");
    expect(replyIdentityId(message(["anna+shop@example.com"]), identities, accounts)).toBe(1);
    // An exact match wins over a stripped one.
    expect(replyIdentityId(message(["anna+x@example.com", "info@example.com"]), identities, accounts)).toBe(2);
  });

  it("is the identity of the account that fetched it, else", () => {
    const fetched = "X-Rave-Fetched-From: Gmail\r\nFrom: list@lists.example\r\n";
    expect(replyIdentityId(message(["list@lists.example"], [], fetched), identities, accounts)).toBe(3);
    // Names are written as ASCII, the rest as "?".
    expect(fetchedFromValue("Jobb åäö")).toBe("Jobb ???");
    const work = "X-Rave-Fetched-From: Jobb ???\r\nFrom: x@y.example\r\n";
    expect(replyIdentityId(message(["undisclosed-recipients:;"], [], work), identities, accounts)).toBe(5);
    // An account whose own address has no identity: its first one.
    const other = [{ id: 7, name: "Gmail", username: "someone@gmail.example" }];
    expect(replyIdentityId(message(["list@lists.example"], [], fetched), identities, other)).toBe(3);
  });

  it("is left to the default (null) when nothing points anywhere", () => {
    expect(replyIdentityId(message(["list@lists.example"]), identities, accounts)).toBeNull();
    expect(replyIdentityId(message(["list@lists.example"], [], "X-Rave-Fetched-From: Removed\r\n"), identities, accounts)).toBeNull();
    expect(replyIdentityId(message(["anna@example.com"]), [], accounts)).toBeNull();
    expect(replyIdentityId(message(["anna@example.com"]), undefined)).toBeNull();
  });

  it("is the account the server puts the message under, also without the fetch header (#80)", () => {
    // Forwarded into the mailbox or fetched by something else: no
    // X-Rave-Fetched-From, but the server knows the account (Delivered-To).
    const forwarded = { ...message(["list@lists.example"]), fetched_from: "Jobb ???" };
    expect(replyIdentityId(forwarded, identities, accounts)).toBe(5);
    // The server's account wins over a header naming another.
    const both = { ...message(["list@lists.example"], [], "X-Rave-Fetched-From: Gmail\r\n"), fetched_from: "Jobb ???" };
    expect(replyIdentityId(both, identities, accounts)).toBe(5);
    // A name no account has (removed): nothing from it.
    expect(replyIdentityId({ ...message(["list@lists.example"]), fetched_from: "Removed" }, identities, accounts)).toBeNull();
  });

  it("of an account with several addresses, the one the mail was delivered to", () => {
    const raw = "Delivered-To: news@gmail.example\r\nX-Rave-Fetched-From: Gmail\r\n";
    expect(replyIdentityId(message(["list@lists.example"], [], raw), identities, accounts)).toBe(4);
    expect(replyIdentityId({ ...message(["list@lists.example"], [], "Delivered-To: <News@Gmail.example>\r\n"), fetched_from: "Gmail" }, identities, accounts)).toBe(4);
  });

  it("is an identity in Delivered-To or X-Original-To (Bcc, lists, aliases)", () => {
    expect(replyIdentityId(message(["list@lists.example"], [], "X-Original-To: info@example.com\r\n"), identities, accounts)).toBe(2);
    const folded = "Delivered-To:\r\n anna+lists@work.example\r\nSubject: x\r\n";
    expect(replyIdentityId(message(["undisclosed-recipients:;"], [], folded), identities, accounts)).toBe(5);
  });

  it("compares Gmail addresses without dots and sub-addresses", () => {
    expect(looseAddress("A.N.N.A+x@GoogleMail.com")).toBe("anna@gmail.com");
    expect(looseAddress("<a.b+c@example.com>")).toBe("a.b@example.com");
    const gmail = [identity(1, "anna@example.com", { is_default: true }), identity(9, "anna.berg@gmail.com", { account_id: 3 })];
    expect(replyIdentityId(message(["annaberg@gmail.com"]), gmail, [])).toBe(9);
  });

  it("an account's mail without a linked identity: an identity with its address", () => {
    const unlinked = [identity(1, "anna@example.com", { is_default: true }), identity(6, "anna@mail.example")];
    const acc = [{ id: 4, name: "Mail", username: "Anna@Mail.example" }];
    expect(replyIdentityId({ ...message(["list@lists.example"]), fetched_from: "Mail" }, unlinked, acc)).toBe(6);
  });

  it("else the account being read: its mail in the inbox, or its own folder", () => {
    const listMail = message(["list@lists.example"]);
    const withFolders = [...accounts.slice(0, 1), { ...accounts[1], deliver_folder: "Work" }];
    expect(replyIdentityId(listMail, identities, withFolders, { folder: "INBOX", source: "8" })).toBe(5);
    expect(replyIdentityId(listMail, identities, withFolders, { folder: "Work", source: null })).toBe(5);
    expect(replyIdentityId(listMail, identities, withFolders, { folder: "INBOX", source: null })).toBeNull();
    // The mailbox's own mail: its own (default) identity, not an account's.
    const accountDefault = identities.map((i) => ({ ...i, is_default: i.id === 3 }));
    expect(replyIdentityId(listMail, accountDefault, withFolders, { folder: "INBOX", source: "direct" })).toBe(1);
    // What the message says wins over the view.
    expect(replyIdentityId(message(["anna@gmail.example"]), identities, withFolders, { source: "8" })).toBe(3);
  });

  it("guesses nothing from a public provider's domain (two Gmail accounts)", () => {
    const gmails = [
      identity(1, "anna@gmail.com", { is_default: true }),
      identity(2, "anna.work@gmail.com", { account_id: 5 }),
    ];
    const acc = [{ id: 5, name: "Work Gmail", username: "anna.work@gmail.com" }];
    // A newsletter to someone else's Gmail address, fetched by the second account.
    const raw = "X-Rave-Fetched-From: Work Gmail\r\n";
    expect(replyIdentityId(message(["someone@gmail.com"], [], raw), gmails, acc)).toBe(2);
    expect(replyIdentityId(message(["someone@gmail.com"]), gmails, acc)).toBeNull();
  });
});

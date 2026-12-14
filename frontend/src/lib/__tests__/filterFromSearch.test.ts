import { describe, expect, it } from "vitest";
import {
  applySetFor,
  searchToFilter,
  senderAddress,
  senderConditions,
  sieveCapable,
  sourceFromSearch,
  sourceFromSender,
  unusedLabel,
  withoutBodyConditions,
} from "../filterFromSearch";

describe("searchToFilter", () => {
  it("maps header operators to “contains”, negated to “does not contain”", () => {
    expect(searchToFilter('from:alice@example.com to:bob -cc:carol subject:"weekly report"').conditions).toEqual([
      { field: "from", op: "contains", value: "alice@example.com" },
      { field: "to", op: "contains", value: "bob" },
      { field: "cc", op: "not_contains", value: "carol" },
      { field: "subject", op: "contains", value: "weekly report" },
    ]);
  });

  it("has:attachment is the attachment check; -has:attachment has no equivalent", () => {
    expect(searchToFilter("has:attachment").conditions).toEqual([{ field: "has_attachment", op: "contains", value: "" }]);
    const r = searchToFilter("-has:attachment from:bob");
    expect(r.conditions).toEqual([{ field: "from", op: "contains", value: "bob" }]);
    expect(r.unused.map((u) => u.raw)).toEqual(["-has:attachment"]);
  });

  it("free text becomes one subject-or-body condition per word, a quoted phrase staying whole", () => {
    expect(searchToFilter('invoice "due date" from:shop@example.com').conditions).toEqual([
      { field: "from", op: "contains", value: "shop@example.com" },
      { field: "subject_or_body", op: "contains", value: "invoice" },
      { field: "subject_or_body", op: "contains", value: "due date" },
    ]);
  });

  it("folders, dates, read state, tags, attachment names and invites are not used", () => {
    const r = searchToFilter("from:bob in:Sent after:2024-01-01 before:2025 date:2024 is:unread tag:work filename:offer has:invite -newsletter");
    expect(r.conditions).toEqual([{ field: "from", op: "contains", value: "bob" }]);
    expect(r.unused.map((u) => u.raw)).toEqual([
      "in:Sent",
      "after:2024-01-01",
      "before:2025",
      "date:2024",
      "is:unread",
      "tag:work",
      "filename:offer",
      "has:invite",
      "-newsletter",
    ]);
    expect(r.unused.map(unusedLabel)).toContain("folder: Sent");
    expect(r.unused.map(unusedLabel)).toContain("-newsletter");
  });

  it("a search of only scope operators gives no conditions", () => {
    expect(searchToFilter("in:Archive is:flagged").conditions).toEqual([]);
  });
});

describe("where the rule runs", () => {
  it("body, subject-or-body and regex conditions, tags and no conditions keep a rule in Rave", () => {
    const move = [{ action_type: "move" as const, action_value: "News" }];
    expect(sieveCapable([{ field: "from", op: "contains", value: "a" }], move)).toBe(true);
    expect(sieveCapable([{ field: "from", op: "domain_equals", value: "example.com" }], move)).toBe(true);
    expect(sieveCapable([{ field: "body", op: "contains", value: "a" }], move)).toBe(false);
    expect(sieveCapable([{ field: "subject_or_body", op: "contains", value: "a" }], move)).toBe(false);
    expect(sieveCapable([{ field: "subject", op: "matches_regex", value: "a+" }], move)).toBe(false);
    expect(sieveCapable([{ field: "from", op: "contains", value: "a" }], [{ action_type: "tag", action_value: "t1" }])).toBe(false);
    expect(sieveCapable([], move)).toBe(false);
  });
});

describe("from a message", () => {
  it("takes the sender's address, or anyone at its domain", () => {
    expect(senderAddress("Alice Example <Alice@Example.com>")).toBe("alice@example.com");
    expect(sourceFromSender("alice@example.com")).toEqual({
      name: "alice@example.com",
      conditions: [{ field: "from", op: "contains", value: "alice@example.com" }],
      sender: "alice@example.com",
    });
    expect(senderConditions("alice@mail.example.com", true)).toEqual([{ field: "from", op: "domain_equals", value: "mail.example.com" }]);
    expect(senderConditions("no-domain", true)).toEqual([{ field: "from", op: "contains", value: "no-domain" }]);
  });
});

describe("the messages that match now", () => {
  it("are the search's results while the conditions are the search's", () => {
    const source = sourceFromSearch("from:bob  in:Sent");
    expect(applySetFor(source, source.conditions, "all")).toEqual({ query: "from:bob in:Sent" });
  });

  it("are what the edited conditions match, within the search's folders and dates", () => {
    const source = sourceFromSearch("from:bob in:Sent after:2024 is:unread");
    const edited = [{ field: "from" as const, op: "contains" as const, value: "carol" }];
    expect(applySetFor(source, edited, "all")).toEqual({
      query: "in:Sent after:2024 is:unread",
      rule: { conditions: edited, match_mode: "all" },
    });
    expect(applySetFor(source, source.conditions, "any")).toEqual({
      query: "in:Sent after:2024 is:unread",
      rule: { conditions: source.conditions, match_mode: "any" },
    });
  });

  it("from a message: what the sender conditions match anywhere", () => {
    const source = sourceFromSender("alice@example.com");
    expect(applySetFor(source, source.conditions, "all")).toEqual({ rule: { conditions: source.conditions, match_mode: "all" } });
  });

  it("none while a condition still lacks its value", () => {
    const source = sourceFromSearch("from:bob");
    expect(applySetFor(source, [...source.conditions, { field: "subject", op: "contains", value: " " }], "all")).toBeNull();
    expect(applySetFor(source, [], "all")).toBeNull();
  });
});

describe("filters in the server's Sieve script", () => {
  it("cannot look at the body: free text is listed as not used, and the conditions find the matches", () => {
    const source = withoutBodyConditions(sourceFromSearch('from:bob invoice "due date" in:Sent'));
    expect(source.conditions).toEqual([{ field: "from", op: "contains", value: "bob" }]);
    expect(source.unused?.map(unusedLabel)).toEqual(["folder: Sent", "invoice", '"due date"']);
    expect(source.query).toBeUndefined();
    expect(applySetFor(source, source.conditions, "all")).toEqual({ query: "in:Sent", rule: { conditions: source.conditions, match_mode: "all" } });
  });

  it("leaves a search without free text as it is", () => {
    const source = sourceFromSearch("from:bob");
    expect(withoutBodyConditions(source)).toBe(source);
  });
});

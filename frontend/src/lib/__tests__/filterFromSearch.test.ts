import { describe, expect, it } from "vitest";
import {
  applyFolder,
  applySetFor,
  earlierRuleTakes,
  rulesAbove,
  rulesBelowReaching,
  serverRulesFirst,
  ruleSummaryName,
  searchToFilter,
  senderAddress,
  senderConditions,
  sieveCapable,
  sourceFromSearch,
  sourceFromSender,
  unusedLabel,
  withoutBodyConditions,
} from "../filterFromSearch";
import type { FilterRule } from "@/types/filter";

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
    expect(applySetFor(source, source.conditions, "all")).toEqual({ asFilter: true, query: "from:bob in:Sent" });
  });

  it("are what the edited conditions match, within the search's folders and dates", () => {
    const source = sourceFromSearch("from:bob in:Sent after:2024 is:unread");
    const edited = [{ field: "from" as const, op: "contains" as const, value: "carol" }];
    expect(applySetFor(source, edited, "all")).toEqual({
      asFilter: true,
      query: "in:Sent after:2024 is:unread",
      rule: { conditions: edited, match_mode: "all" },
    });
    expect(applySetFor(source, source.conditions, "any")).toEqual({
      asFilter: true,
      query: "in:Sent after:2024 is:unread",
      rule: { conditions: source.conditions, match_mode: "any" },
    });
  });

  it("from a message: what the sender conditions match, as the filter would have seen it", () => {
    const source = sourceFromSender("alice@example.com");
    expect(applySetFor(source, source.conditions, "all")).toEqual({ asFilter: true, rule: { conditions: source.conditions, match_mode: "all" } });
    expect(applyFolder(source)).toBeNull();
  });

  it("name the folder the search names besides the inbox", () => {
    expect(applyFolder(sourceFromSearch("from:bob in:Sent"))).toBe("Sent");
    expect(applyFolder(sourceFromSearch('from:bob in:"Old work"'))).toBe("Old work");
    expect(applyFolder(sourceFromSearch("from:bob -in:Sent"))).toBeNull();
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
    expect(applySetFor(source, source.conditions, "all")).toEqual({ asFilter: true, query: "in:Sent", rule: { conditions: source.conditions, match_mode: "all" } });
  });

  it("leaves a search without free text as it is", () => {
    const source = sourceFromSearch("from:bob");
    expect(withoutBodyConditions(source)).toBe(source);
  });
});

describe("a rule above that takes the same mail", () => {
  const rule = (name: string, over: Partial<FilterRule>): FilterRule => ({
    id: name,
    name,
    enabled: true,
    priority: 0,
    conditions: [],
    match_mode: "all",
    actions: [{ action_type: "move", action_value: "INBOX" }],
    stop_processing: false,
    created_at: "",
    updated_at: "",
    ...over,
  });
  const bob = [{ field: "from" as const, op: "contains" as const, value: "bob@example.com" }];

  it("is found when its conditions are among the new rule's, or it has none", () => {
    const home = rule("Home", { conditions: [{ field: "from", op: "contains", value: "BOB@example.com" }] });
    expect(earlierRuleTakes([home], [...bob, { field: "has_attachment", op: "contains", value: "" }], "all")).toEqual({ rule: home, kind: "moves" });
    const all = rule("Everything", { conditions: [], actions: [{ action_type: "mark_read", action_value: null }], stop_processing: true });
    expect(earlierRuleTakes([all], bob, "all")).toEqual({ rule: all, kind: "stops" });
    const domain = rule("Example", { conditions: [{ field: "from", op: "domain_equals", value: "example.com" }] });
    expect(earlierRuleTakes([domain], bob, "all")?.rule).toBe(domain);
    const either = rule("Either", { match_mode: "any", conditions: [{ field: "subject", op: "contains", value: "x" }, ...bob] });
    expect(earlierRuleTakes([either], bob, "all")?.rule).toBe(either);
  });

  it("is not claimed when it may take other mail only, does not file or stop, is off or is Sieve text", () => {
    const narrower = rule("Narrower", { conditions: [...bob, { field: "subject", op: "contains", value: "invoice" }] });
    expect(earlierRuleTakes([narrower], bob, "all")).toBeNull();
    expect(earlierRuleTakes([rule("Other", { conditions: [{ field: "from", op: "contains", value: "carol" }] })], bob, "all")).toBeNull();
    expect(earlierRuleTakes([rule("Marks", { actions: [{ action_type: "mark_read", action_value: null }] })], bob, "all")).toBeNull();
    expect(earlierRuleTakes([rule("Off", { enabled: false })], bob, "all")).toBeNull();
    expect(earlierRuleTakes([rule("Raw", { raw: "if true { stop; }" })], bob, "all")).toBeNull();
    const home = rule("Home", { conditions: bob });
    expect(earlierRuleTakes([home], [...bob, { field: "to", op: "contains", value: "x" }], "any")).toBeNull();
  });

  it("only rules that run before the new one count", () => {
    const rules = [rule("Spam senders", {}), rule("A", {}), rule("B", {})];
    expect(rulesAbove(rules, { first: true, sieveMode: true }).map((r) => r.name)).toEqual(["Spam senders"]);
    expect(rulesAbove(rules, { first: true, sieveMode: false })).toEqual([]);
    expect(rulesAbove(rules, { first: false, sieveMode: true })).toHaveLength(3);
    expect(rulesAbove(rules, { editing: "B", first: false, sieveMode: false }).map((r) => r.name)).toEqual(["Spam senders", "A"]);
  });

  it("with ManageSieve push, the server's filing rules come before a rule only Rave runs, wherever they are listed", () => {
    // An older rule the server runs: anyone at shop.example → Shop.
    const shop = rule("Shop", { conditions: [{ field: "from", op: "domain_equals", value: "shop.example" }], actions: [{ action_type: "move", action_value: "Shop" }] });
    const bodyRule = { conditions: [{ field: "from" as const, op: "contains" as const, value: "orders@shop.example" }, { field: "subject_or_body" as const, op: "contains" as const, value: "invoice" }], actions: [{ action_type: "move" as const, action_value: "Bills" }] };
    const onServer = serverRulesFirst([shop, rule("Tags", { conditions: bodyRule.conditions, actions: [{ action_type: "tag", action_value: "t" }] })], bodyRule);
    expect(onServer.map((r) => r.name)).toEqual(["Shop"]);
    expect(earlierRuleTakes(onServer, bodyRule.conditions, "all")).toEqual({ rule: shop, kind: "moves" });
    // A rule the server can hold runs there in its place: no such warning.
    expect(serverRulesFirst([shop], { conditions: bodyRule.conditions.slice(0, 1), actions: bodyRule.actions })).toEqual([]);
    expect(serverRulesFirst([shop], { editing: "Shop", ...bodyRule })).toEqual([]);
  });

  it("finds the rules below that forward or answer, which stop processing hides mail from", () => {
    const fwd = rule("Forward all", { actions: [{ action_type: "forward", action_value: "bob@example.com" }] });
    const away = rule("Away", { raw: 'require "vacation";\nvacation :days 1 "Away";' });
    const plain = rule("Plain", {});
    const rules = [rule("Spam senders", {}), plain, fwd, away];
    expect(rulesBelowReaching(rules, { first: true, sieveMode: true }).map((r) => r.name)).toEqual(["Forward all", "Away"]);
    expect(rulesBelowReaching(rules, { editing: "Forward all", first: false, sieveMode: false }).map((r) => r.name)).toEqual(["Away"]);
    expect(rulesBelowReaching(rules, { first: false, sieveMode: false }), "a new rule from Settings goes last").toEqual([]);
    expect(rulesBelowReaching([plain, rule("Off", { enabled: false, actions: fwd.actions })], { first: true, sieveMode: false })).toEqual([]);
  });
});

describe("ruleSummaryName", () => {
  it("says what the rule takes and does", () => {
    expect(ruleSummaryName([{ field: "from", op: "contains", value: "nyhetsbrev" }], [{ action_type: "move", action_value: "Nyhetsbrev" }])).toBe(
      "From nyhetsbrev → Nyhetsbrev",
    );
    expect(
      ruleSummaryName([{ field: "from", op: "domain_equals", value: "example.com" }], [{ action_type: "tag", action_value: "t1" }], new Map([["t1", "Kvitto"]])),
    ).toBe("From @example.com → tag Kvitto");
    expect(
      ruleSummaryName(
        [
          { field: "subject", op: "not_contains", value: "digest" },
          { field: "has_attachment", op: "contains", value: "" },
          { field: "size", op: "greater_than", value: "100" },
        ],
        [{ action_type: "mark_read", action_value: null }, { action_type: "move", action_value: "&AMQ-rkiv" }],
      ),
    ).toBe("not Subject “digest”, With attachment → mark read, Ärkiv");
    expect(ruleSummaryName([{ field: "from", op: "contains", value: "" }], [])).toBe("");
    expect(ruleSummaryName([{ field: "subject_or_body", op: "contains", value: "x".repeat(100) }], []).length).toBe(80);
  });
});

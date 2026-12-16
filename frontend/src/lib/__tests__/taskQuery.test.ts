import { describe, expect, it } from "vitest";
import { isEmptyQuery, matchesTaskQuery, needsMarks, parseTaskQuery } from "../taskQuery";

const marks = {
  labels: [{ id: "l1", name: "Needs review", color: "red" as const }],
  milestones: [
    { id: "m1", name: "Release 1", state: "open" as const },
    { id: "m2", name: "Release 0", state: "released" as const },
  ],
};
const task = (over: object = {}) => ({ title: "Fix the login", notes: "Users see an error", number: 12, labels: ["l1"], milestone: "m1", ...over });

describe("the search over one list or board", () => {
  it("parses words and operators, quoted names too", () => {
    expect(parseTaskQuery('Login label:"Needs review" milestone:open #12 fix')).toEqual({ words: ["login", "fix"], labels: ["Needs review"], milestone: "open", number: 12 });
    expect(isEmptyQuery(parseTaskQuery("  "))).toBe(true);
    expect(needsMarks(parseTaskQuery("#3"))).toBe(false);
    expect(needsMarks(parseTaskQuery("label:x"))).toBe(true);
    // Not operators: an empty name, #0, a word with # inside.
    expect(parseTaskQuery("label: #0 a#1").words).toEqual(["label:", "#0", "a#1"]);
  });

  it("matches all words in the title or notes, any case", () => {
    expect(matchesTaskQuery(task(), parseTaskQuery("LOGIN error"), marks)).toBe(true);
    expect(matchesTaskQuery(task(), parseTaskQuery("login logout"), marks)).toBe(false);
  });

  it("matches the number, labels and milestones by name or id", () => {
    expect(matchesTaskQuery(task(), parseTaskQuery("#12"), marks)).toBe(true);
    expect(matchesTaskQuery(task(), parseTaskQuery("#13"), marks)).toBe(false);
    expect(matchesTaskQuery(task(), parseTaskQuery('label:"needs review"'), marks)).toBe(true);
    expect(matchesTaskQuery(task({ labels: [] }), parseTaskQuery("label:l1"), marks)).toBe(false);
    expect(matchesTaskQuery(task(), parseTaskQuery("label:unknown"), marks)).toBe(false);
    expect(matchesTaskQuery(task(), parseTaskQuery('milestone:"release 1"'), marks)).toBe(true);
    expect(matchesTaskQuery(task(), parseTaskQuery("milestone:open"), marks)).toBe(true);
    expect(matchesTaskQuery(task({ milestone: "m2" }), parseTaskQuery("milestone:open"), marks)).toBe(false);
    expect(matchesTaskQuery(task({ milestone: null }), parseTaskQuery("milestone:none"), marks)).toBe(true);
    expect(matchesTaskQuery(task({ milestone: "gone" }), parseTaskQuery("milestone:none"), marks)).toBe(true);
    // Without the board's names a label cannot match.
    expect(matchesTaskQuery(task(), parseTaskQuery("label:l1"))).toBe(false);
  });

  it("#N also finds the card that names GitHub #N, not one that only names a longer number", () => {
    const q = parseTaskQuery("#126");
    const card = (title: string, number: number) => ({ title, notes: "", number, labels: [], milestone: null });
    expect(matchesTaskQuery(card("PR #126: Mail list rows", 128), q)).toBe(true);
    expect(matchesTaskQuery(card("Something else", 126), q)).toBe(true);
    expect(matchesTaskQuery(card("PR #1260: Other", 7), q)).toBe(false);
    expect(matchesTaskQuery(card("Unrelated", 128), q)).toBe(false);
  });
});

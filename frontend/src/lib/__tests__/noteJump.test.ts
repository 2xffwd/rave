import { describe, expect, it } from "vitest";
import { jumpMatches, jumpPaths } from "@/lib/noteJump";
import type { NotebookTitle } from "@/types/generated/NotebookTitle";

const n = (id: string, title: string, parent_id: string | null = null, icon: string | null = null): NotebookTitle => ({ id, title, parent_id, icon });

// Newest change first, as the server lists them.
const TITLES = [
  n("m2", "Meeting notes", "w"),
  n("w", "Work", null, "💼"),
  n("m1", "Meeting notes", "h"),
  n("h", "Home"),
  n("g", "Garden plan", "h"),
  n("s", "Summit meeting", "w"),
  n("x", "Mörk choklad", "h"),
];

describe("the jump box's matching", () => {
  it("gives each note the path of its first place, from the top", () => {
    const paths = jumpPaths([...TITLES, n("deep", "Leaf", "m2")]);
    expect(paths.get("w")).toEqual([]);
    expect(paths.get("m2")).toEqual(["Work"]);
    expect(paths.get("deep")).toEqual(["Work", "Meeting notes"]);
  });

  it("stops at a loop or a parent it does not know", () => {
    const paths = jumpPaths([n("a", "A", "b"), n("b", "B", "a"), n("c", "C", "gone")]);
    expect(paths.get("a")).toEqual(["B"]);
    expect(paths.get("c")).toEqual([]);
  });

  it("lists the newest notes for no query", () => {
    expect(jumpMatches(TITLES, " ", 3).map((m) => m.note.id)).toEqual(["m2", "w", "m1"]);
  });

  it("ranks the title itself, then its start, a word's start, inside, then letters in order; newest first within a rank", () => {
    const ids = (q: string) => jumpMatches(TITLES, q).map((m) => m.note.id);
    expect(ids("work")).toEqual(["w"]);
    expect(ids("meet")).toEqual(["m2", "m1", "s"]);
    expect(ids("plan")).toEqual(["g"]);
    expect(ids("arde")).toEqual(["g"]);
    expect(ids("gpln")).toEqual(["g"]);
    expect(ids("meeting notes")).toEqual(["m2", "m1"]);
  });

  it("finds a title with accents by the letters without them, and tells same titles apart by their path", () => {
    expect(jumpMatches(TITLES, "mork").map((m) => m.note.id)).toEqual(["x"]);
    expect(jumpMatches(TITLES, "Meeting notes").map((m) => m.path)).toEqual([["Work"], ["Home"]]);
  });

  it("keeps to the limit", () => {
    expect(jumpMatches(TITLES, "", 2)).toHaveLength(2);
  });
});

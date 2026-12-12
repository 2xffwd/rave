import { describe, expect, it } from "vitest";
import { chordMatches, createMatcher, eventMatchesAny, formatBinding, isTypingTarget, parseChord } from "../engine";
import {
  ALLOWED_WHILE_TYPING,
  SHORTCUT_ACTIONS,
  SHORTCUT_GROUPS,
  SHORTCUT_PRESETS,
  isShortcutPreset,
  resolveBindings,
} from "../presets";

const key = (k: string, init: KeyboardEventInit = {}) => new KeyboardEvent("keydown", { key: k, ...init });

describe("chords", () => {
  it("letters ignore case but not Shift", () => {
    expect(chordMatches(parseChord("c"), key("c"))).toBe(true);
    expect(chordMatches(parseChord("c"), key("C", { shiftKey: true }))).toBe(false);
    expect(chordMatches(parseChord("Shift+I"), key("I", { shiftKey: true }))).toBe(true);
    expect(chordMatches(parseChord("Shift+I"), key("i"))).toBe(false);
  });

  it("modifiers must match exactly; Mod is Ctrl or ⌘", () => {
    expect(chordMatches(parseChord("Mod+k"), key("k", { ctrlKey: true }))).toBe(true);
    expect(chordMatches(parseChord("Mod+k"), key("k", { metaKey: true }))).toBe(true);
    expect(chordMatches(parseChord("Mod+k"), key("k"))).toBe(false);
    expect(chordMatches(parseChord("k"), key("k", { ctrlKey: true }))).toBe(false);
    expect(chordMatches(parseChord("Ctrl+r"), key("r", { metaKey: true }))).toBe(false);
    expect(chordMatches(parseChord("Ctrl+Shift+R"), key("R", { ctrlKey: true, shiftKey: true }))).toBe(true);
    expect(chordMatches(parseChord("Ctrl+Shift+R"), key("r", { ctrlKey: true }))).toBe(false);
  });

  it("symbols match the character, whatever Shift it took", () => {
    expect(chordMatches(parseChord("#"), key("#", { shiftKey: true }))).toBe(true);
    expect(chordMatches(parseChord("?"), key("?", { shiftKey: true }))).toBe(true);
    expect(chordMatches(parseChord("["), key("["))).toBe(true);
    expect(chordMatches(parseChord("#"), key("3", { shiftKey: true }))).toBe(false);
  });

  it("Alt shortcuts use the physical key (macOS types a symbol with Alt)", () => {
    expect(chordMatches(parseChord("Alt+q"), key("œ", { altKey: true, code: "KeyQ" }))).toBe(true);
    expect(chordMatches(parseChord("Ctrl+Alt+1"), key("¡", { ctrlKey: true, altKey: true, code: "Digit1" }))).toBe(true);
  });

  it("named keys", () => {
    expect(chordMatches(parseChord("Enter"), key("Enter"))).toBe(true);
    expect(chordMatches(parseChord("Mod+Enter"), key("Enter", { ctrlKey: true }))).toBe(true);
    expect(chordMatches(parseChord("Delete"), key("Delete", { shiftKey: true }))).toBe(false);
    expect(eventMatchesAny(["Mod+Enter"], key("Enter", { metaKey: true }))).toBe(true);
    expect(eventMatchesAny(undefined, key("Enter", { metaKey: true }))).toBe(false);
  });
});

describe("matcher", () => {
  const bindings = { goInbox: ["g i"], goSent: ["g t"], compose: ["c"], search: ["/", "Mod+k"], selectAll: ["* a"] } as const;

  function make(now = { t: 0 }) {
    return { m: createMatcher(bindings, { allowWhileTyping: ALLOWED_WHILE_TYPING, now: () => now.t, timeoutMs: 1000 }), now };
  }

  it("one key", () => {
    const { m } = make();
    expect(m.match(key("c"), false)).toEqual({ kind: "action", action: "compose" });
    expect(m.match(key("q"), false)).toEqual({ kind: "none" });
  });

  it("two-key sequences", () => {
    const { m } = make();
    expect(m.match(key("g"), false)).toEqual({ kind: "pending" });
    expect(m.match(key("t"), false)).toEqual({ kind: "action", action: "goSent" });
    expect(m.match(key("*", { shiftKey: true }), false)).toEqual({ kind: "pending" });
    // Shift on its own (on the way to another key) keeps the sequence going.
    expect(m.match(key("Shift", { shiftKey: true }), false)).toEqual({ kind: "pending" });
    expect(m.match(key("a"), false)).toEqual({ kind: "action", action: "selectAll" });
  });

  it("a sequence times out, and a wrong second key starts over", () => {
    const { m, now } = make();
    m.match(key("g"), false);
    now.t = 1500;
    expect(m.match(key("i"), false)).toEqual({ kind: "none" });
    m.match(key("g"), false);
    expect(m.match(key("c"), false)).toEqual({ kind: "action", action: "compose" });
    expect(m.isPending()).toBe(false);
  });

  it("is quiet while typing, except Ctrl/⌘ shortcuts allowed there", () => {
    const { m } = make();
    expect(m.match(key("c"), true)).toEqual({ kind: "none" });
    expect(m.match(key("/"), true)).toEqual({ kind: "none" });
    expect(m.match(key("g"), true)).toEqual({ kind: "none" });
    expect(m.match(key("k", { ctrlKey: true }), true)).toEqual({ kind: "action", action: "search" });
  });

  it("knows where text is typed", () => {
    const input = document.createElement("input");
    const checkbox = Object.assign(document.createElement("input"), { type: "checkbox" });
    const div = document.createElement("div");
    const editable = document.createElement("div");
    Object.defineProperty(editable, "isContentEditable", { value: true });
    expect(isTypingTarget(input)).toBe(true);
    expect(isTypingTarget(document.createElement("textarea"))).toBe(true);
    expect(isTypingTarget(editable)).toBe(true);
    expect(isTypingTarget(checkbox)).toBe(false);
    expect(isTypingTarget(div)).toBe(false);
    expect(isTypingTarget(null)).toBe(false);
  });
});

describe("presets", () => {
  it("every binding parses and every action is in a dialog group", () => {
    const grouped = SHORTCUT_GROUPS.flatMap((g) => g.actions);
    expect([...grouped].sort()).toEqual([...SHORTCUT_ACTIONS].sort());
    for (const p of SHORTCUT_PRESETS) {
      for (const list of Object.values(resolveBindings(p))) {
        for (const b of list ?? []) expect(formatBinding(b, false).flat().every(Boolean)).toBe(true);
      }
    }
  });

  it("no two actions of a set share a key", () => {
    for (const p of SHORTCUT_PRESETS) {
      const seen = new Map<string, string>();
      for (const [action, list] of Object.entries(resolveBindings(p))) {
        for (const b of list ?? []) {
          expect(seen.get(b.toLowerCase()), `${p}: ${b}`).toBeUndefined();
          seen.set(b.toLowerCase(), action);
        }
      }
    }
  });

  it("Gmail's keys", () => {
    const g = resolveBindings("gmail");
    expect(g.backToList).toContain("u");
    expect(g.markRead).toEqual(["Shift+I"]);
    expect(g.markUnread).toEqual(["Shift+U"]);
    expect(g.delete).toContain("#");
    expect(g.replyAll).toEqual(["a"]);
    expect(g.goInbox).toEqual(["g i"]);
    expect(g.selectAll).toEqual(["* a"]);
    expect(g.toggleRead).toBeUndefined();
    expect(g.mute).toEqual(["m"]);
  });

  it("mute: Gmail's m, Thunderbird's Ignore thread (k), none in Outlook", () => {
    expect(resolveBindings("thunderbird").mute).toEqual(["k"]);
    expect(resolveBindings("outlook").mute).toBeUndefined();
  });

  it("off has no keys; overrides go on top of a set", () => {
    expect(resolveBindings("off")).toEqual({});
    const r = resolveBindings("gmail", { compose: ["n"], spam: [] });
    expect(r.compose).toEqual(["n"]);
    expect(r.spam).toEqual([]);
    expect(r.reply).toEqual(["r"]);
    expect(isShortcutPreset("outlook")).toBe(true);
    expect(isShortcutPreset("vim")).toBe(false);
  });

  it("shows Ctrl or ⌘ and sequences as separate chords", () => {
    expect(formatBinding("Mod+Enter", false)).toEqual([["Ctrl", "Enter"]]);
    expect(formatBinding("Mod+Enter", true)).toEqual([["⌘", "Enter"]]);
    expect(formatBinding("g i", false)).toEqual([["G"], ["I"]]);
    expect(formatBinding("Shift+I", false)).toEqual([["Shift", "I"]]);
    expect(formatBinding("ArrowDown", false)).toEqual([["↓"]]);
  });
});

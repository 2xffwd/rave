import { beforeEach, describe, expect, it, vi } from "vitest";
import {
  activeTab,
  closeAllTabs,
  closeOtherTabs,
  closeTab,
  closeTabsToRight,
  cycleTab,
  dropNote,
  EMPTY_TABS,
  followNote,
  moveTab,
  newEmptyTab,
  NOTE_TABS_KEY,
  openInNewTab,
  parseNoteTabs,
  reopenClosedTab,
  togglePin,
  type NoteTabsState,
} from "../noteTabs";

/** The notes of the tabs in order, the active one marked with *, pinned with ^. */
function strip(s: NoteTabsState): string {
  return s.tabs.map((t) => `${t.pinned ? "^" : ""}${t.noteId ?? "∅"}${t.key === s.active ? "*" : ""}`).join(" ");
}

/** Tabs a, b, c, d (opened in new tabs), with `active` active. */
function four(active = "a"): NoteTabsState {
  let s = followNote(EMPTY_TABS, "a");
  for (const id of ["b", "c", "d"]) s = openInNewTab({ ...s, active: s.tabs[s.tabs.length - 1].key }, id, false);
  return { ...s, active: s.tabs.find((t) => t.noteId === active)!.key };
}

const keyOf = (s: NoteTabsState, noteId: string) => s.tabs.find((t) => t.noteId === noteId)!.key;

describe("note tabs → opening", () => {
  it("the first note opens a tab; the next one replaces it", () => {
    let s = followNote(EMPTY_TABS, "a");
    expect(strip(s)).toBe("a*");
    s = followNote(s, "b");
    expect(strip(s)).toBe("b*");
  });

  it("a pinned tab is not replaced: the note opens in a new tab beside the pinned ones", () => {
    let s = followNote(EMPTY_TABS, "a");
    s = togglePin(s, s.active!);
    s = followNote(s, "b");
    expect(strip(s)).toBe("^a b*");
  });

  it("a note already open in a tab goes to that tab (one tab per note)", () => {
    let s = four("d");
    s = followNote(s, "b");
    expect(strip(s)).toBe("a b* c d");
  });

  it("opens in a new tab right of the active one, in the background or made active", () => {
    let s = followNote(EMPTY_TABS, "a");
    s = openInNewTab(s, "b", false);
    expect(strip(s)).toBe("a* b");
    s = openInNewTab(s, "c", true);
    expect(strip(s)).toBe("a c* b");
    s = openInNewTab(s, "a", false);
    expect(strip(s)).toBe("a c* b");
  });

  it("+ adds one empty tab at the end; a note opened then fills it", () => {
    let s = four("b");
    s = newEmptyTab(s);
    expect(strip(s)).toBe("a b c d ∅*");
    expect(strip(newEmptyTab({ ...s, active: s.tabs[0].key }))).toBe("a b c d ∅*");
    s = followNote(s, "e");
    expect(strip(s)).toBe("a b c d e*");
  });
});

describe("note tabs → closing", () => {
  it("closing the active tab activates the one to its right, else its left", () => {
    let s = four("b");
    s = closeTab(s, s.active!);
    expect(strip(s)).toBe("a c* d");
    s = closeTab({ ...s, active: keyOf(s, "d") }, keyOf(s, "d"));
    expect(strip(s)).toBe("a c*");
    s = closeTab(s, keyOf(s, "a"));
    expect(strip(s)).toBe("c*");
    s = closeTab(s, keyOf(s, "c"));
    expect(s.tabs).toEqual([]);
    expect(s.active).toBeNull();
  });

  it("close other tabs, tabs to the right and all tabs leave the pinned ones", () => {
    let s = four("c");
    s = togglePin(s, keyOf(s, "d"));
    expect(strip(s)).toBe("^d a b c*");
    expect(strip(closeOtherTabs(s, keyOf(s, "b")))).toBe("^d b*");
    expect(strip(closeTabsToRight(s, keyOf(s, "a")))).toBe("^d a*");
    expect(strip(closeTabsToRight(s, keyOf(s, "c")))).toBe("^d a b c*");
    expect(strip(closeAllTabs(s))).toBe("^d*");
    expect(strip(closeAllTabs(four("a")))).toBe("");
  });

  it("reopens the last closed tab where it was, then the one before", () => {
    let s = four("a");
    s = closeTab(s, keyOf(s, "b"));
    s = closeTab(s, keyOf(s, "d"));
    expect(strip(s)).toBe("a* c");
    s = reopenClosedTab(s);
    expect(strip(s)).toBe("a c d*");
    s = reopenClosedTab(s);
    expect(strip(s)).toBe("a b* c d");
    expect(reopenClosedTab(s)).toBe(s);
  });

  it("reopens every tab of Close other tabs back in its place", () => {
    const start = four("a");
    let s = closeOtherTabs(start, start.active!);
    expect(strip(s)).toBe("a*");
    s = reopenClosedTab(s);
    expect(strip(s)).toBe("a b*");
    s = reopenClosedTab(reopenClosedTab(s));
    expect(strip(s)).toBe("a b c d*");
  });

  it("reopening a note open again meanwhile goes to its tab", () => {
    let s = four("a");
    s = closeTab(s, keyOf(s, "c"));
    s = followNote(s, "c");
    s = reopenClosedTab({ ...s, active: s.tabs[1].key });
    expect(activeTab(s)?.noteId).toBe("c");
    expect(s.tabs.filter((t) => t.noteId === "c")).toHaveLength(1);
  });

  it("a deleted note's tab closes and cannot be reopened", () => {
    let s = four("b");
    s = closeTab(s, keyOf(s, "d"));
    s = dropNote(s, "b");
    expect(strip(s)).toBe("a c*");
    s = dropNote(s, "d");
    expect(s.closed).toEqual([]);
    expect(dropNote(s, "zz")).toBe(s);
  });
});

describe("note tabs → pinning, moving and switching", () => {
  it("pinned tabs come first; unpinning puts a tab first after them", () => {
    let s = four("c");
    s = togglePin(s, keyOf(s, "c"));
    s = togglePin(s, keyOf(s, "a"));
    expect(strip(s)).toBe("^c* ^a b d");
    s = togglePin(s, keyOf(s, "c"));
    expect(strip(s)).toBe("^a c* b d");
  });

  it("dragging keeps a tab among the pinned or the unpinned ones", () => {
    let s = four("a");
    s = togglePin(s, keyOf(s, "a"));
    expect(strip(moveTab(s, keyOf(s, "d"), 0))).toBe("^a* d b c");
    expect(strip(moveTab(s, keyOf(s, "b"), 9))).toBe("^a* c d b");
    expect(strip(moveTab(s, keyOf(s, "a"), 3))).toBe("^a* b c d");
  });

  it("switches to the next and previous tab, round the end", () => {
    const s = four("d");
    expect(activeTab(cycleTab(s, 1))?.noteId).toBe("a");
    expect(activeTab(cycleTab(s, -1))?.noteId).toBe("c");
    const one = followNote(EMPTY_TABS, "a");
    expect(cycleTab(one, 1)).toBe(one);
  });
});

describe("note tabs → remembered on this device", () => {
  it("reads back what was saved and cleans a damaged value", () => {
    const start = four("c");
    const s = togglePin(start, keyOf(start, "b"));
    const again = parseNoteTabs(JSON.parse(JSON.stringify(s)));
    expect(again).toEqual(s);
    expect(parseNoteTabs("nonsense")).toEqual(EMPTY_TABS);
    const messy = parseNoteTabs({
      tabs: [
        { key: "k1", noteId: "a", pinned: false },
        { key: "k2", noteId: "../x", pinned: false },
        { key: "k3", noteId: "a", pinned: false },
        { key: "k4", noteId: "b", pinned: true },
        { key: "k5", noteId: null },
      ],
      active: "missing",
      closed: [{ noteId: "c", index: -3 }, { noteId: 5 }],
    });
    expect(messy.tabs.map((t) => `${t.key}:${t.noteId}`)).toEqual(["k4:b", "k1:a", "k5:null"]);
    expect(messy.active).toBe("k4");
    expect(messy.closed).toEqual([{ noteId: "c", pinned: false, index: 0 }]);
  });
});

describe("useNoteTabsStore", () => {
  beforeEach(() => {
    localStorage.clear();
    vi.resetModules();
  });

  it("restores the tabs, their order, pins and the active tab after a reload", async () => {
    const { useNoteTabsStore } = await import("@/stores/useNoteTabsStore");
    const st = useNoteTabsStore.getState();
    st.follow("a");
    st.openNew("b", true);
    st.openNew("c", false);
    st.togglePin(useNoteTabsStore.getState().tabs.find((t) => t.noteId === "c")!.key);
    st.close(useNoteTabsStore.getState().tabs.find((t) => t.noteId === "a")!.key);
    const saved = JSON.parse(localStorage.getItem(NOTE_TABS_KEY)!);
    expect(saved.tabs.map((t: { noteId: string }) => t.noteId)).toEqual(["c", "b"]);

    vi.resetModules();
    const reloaded = (await import("@/stores/useNoteTabsStore")).useNoteTabsStore.getState();
    expect(strip(reloaded)).toBe("^c b*");
    reloaded.reopen();
    const after = (await import("@/stores/useNoteTabsStore")).useNoteTabsStore.getState();
    expect(after.tabs.map((t) => t.noteId)).toEqual(["c", "a", "b"]);
    expect(activeTab(after)?.noteId).toBe("a");
  });
});

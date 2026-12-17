import { create } from "zustand";
import {
  activate,
  closeAllTabs,
  closeOtherTabs,
  closeTab,
  closeTabsToRight,
  cycleTab,
  dropNote,
  followNote,
  loadNoteTabs,
  moveTab,
  newEmptyTab,
  openInNewTab,
  reopenClosedTab,
  saveNoteTabs,
  togglePin,
  type NoteTabsState,
} from "@/lib/noteTabs";

/**
 * The Notes view's tabs (lib/noteTabs), remembered on this device like the
 * pane widths: which notes are open, their order, the pinned ones, the
 * active one and the last closed ones.
 */
interface NoteTabsStore extends NoteTabsState {
  /** Carry out a change (a function of lib/noteTabs) and remember the result. */
  apply: (fn: (s: NoteTabsState) => NoteTabsState) => void;
  follow: (noteId: string) => void;
  openNew: (noteId: string, activate: boolean) => void;
  newTab: () => void;
  activate: (key: string) => void;
  close: (key: string) => void;
  closeOthers: (key: string) => void;
  closeRight: (key: string) => void;
  closeAll: () => void;
  reopen: () => void;
  togglePin: (key: string) => void;
  move: (key: string, to: number) => void;
  cycle: (step: 1 | -1) => void;
  drop: (noteId: string) => void;
}

const state = (s: NoteTabsStore): NoteTabsState => ({ tabs: s.tabs, active: s.active, closed: s.closed });

export const useNoteTabsStore = create<NoteTabsStore>((set, get) => {
  const apply = (fn: (s: NoteTabsState) => NoteTabsState) => {
    const before = state(get());
    const next = fn(before);
    if (next === before || (next.tabs === before.tabs && next.active === before.active && next.closed === before.closed)) return;
    set({ tabs: next.tabs, active: next.active, closed: next.closed });
    saveNoteTabs(next);
  };
  return {
    ...loadNoteTabs(),
    apply,
    follow: (id) => apply((s) => followNote(s, id)),
    openNew: (id, on) => apply((s) => openInNewTab(s, id, on)),
    newTab: () => apply(newEmptyTab),
    activate: (key) => apply((s) => activate(s, key)),
    close: (key) => apply((s) => closeTab(s, key)),
    closeOthers: (key) => apply((s) => closeOtherTabs(s, key)),
    closeRight: (key) => apply((s) => closeTabsToRight(s, key)),
    closeAll: () => apply(closeAllTabs),
    reopen: () => apply(reopenClosedTab),
    togglePin: (key) => apply((s) => togglePin(s, key)),
    move: (key, to) => apply((s) => moveTab(s, key, to)),
    cycle: (step) => apply((s) => cycleTab(s, step)),
    drop: (id) => apply((s) => dropNote(s, id)),
  };
});

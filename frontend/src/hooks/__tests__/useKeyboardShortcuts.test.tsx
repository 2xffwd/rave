import { renderHook, act } from "@testing-library/react";
import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";

const { mockUiState, mockSearchData, mockMessages, updateFlags } = vi.hoisted(() => ({
  mockUiState: {
    activeFolder: "INBOX",
    selectedMessageUid: null as number | null,
    listCursorUid: null as number | null,
    searchActive: false,
    searchQuery: "",
    searchSortOrder: "date_desc" as const,
    selectMessage: vi.fn(),
    closeMessage: vi.fn(),
    setActiveFolder: vi.fn(),
    setSearchActive: vi.fn(),
    clearSearch: vi.fn(),
    setShortcutsOpen: vi.fn(),
    setCommandPaletteOpen: vi.fn(),
    setKeyboardNav: vi.fn(),
    readingPane: "right" as "right" | "bottom" | "off",
    viewMode: "mail" as "mail" | "settings" | "notes",
    setSettingsTab: vi.fn(),
    shortcutPreset: "gmail" as "gmail" | "outlook" | "thunderbird" | "off",
    selectedMessageUids: [] as number[],
    shortcutsOpen: false,
    commandPaletteOpen: false,
    globalSearchOpen: false,
    setGlobalSearchOpen: vi.fn(),
    setViewMode: vi.fn(),
    toggleBulkSelect: vi.fn(),
    selectAllMessages: vi.fn(),
    clearBulkSelection: vi.fn(),
    setMoveMenuOpen: vi.fn(),
    setTagMenuOpen: vi.fn(),
    setSnoozeMenuOpen: vi.fn(),
  },
  mockMessages: [] as { uid: number; folder_name: string; flags: string }[],
  updateFlags: vi.fn(),
  mockSearchData: {
    results: [],
  } as { results: never[]; data?: { pages: { results: { uid: number; folder_name: string; flags: string }[] }[] } },
}));

vi.mock("@/hooks/useTags", () => ({ useTagMessages: () => ({ data: undefined }) }));

vi.mock("@/stores/useUiStore", () => {
  const useUiStore = (selector: (state: typeof mockUiState) => unknown) => selector(mockUiState);
  useUiStore.getState = () => mockUiState;
  return { useUiStore };
});

vi.mock("@/hooks/useMessages", () => ({
  useMessage: vi.fn().mockReturnValue({ data: null }),
  useUpdateFlags: () => ({ mutate: updateFlags }),
  useMoveMessage: () => ({ mutate: vi.fn() }),
  useDeleteMessage: () => ({ mutate: vi.fn() }),
  useMessages: () => ({ data: { pages: [{ messages: mockMessages }] } }),
}));

vi.mock("@/hooks/useSearch", () => ({
  useSearch: () => mockSearchData,
}));

vi.mock("@/hooks/useIdentities", () => ({
  useIdentities: () => ({ data: [] }),
}));

vi.mock("@/hooks/useMyAddresses", () => ({ useMyAddresses: () => new Set(["me@example.com"]) }));
vi.mock("@/hooks/useReplyIdentity", () => ({
  useReplyIdentity: () => () => null,
}));

import { useKeyboardShortcuts } from "../useKeyboardShortcuts";
import { useConversationRowsStore } from "@/stores/useConversationRowsStore";
import { useShortcutHandlers } from "@/lib/shortcuts/handlers";

const press = (key: string, init: KeyboardEventInit = {}) =>
  act(() => {
    document.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init }));
  });

describe("useKeyboardShortcuts", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    document.body.innerHTML = "";
    mockUiState.setSearchActive.mockClear();
  });

  afterEach(() => {
    vi.runOnlyPendingTimers();
    vi.useRealTimers();
  });

  it("Ctrl/⌘+K and / open the global search in every set, the mail search field stays as it is", () => {
    const searchInput = document.createElement("input");
    searchInput.setAttribute("data-search-input", "");
    document.body.appendChild(searchInput);
    try {
      for (const preset of ["gmail", "outlook", "thunderbird"] as const) {
        mockUiState.shortcutPreset = preset;
        mockUiState.setGlobalSearchOpen.mockClear();
        const { unmount } = renderHook(() => useKeyboardShortcuts());
        press("k", { metaKey: true });
        press("k", { ctrlKey: true });
        press("/");
        act(() => {
          vi.runAllTimers();
        });
        expect(mockUiState.setGlobalSearchOpen.mock.calls, preset).toEqual([[true], [true], [true]]);
        expect(document.activeElement).not.toBe(searchInput);
        unmount();
      }
      expect(mockUiState.setSearchActive).not.toHaveBeenCalled();
    } finally {
      mockUiState.shortcutPreset = "gmail";
    }
  });

  it("the note tab keys (Alt+W, Alt+←/→, Alt+Shift+T) work in Notes, also while writing, and leave Ctrl+W to the browser", () => {
    const calls: string[] = [];
    const editor = document.createElement("div");
    editor.contentEditable = "true";
    document.body.appendChild(editor);
    mockUiState.viewMode = "notes";
    try {
      renderHook(() => {
        useKeyboardShortcuts();
        useShortcutHandlers("notes", {
          noteTabClose: () => void calls.push("close"),
          noteTabNext: () => void calls.push("next"),
          noteTabPrev: () => false,
          noteTabReopen: () => void calls.push("reopen"),
        });
      });
      editor.focus();
      const events: KeyboardEvent[] = [];
      const send = (key: string, init: KeyboardEventInit) =>
        act(() => {
          const e = new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true, ...init });
          events.push(e);
          editor.dispatchEvent(e);
        });
      send("w", { altKey: true, code: "KeyW" });
      send("ArrowRight", { altKey: true });
      send("T", { altKey: true, shiftKey: true, code: "KeyT" });
      send("w", { ctrlKey: true, code: "KeyW" });
      send("ArrowLeft", { altKey: true });
      expect(calls).toEqual(["close", "next", "reopen"]);
      expect(events.map((e) => e.defaultPrevented)).toEqual([true, true, true, false, false]);
      // Outside Notes the keys are not taken.
      mockUiState.viewMode = "mail";
      send("w", { altKey: true, code: "KeyW" });
      expect(calls).toHaveLength(3);
      expect(events[5].defaultPrevented).toBe(false);
    } finally {
      mockUiState.viewMode = "mail";
      editor.remove();
    }
  });

  it("Ctrl+K opens the global search from a text field; / is typed there", () => {
    const input = document.createElement("input");
    document.body.appendChild(input);
    input.focus();
    mockUiState.setGlobalSearchOpen.mockClear();
    renderHook(() => useKeyboardShortcuts());
    press("/");
    expect(mockUiState.setGlobalSearchOpen).not.toHaveBeenCalled();
    press("k", { ctrlKey: true });
    expect(mockUiState.setGlobalSearchOpen).toHaveBeenCalledWith(true);
    input.remove();
  });

  it("leaves the keys to the global search while it is open", () => {
    mockUiState.globalSearchOpen = true;
    mockUiState.setGlobalSearchOpen.mockClear();
    try {
      renderHook(() => useKeyboardShortcuts());
      press("/");
      press("?");
      expect(mockUiState.setGlobalSearchOpen).not.toHaveBeenCalled();
      expect(mockUiState.setShortcutsOpen).not.toHaveBeenCalled();
    } finally {
      mockUiState.globalSearchOpen = false;
    }
  });

  it("Outlook's Alt+Q and Thunderbird's Ctrl+Shift+K still focus the search of the view (in Settings the settings search)", () => {
    const mailSearch = document.createElement("input");
    mailSearch.setAttribute("data-search-input", "");
    const settingsSearch = document.createElement("input");
    settingsSearch.setAttribute("data-settings-search", "");
    // jsdom does no layout: make the field count as shown.
    Object.defineProperty(settingsSearch, "offsetParent", { get: () => document.body });
    document.body.append(mailSearch, settingsSearch);
    try {
      mockUiState.shortcutPreset = "outlook";
      const { unmount } = renderHook(() => useKeyboardShortcuts());
      act(() => {
        document.dispatchEvent(new KeyboardEvent("keydown", { key: "q", altKey: true }));
        vi.runAllTimers();
      });
      expect(document.activeElement).toBe(mailSearch);
      expect(mockUiState.setSearchActive).not.toHaveBeenCalled();
      unmount();

      mailSearch.blur();
      mockUiState.shortcutPreset = "thunderbird";
      mockUiState.viewMode = "settings";
      renderHook(() => useKeyboardShortcuts());
      act(() => {
        document.dispatchEvent(new KeyboardEvent("keydown", { key: "K", ctrlKey: true, shiftKey: true }));
        vi.runAllTimers();
      });
      expect(document.activeElement).toBe(settingsSearch);
      expect(mockUiState.setSettingsTab).not.toHaveBeenCalled();
    } finally {
      mockUiState.viewMode = "mail";
      mockUiState.shortcutPreset = "gmail";
    }
  });

  it("arrow keys blur search input and navigate, j/k allow typing", () => {
    const searchInput = document.createElement("input");
    searchInput.setAttribute("data-search-input", "");
    document.body.appendChild(searchInput);
    searchInput.focus();

    expect(document.activeElement).toBe(searchInput);

    mockUiState.searchActive = true;
    mockUiState.searchQuery = "world";

    renderHook(() => useKeyboardShortcuts());

    act(() => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "j" }));
    });

    expect(document.activeElement).toBe(searchInput);

    act(() => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "k" }));
    });

    expect(document.activeElement).toBe(searchInput);

    act(() => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown" }));
    });

    expect(document.activeElement).not.toBe(searchInput);

    mockUiState.searchActive = false;
    mockUiState.searchQuery = "";
    document.body.removeChild(searchInput);
  });

  it("leaves the keys alone while an attachment preview is open (also an attached message's)", () => {
    mockMessages.splice(0, mockMessages.length, { uid: 1, folder_name: "INBOX", flags: "" }, { uid: 2, folder_name: "INBOX", flags: "" });
    mockUiState.selectedMessageUid = 1;
    renderHook(() => useKeyboardShortcuts());
    const down = () => {
      const e = new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true });
      act(() => {
        document.dispatchEvent(e);
      });
      return e.defaultPrevented;
    };
    expect(down()).toBe(true);
    const preview = document.createElement("div");
    preview.setAttribute("data-attachment-preview", "");
    document.body.appendChild(preview);
    expect(down()).toBe(false);
    preview.remove();
    mockMessages.splice(0);
    mockUiState.selectedMessageUid = null;
  });

  it("Escape without a reading pane goes back from the open message to the search results", () => {
    mockUiState.readingPane = "off";
    mockUiState.selectedMessageUid = 7;
    mockUiState.searchActive = true;
    mockUiState.searchQuery = "world";
    mockUiState.closeMessage.mockClear();
    mockUiState.clearSearch.mockClear();

    renderHook(() => useKeyboardShortcuts());
    act(() => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    });

    expect(mockUiState.closeMessage).toHaveBeenCalled();
    expect(mockUiState.clearSearch).not.toHaveBeenCalled();

    mockUiState.readingPane = "right";
    mockUiState.selectedMessageUid = null;
    mockUiState.searchActive = false;
    mockUiState.searchQuery = "";
  });

  it("Escape with a reading pane still clears the search first", () => {
    mockUiState.readingPane = "right";
    mockUiState.selectedMessageUid = 7;
    mockUiState.searchActive = true;
    mockUiState.searchQuery = "world";
    mockUiState.selectMessage.mockClear();
    mockUiState.closeMessage.mockClear();
    mockUiState.clearSearch.mockClear();

    renderHook(() => useKeyboardShortcuts());
    act(() => {
      document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    });

    expect(mockUiState.clearSearch).toHaveBeenCalled();
    expect(mockUiState.selectMessage).not.toHaveBeenCalled();
    expect(mockUiState.closeMessage).not.toHaveBeenCalled();

    mockUiState.selectedMessageUid = null;
    mockUiState.searchActive = false;
    mockUiState.searchQuery = "";
  });

  describe("Gmail set", () => {
    beforeEach(() => {
      mockUiState.shortcutPreset = "gmail";
      mockUiState.selectedMessageUid = 7;
      mockUiState.selectedMessageUids = [];
      mockMessages.splice(0, mockMessages.length, { uid: 7, folder_name: "INBOX", flags: "\\Seen" }, { uid: 8, folder_name: "INBOX", flags: "" }, { uid: 9, folder_name: "INBOX", flags: "\\Flagged" });
      for (const fn of Object.values(mockUiState)) if (typeof fn === "function" && "mockClear" in fn) fn.mockClear();
      updateFlags.mockClear();
    });
    afterEach(() => {
      mockUiState.selectedMessageUid = null;
      mockUiState.selectedMessageUids = [];
      mockMessages.splice(0);
    });

    // Conversation view: the list publishes its lines, an expanded
    // conversation's messages (5 and 4, no rows of their own) among them.
    it("j / k step through an expanded conversation's messages", () => {
      act(() => useConversationRowsStore.getState().setOrder([
        { folder: "INBOX", uid: 7 },
        { folder: "INBOX", uid: 5 },
        { folder: "INBOX", uid: 4 },
        { folder: "INBOX", uid: 8 },
      ], 0));
      try {
        const { rerender } = renderHook(() => useKeyboardShortcuts());
        press("j");
        expect(mockUiState.selectMessage).toHaveBeenLastCalledWith(5);
        mockUiState.selectedMessageUid = 5;
        rerender();
        press("j");
        expect(mockUiState.selectMessage).toHaveBeenLastCalledWith(4);
        mockUiState.selectedMessageUid = 4;
        rerender();
        press("j");
        expect(mockUiState.selectMessage).toHaveBeenLastCalledWith(8);
        press("k");
        expect(mockUiState.selectMessage).toHaveBeenLastCalledWith(5);
        // A message shown by its collapsed conversation's row (at 1): from there.
        mockUiState.selectedMessageUid = 3;
        rerender();
        act(() => useConversationRowsStore.getState().setOrder([{ folder: "INBOX", uid: 7 }, { folder: "INBOX", uid: 9 }, { folder: "INBOX", uid: 8 }], 1));
        press("j");
        expect(mockUiState.selectMessage).toHaveBeenLastCalledWith(8);
      } finally {
        act(() => useConversationRowsStore.getState().setOrder(null));
      }
    });

    // Search results: the hit 7 in INBOX expanded into its conversation (no
    // hit itself: 6 in Sent and 5), opened 6 from the thread view.
    it("j / k in search results step through the conversation listed under a hit", () => {
      mockUiState.searchActive = true;
      mockUiState.searchQuery = "Invoice";
      mockSearchData.data = { pages: [{ results: [
        { uid: 9, folder_name: "INBOX", flags: "" },
        { uid: 7, folder_name: "INBOX", flags: "" },
        { uid: 2, folder_name: "Work", flags: "" },
      ] }] };
      mockUiState.activeFolder = "Sent";
      mockUiState.selectedMessageUid = 6;
      mockUiState.setActiveFolder.mockClear();
      act(() => useConversationRowsStore.getState().setSearchOrder([
        { folder: "INBOX", uid: 9 },
        { folder: "Sent", uid: 6 },
        { folder: "INBOX", uid: 7 },
        { folder: "INBOX", uid: 5 },
        { folder: "Work", uid: 2 },
      ], 1));
      try {
        const { rerender } = renderHook(() => useKeyboardShortcuts());
        // To the line under it (not the first or last hit, as before).
        press("j");
        expect(mockUiState.setActiveFolder).toHaveBeenLastCalledWith("INBOX");
        expect(mockUiState.selectMessage).toHaveBeenLastCalledWith(7);
        press("k");
        expect(mockUiState.selectMessage).toHaveBeenLastCalledWith(9);
        // Onto a message that is no hit, in its own folder.
        mockUiState.activeFolder = "INBOX";
        mockUiState.selectedMessageUid = 7;
        rerender();
        press("j");
        expect(mockUiState.selectMessage).toHaveBeenLastCalledWith(5);
      } finally {
        act(() => useConversationRowsStore.getState().setSearchOrder(null));
        mockUiState.searchActive = false;
        mockUiState.searchQuery = "";
        mockUiState.activeFolder = "INBOX";
        mockUiState.selectedMessageUid = null;
        delete mockSearchData.data;
      }
    });

    it("u goes back to the list (it no longer toggles read)", () => {
      renderHook(() => useKeyboardShortcuts());
      mockUiState.closeMessage.mockClear();
      press("u");
      expect(mockUiState.closeMessage).toHaveBeenCalled();
      expect(updateFlags).not.toHaveBeenCalled();
    });

    it("Shift+I and Shift+U mark the open message read and unread", () => {
      renderHook(() => useKeyboardShortcuts());
      press("I", { shiftKey: true });
      expect(updateFlags).toHaveBeenLastCalledWith({ folder: "INBOX", uid: 7, flags: ["\\Seen"], add: true });
      press("U", { shiftKey: true });
      expect(updateFlags).toHaveBeenLastCalledWith({ folder: "INBOX", uid: 7, flags: ["\\Seen"], add: false });
    });

    it("Shift+T makes a task of the open message through the action bar, in every set", () => {
      const makeTask = vi.fn();
      renderHook(() => useShortcutHandlers("reader", { makeTask }));
      for (const preset of ["gmail", "outlook", "thunderbird"] as const) {
        mockUiState.shortcutPreset = preset;
        const { unmount } = renderHook(() => useKeyboardShortcuts());
        press("T", { shiftKey: true });
        unmount();
      }
      mockUiState.shortcutPreset = "gmail";
      expect(makeTask).toHaveBeenCalledTimes(3);
      // A plain t is something else (or nothing).
      renderHook(() => useKeyboardShortcuts());
      press("t");
      expect(makeTask).toHaveBeenCalledTimes(3);
    });

    it("# deletes and a replies to all through the action bar", () => {
      const del = vi.fn();
      const replyAll = vi.fn();
      renderHook(() => useShortcutHandlers("reader", { delete: del, replyAll }));
      renderHook(() => useKeyboardShortcuts());
      press("#", { shiftKey: true });
      expect(del).toHaveBeenCalledTimes(1);
      press("a");
      expect(replyAll).toHaveBeenCalledTimes(1);
      // Delete and Backspace too.
      press("Delete");
      expect(del).toHaveBeenCalledTimes(2);
    });

    it("with messages selected, e archives the selection", () => {
      const bulkArchive = vi.fn();
      const readerArchive = vi.fn();
      renderHook(() => useShortcutHandlers("bulk", { archive: bulkArchive }));
      renderHook(() => useShortcutHandlers("reader", { archive: readerArchive }));
      mockUiState.selectedMessageUids = [8, 9];
      renderHook(() => useKeyboardShortcuts());
      press("e");
      expect(bulkArchive).toHaveBeenCalled();
      expect(readerArchive).not.toHaveBeenCalled();
    });

    it("g then i goes to the Inbox; g alone does nothing yet", () => {
      renderHook(() => useKeyboardShortcuts());
      press("g");
      expect(mockUiState.setActiveFolder).not.toHaveBeenCalled();
      press("i");
      expect(mockUiState.setViewMode).toHaveBeenCalledWith("mail");
      expect(mockUiState.setActiveFolder).toHaveBeenCalledWith("INBOX");
    });

    it("x selects the open message; * a selects all, * u the unread", () => {
      renderHook(() => useKeyboardShortcuts());
      press("x");
      expect(mockUiState.toggleBulkSelect).toHaveBeenCalledWith(7);
      press("*", { shiftKey: true });
      press("a");
      expect(mockUiState.selectAllMessages).toHaveBeenLastCalledWith([7, 8, 9]);
      press("*", { shiftKey: true });
      press("u");
      expect(mockUiState.selectAllMessages).toHaveBeenLastCalledWith([8, 9]);
      expect(mockUiState.selectMessage).not.toHaveBeenCalled();
    });

    it("in search results, x and * select hits by their folder", () => {
      mockUiState.searchActive = true;
      mockUiState.searchQuery = "from:noreply@example.com";
      mockUiState.activeFolder = "Work";
      mockSearchData.data = { pages: [{ results: [
        { uid: 7, folder_name: "Work", flags: "\\Seen" },
        { uid: 7, folder_name: "INBOX", flags: "" },
        { uid: 3, folder_name: "Work", flags: "\\Seen \\Flagged" },
      ] }] };
      try {
        renderHook(() => useKeyboardShortcuts());
        press("x");
        expect(mockUiState.toggleBulkSelect).toHaveBeenCalledWith("7:Work");
        press("*", { shiftKey: true });
        press("a");
        expect(mockUiState.selectAllMessages).toHaveBeenLastCalledWith(["7:Work", "7:INBOX", "3:Work"]);
        press("*", { shiftKey: true });
        press("u");
        expect(mockUiState.selectAllMessages).toHaveBeenLastCalledWith(["7:INBOX"]);
        press("*", { shiftKey: true });
        press("s");
        expect(mockUiState.selectAllMessages).toHaveBeenLastCalledWith(["3:Work"]);
      } finally {
        mockUiState.searchActive = false;
        mockUiState.searchQuery = "";
        mockUiState.activeFolder = "INBOX";
        delete mockSearchData.data;
      }
    });

    it("v and l open the move and tag menus", () => {
      renderHook(() => useKeyboardShortcuts());
      press("v");
      expect(mockUiState.setMoveMenuOpen).toHaveBeenCalledWith(true);
      press("l");
      expect(mockUiState.setTagMenuOpen).toHaveBeenCalledWith(true);
    });

    it("keys typed in a text field are left alone", () => {
      const input = document.createElement("input");
      document.body.appendChild(input);
      input.focus();
      renderHook(() => useKeyboardShortcuts());
      press("u");
      press("x");
      expect(mockUiState.selectMessage).not.toHaveBeenCalled();
      expect(mockUiState.toggleBulkSelect).not.toHaveBeenCalled();
      input.remove();
    });
  });

  describe("other sets", () => {
    beforeEach(() => {
      mockUiState.selectedMessageUid = 7;
      mockMessages.splice(0, mockMessages.length, { uid: 7, folder_name: "INBOX", flags: "" });
      updateFlags.mockClear();
      mockUiState.selectMessage.mockClear();
    });
    afterEach(() => {
      mockUiState.shortcutPreset = "gmail";
      mockUiState.selectedMessageUid = null;
      mockMessages.splice(0);
    });

    it("Outlook: q marks read, u unread", () => {
      mockUiState.shortcutPreset = "outlook";
      renderHook(() => useKeyboardShortcuts());
      press("q");
      expect(updateFlags).toHaveBeenLastCalledWith({ folder: "INBOX", uid: 7, flags: ["\\Seen"], add: true });
      press("u");
      expect(updateFlags).toHaveBeenLastCalledWith({ folder: "INBOX", uid: 7, flags: ["\\Seen"], add: false });
      expect(mockUiState.selectMessage).not.toHaveBeenCalled();
    });

    it("Outlook: Ctrl+A in search results selects the hits, in the search field its text", () => {
      mockUiState.shortcutPreset = "outlook";
      mockUiState.searchActive = true;
      mockUiState.searchQuery = "from:noreply@example.com";
      mockSearchData.data = { pages: [{ results: [{ uid: 7, folder_name: "Work", flags: "" }, { uid: 2, folder_name: "INBOX", flags: "" }] }] };
      const searchInput = document.createElement("input");
      searchInput.setAttribute("data-search-input", "");
      document.body.appendChild(searchInput);
      mockUiState.selectAllMessages.mockClear();
      try {
        renderHook(() => useKeyboardShortcuts());
        press("a", { ctrlKey: true });
        expect(mockUiState.selectAllMessages).toHaveBeenLastCalledWith(["7:Work", "2:INBOX"]);
        searchInput.focus();
        mockUiState.selectAllMessages.mockClear();
        press("a", { ctrlKey: true });
        expect(mockUiState.selectAllMessages).not.toHaveBeenCalled();
        expect(document.activeElement).toBe(searchInput);
      } finally {
        mockUiState.searchActive = false;
        mockUiState.searchQuery = "";
        delete mockSearchData.data;
        searchInput.remove();
      }
    });

    it("Thunderbird: m toggles read", () => {
      mockUiState.shortcutPreset = "thunderbird";
      renderHook(() => useKeyboardShortcuts());
      press("m");
      expect(updateFlags).toHaveBeenLastCalledWith({ folder: "INBOX", uid: 7, flags: ["\\Seen"], add: true });
    });

    it("Off: no keys at all", () => {
      mockUiState.shortcutPreset = "off";
      renderHook(() => useKeyboardShortcuts());
      press("Escape");
      press("?");
      press("I", { shiftKey: true });
      expect(mockUiState.selectMessage).not.toHaveBeenCalled();
      expect(mockUiState.setShortcutsOpen).not.toHaveBeenCalled();
      expect(updateFlags).not.toHaveBeenCalled();
    });
  });
});

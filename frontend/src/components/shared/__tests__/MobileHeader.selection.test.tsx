import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useUiStore } from "@/stores/useUiStore";

const msg = (uid: number, seen: boolean) => ({ uid, flags: seen ? ["\\Seen"] : [] });
const list = vi.hoisted(() => ({ messages: [] as { uid: number; flags: string[] }[] }));
const flags = vi.hoisted(() => vi.fn(async () => ({ failed_uids: [] })));
const bulkMove = vi.hoisted(() => vi.fn(async () => ({ failed_uids: [] })));
const bulkDelete = vi.hoisted(() => vi.fn(async () => ({ failed_uids: [] })));
vi.mock("@/hooks/useMute", async () => (await import("@/test/muteFollowUpMocks")).muteModule);
vi.mock("@/hooks/useFollowUps", async () => (await import("@/test/muteFollowUpMocks")).followUpModule);
vi.mock("@/hooks/useMessages", () => ({
  useMessage: () => ({ data: undefined }),
  useMessages: () => ({ data: { pages: [{ total_count: list.messages.length, messages: list.messages }] } }),
  useDeleteMessage: () => ({ mutate: vi.fn() }),
  useMoveMessage: () => ({ mutate: vi.fn() }),
  useBulkUpdateFlags: () => ({ mutateAsync: flags }),
  useBulkMoveMessages: () => ({ mutateAsync: bulkMove }),
  useBulkDeleteMessages: () => ({ mutateAsync: bulkDelete }),
}));
vi.mock("@/hooks/useFolders", () => ({
  useFolders: () => ({ data: { folders: [{ name: "INBOX" }, { name: "Archive" }, { name: "Work" }, { name: "Trash" }] } }),
}));
vi.mock("@/hooks/useSpamReport", () => ({ useReportSpam: () => ({ mutate: vi.fn() }) }));
vi.mock("@/hooks/useBulkJobs", () => ({
  useCurrentMatchingSet: () => null,
  useMatchingCount: () => ({ data: undefined }),
  useStartBulkJob: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/hooks/useTags", () => ({
  useTags: () => ({ data: { tags: [] } }),
  useBulkAddTag: () => ({ mutate: vi.fn() }),
  useBulkRemoveTag: () => ({ mutate: vi.fn() }),
  useTagMessages: () => ({ data: undefined }),
}));
vi.mock("@/hooks/useFolderSources", () => ({ useListScope: () => undefined, useListTitle: () => "Github" }));
vi.mock("@/hooks/useSwipeActions", () => ({
  useSwipeActions: () => ({ folders: { archive: "Archive", trash: "Trash", spam: null, snoozed: null }, run: vi.fn(), archiveOpen: vi.fn() }),
}));
vi.mock("@/hooks/useReplyToOpenMessage", () => ({ useReplyToOpenMessage: () => null }));
vi.mock("@/hooks/useSnooze", () => ({ useSnoozedFolder: () => null }));
vi.mock("@/components/mail/SnoozeMenu", () => ({ SnoozePicker: () => null, useSnoozeWithUndo: () => vi.fn(), useUnsnoozeNow: () => vi.fn() }));
vi.mock("@/components/mail/SearchBar", () => ({ SearchBar: () => null }));
const search = vi.hoisted(() => ({ results: null as { uid: number; folder_name: string; flags: string }[] | null }));
vi.mock("@/hooks/useSearch", () => ({ useShownSearchResults: () => search.results }));
vi.mock("@/hooks/useExportMbox", () => ({ useExportMbox: () => vi.fn() }));
// Notes' Save as note: not part of these tests (it reads the server's capabilities).
vi.mock("@/components/notebook/NoteFromMail", () => ({ useNoteFromMail: () => ({ actions: null, dialog: null }) }));
vi.mock("@/components/shared/DemoLocked", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/components/shared/DemoLocked")>()),
  useDemo: () => false,
}));
vi.mock("@/hooks/useMobileNav", () => ({ useMobileNav: () => ({ goBack: vi.fn() }) }));

import { MobileHeader } from "../MobileHeader";
import { BulkActionBar } from "@/components/mail/BulkActionBar";
import { handleBack } from "@/hooks/useNativeBridge";
import { runShortcutHandler } from "@/lib/shortcuts/handlers";
import { PHONE_QUERY } from "@/lib/breakpoints";
import { refreshLayout } from "@/lib/layout";
import { answerConfirm } from "@/test/confirm";

function screenWidth(phone: boolean) {
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: phone && q === PHONE_QUERY,
    media: q,
    addEventListener() {},
    removeEventListener() {},
  }));
  refreshLayout();
}

/** The phone's list column: the top bar, then the list (the list's own header
 *  row, which holds the wider layouts' selection bar, is hidden on phones and
 *  does not mount it there; see MessageList.selection.test). */
function Column() {
  return (
    <div data-testid="column">
      <MobileHeader panel="list" />
      <div data-testid="list" />
    </div>
  );
}

/** What sits above the list: if this does not change, the list does not move. */
function above(): string[] {
  const out: string[] = [];
  let el = screen.getByTestId("list").previousElementSibling;
  while (el) {
    out.unshift(el.className);
    el = el.previousElementSibling;
  }
  return out;
}

const select = (uids: number[]) => act(() => useUiStore.getState().selectAllMessages(uids));

beforeEach(() => {
  vi.clearAllMocks();
  list.messages = [msg(1, false), msg(2, true), msg(3, true), msg(4, true)];
  useUiStore.setState({ activeFolder: "INBOX", activeTagId: null, viewMode: "mail", selectedMessageUid: null, mobileSearchOpen: false, searchActive: false });
  useUiStore.getState().clearBulkSelection();
  screenWidth(true);
});

afterEach(() => vi.unstubAllGlobals());

describe("selecting messages on a phone", () => {
  it("turns the top bar into the selection bar in place, so the list does not move", () => {
    render(<Column />);
    expect(screen.getByRole("button", { name: "Open folders" })).toBeTruthy();
    const before = above();

    select([1, 2, 3]);
    const bar = screen.getByTestId("selection-app-bar");
    expect(screen.queryByRole("button", { name: "Open folders" })).toBeNull();
    // No extra bar between the chips and the list on a phone.
    expect(screen.queryByTestId("bulk-action-bar-transition")).toBeNull();
    const after = above();
    expect(after).toHaveLength(before.length);
    // Same padding and border as the folder bar it replaces (the buttons are the same size).
    for (const cls of ["px-1", "py-1", "border-b"]) {
      expect(after[0].split(" ")).toContain(cls);
      expect(before[0].split(" ")).toContain(cls);
    }
    expect(within(bar).getByRole("button", { name: "Clear selection" })).toBeTruthy();
  });

  it("shows the count as a bare number, labelled for screen readers", () => {
    render(<Column />);
    select([1, 2, 3]);
    const count = screen.getByTestId("selection-count");
    expect(count.getAttribute("aria-label")).toBe("3 selected");
    expect(count.querySelector('[aria-hidden="true"]')?.textContent).toBe("3");
    expect(count.className).toContain("whitespace-nowrap");
  });

  it("offers the common actions in the bar and acts on the selection", async () => {
    render(<Column />);
    select([1, 2]);
    // One of them is unread, so the bar offers Mark as read.
    expect(screen.getByRole("button", { name: "Mark as read" }).querySelector("svg")?.getAttribute("class")).toContain("lucide-mail-open");
    // The More menu offers the other one, with its own icon.
    fireEvent.click(screen.getByRole("button", { name: "More actions" }));
    expect(screen.getByRole("menuitem", { name: "Mark as unread" }).querySelector("svg")?.getAttribute("class")).toMatch(/lucide-mail(?!-open)/);
    fireEvent.click(screen.getByRole("button", { name: "More actions" }));
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Mark as read" })));
    expect(flags).toHaveBeenCalledWith({ folder: "INBOX", uids: [1, 2], flags: ["\\Seen"], add: true });
    expect(useUiStore.getState().selectedMessageUids).toEqual([]);

    select([2, 3]);
    expect(screen.getByRole("button", { name: "Mark as unread" })).toBeTruthy();
    // A closed envelope marks unread (an open one marks read), as everywhere.
    expect(screen.getByRole("button", { name: "Mark as unread" }).querySelector("svg")?.getAttribute("class")).toMatch(/lucide-mail(?!-open)/);
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Archive" })));
    expect(bulkMove).toHaveBeenCalledWith({ fromFolder: "INBOX", toFolder: "Archive", uids: [2, 3] });
  });

  it("Delete moves to the trash; only in the trash does it delete for good, after asking (#19)", async () => {
    render(<Column />);
    select([1, 2]);
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Delete" })));
    expect(bulkMove).toHaveBeenCalledWith({ fromFolder: "INBOX", toFolder: "Trash", uids: [1, 2] });
    expect(bulkDelete).not.toHaveBeenCalled();

    act(() => useUiStore.setState({ activeFolder: "Trash" }));
    select([3]);
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Delete" })));
    expect(await answerConfirm("Cancel")).toMatch(/^Delete this message for good\?/);
    expect(bulkDelete).not.toHaveBeenCalled();
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Delete" })));
    await answerConfirm("Delete");
    await waitFor(() => expect(bulkDelete).toHaveBeenCalledWith({ folder: "Trash", uids: [3] }));
  });

  it("keeps the rest in the More menu: star, select all", async () => {
    render(<Column />);
    select([2]);
    fireEvent.click(screen.getByRole("button", { name: "More actions" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Select all" }));
    expect(useUiStore.getState().selectedMessageUids).toEqual([1, 2, 3, 4]);
    expect(screen.queryByRole("menu")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "More actions" }));
    await act(async () => fireEvent.click(screen.getByRole("menuitem", { name: "Star" })));
    expect(flags).toHaveBeenCalledWith({ folder: "INBOX", uids: [1, 2, 3, 4], flags: ["\\Flagged"], add: true });
    expect(screen.queryByTestId("selection-app-bar")).toBeNull();
  });

  it("moves through the folder menu, and the move shortcut opens it", async () => {
    render(<Column />);
    select([4]);
    act(() => {
      expect(runShortcutHandler("bulk", "moveTo")).toBe(true);
    });
    await act(async () => fireEvent.click(screen.getByRole("menuitem", { name: "Work" })));
    expect(bulkMove).toHaveBeenCalledWith({ fromFolder: "INBOX", toFolder: "Work", uids: [4] });
  });

  it("ends with the close button and with Android's Back (an open menu first)", () => {
    render(<Column />);
    select([1]);
    fireEvent.click(screen.getByRole("button", { name: "Clear selection" }));
    expect(screen.queryByTestId("selection-app-bar")).toBeNull();

    select([1, 2]);
    fireEvent.click(screen.getByRole("button", { name: "More actions" }));
    expect(screen.getByRole("menu")).toBeTruthy();
    act(() => {
      expect(handleBack()).toBe(true);
    });
    expect(screen.queryByRole("menu")).toBeNull();
    expect(useUiStore.getState().selectedMessageUids).toEqual([1, 2]);
    act(() => {
      expect(handleBack()).toBe(true);
    });
    expect(useUiStore.getState().selectedMessageUids).toEqual([]);
    expect(screen.queryByTestId("selection-app-bar")).toBeNull();
    expect(screen.getByRole("button", { name: "Open folders" })).toBeTruthy();
  });
});

describe("reading a message during a selection on a phone", () => {
  it("going back with Android's Back shows the list with the selection and the selection bar", () => {
    select([1, 2]);
    // A tap on a row opens the message (to check it); the selection is left alone.
    act(() => useUiStore.getState().selectMessage(3));
    expect(useUiStore.getState().mobilePanelView).toBe("reading");
    expect(useUiStore.getState().selectedMessageUids).toEqual([1, 2]);

    act(() => {
      expect(handleBack()).toBe(true);
    });
    expect(useUiStore.getState().selectedMessageUid).toBeNull();
    expect(useUiStore.getState().mobilePanelView).toBe("list");
    expect(useUiStore.getState().selectedMessageUids).toEqual([1, 2]);
    expect(useUiStore.getState().bulkSelectMode).toBe(true);

    render(<Column />);
    expect(screen.getByTestId("selection-app-bar")).toBeTruthy();
    expect(screen.getByTestId("selection-count").getAttribute("aria-label")).toBe("2 selected");

    // Back on the list itself ends selection mode.
    act(() => {
      expect(handleBack()).toBe(true);
    });
    expect(screen.queryByTestId("selection-app-bar")).toBeNull();
  });
});

describe("selecting messages on a wide screen", () => {
  it("the bulk actions are the list header's content, not a bar of their own", () => {
    screenWidth(false);
    render(<BulkActionBar />);
    expect(screen.queryByTestId("bulk-action-bar-transition")).toBeNull();
    select([1, 2]);
    const content = screen.getByTestId("bulk-action-bar-transition");
    // No border or padding of its own, and no taller than the header's buttons.
    expect(content.className.split(" ")).toEqual(expect.arrayContaining(["h-6", "flex-1"]));
    expect(content.className).not.toMatch(/border|py-/);
    expect(screen.getByText("2 selected")).toBeTruthy();
    expect(screen.queryByTestId("selection-app-bar")).toBeNull();
  });
});



it("marks tagged messages unread in their own folders when they share a UID", async () => {
  useUiStore.getState().setActiveTag("imported-label");
  useUiStore.getState().selectAllMessages(["1:INBOX", "1:Archive"]);
  render(<Column />);

  await act(async () => fireEvent.click(screen.getByRole("button", { name: "Mark as unread" })));
  expect(flags).toHaveBeenCalledTimes(2);
  expect(flags).toHaveBeenCalledWith({ folder: "INBOX", uids: [1], flags: ["\\Seen"], add: false });
  expect(flags).toHaveBeenCalledWith({ folder: "Archive", uids: [1], flags: ["\\Seen"], add: false });
});

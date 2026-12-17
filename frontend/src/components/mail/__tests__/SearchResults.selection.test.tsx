import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useUiStore } from "@/stores/useUiStore";
import { PHONE_QUERY } from "@/lib/breakpoints";
import { refreshLayout } from "@/lib/layout";

// Search results span folders: selecting hits, the bulk bar in the results'
// header (the phone's top bar), and the actions run per source folder. That
// the results reload afterwards: hooks/__tests__/searchRefresh.test.tsx.

vi.mock("@/hooks/useMute", async () => (await import("@/test/muteFollowUpMocks")).muteModule);
vi.mock("@/hooks/useFollowUps", async () => (await import("@/test/muteFollowUpMocks")).followUpModule);
vi.mock("framer-motion", async () => {
  const React = await import("react");
  return {
    AnimatePresence: ({ children }: { children: React.ReactNode }) => <>{children}</>,
    motion: {
      div: ({ children, ...props }: React.HTMLAttributes<HTMLDivElement>) => <div {...props}>{children}</div>,
    },
  };
});

const hit = (uid: number, folder: string, seen = true) => ({
  uid,
  folder_id: `${folder}-id`,
  folder_name: folder,
  score: 1,
  from_name: `Sender ${uid}`,
  from_address: `s${uid}@example.com`,
  to_addresses: "",
  subject: `Subject ${uid}`,
  snippet: "",
  date: "2026-03-14T00:00:00Z",
  date_epoch: 1_773_446_400 - uid,
  flags: seen ? "\\Seen" : "",
  has_attachments: false,
  tags: [],
});

const data = vi.hoisted(() => ({ results: [] as ReturnType<typeof hit>[] }));
const flags = vi.hoisted(() => vi.fn(async () => ({ failed_uids: [] })));
const bulkMove = vi.hoisted(() => vi.fn(async () => ({ failed_uids: [] })));
const bulkDelete = vi.hoisted(() => vi.fn(async () => ({ failed_uids: [] })));
const exportMbox = vi.hoisted(() => vi.fn(async () => {}));
vi.mock("@/hooks/useExportMbox", () => ({ useExportMbox: () => exportMbox }));
// Notes' Save as note: not part of these tests (it reads the server's capabilities).
vi.mock("@/components/notebook/NoteFromMail", () => ({ useNoteFromMail: () => ({ actions: null, dialog: null }) }));
vi.mock("@/components/shared/DemoLocked", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/components/shared/DemoLocked")>()),
  useDemo: () => false,
}));

vi.mock("@/hooks/useSearch", () => ({
  useSearch: () => ({
    isLoading: false,
    isError: false,
    isFetchingNextPage: false,
    hasNextPage: false,
    fetchNextPage: vi.fn(),
    data: { pages: [{ total_count: data.results.length, results: data.results }], pageParams: [0] },
  }),
  useShownSearchResults: () => (useUiStore.getState().searchActive ? data.results : null),
}));
vi.mock("@/hooks/useMessages", () => ({
  useMessages: () => ({ data: { pages: [{ total_count: 0, messages: [] }] } }),
  useUpdateFlags: () => ({ mutate: vi.fn() }),
  useMessage: () => ({ data: undefined }),
  useBulkUpdateFlags: () => ({ mutateAsync: flags }),
  useBulkMoveMessages: () => ({ mutateAsync: bulkMove }),
  useBulkDeleteMessages: () => ({ mutateAsync: bulkDelete }),
}));
vi.mock("@/hooks/useFolders", () => ({
  useFolders: () => ({
    data: { folders: ["INBOX", "Work", "Archive", "Trash"].map((name) => ({ name, id: `${name}-id` })) },
  }),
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
vi.mock("@/hooks/useFolderSources", () => ({ useListScope: () => undefined, useListTitle: () => "Inbox" }));
vi.mock("@/hooks/useSnooze", () => ({ useSnoozedFolder: () => "Snoozed" }));
vi.mock("@/components/mail/SnoozeMenu", () => ({ SnoozePicker: () => null, useSnoozeWithUndo: () => vi.fn(), useUnsnoozeNow: () => vi.fn() }));
vi.mock("@/components/mail/SearchBar", () => ({ SearchBar: () => <div data-testid="search-bar" /> }));
vi.mock("@/hooks/useMobileNav", () => ({ useMobileNav: () => ({ goBack: vi.fn() }) }));
vi.mock("@/hooks/useRecentSearches", () => ({ useRememberSearch: () => vi.fn() }));
vi.mock("@/hooks/useShownQuickFilters", () => ({ useShownQuickFilters: () => [] }));
vi.mock("@/hooks/useSenderImage", () => ({ useSenderImage: () => undefined, setSenderImageLookupsPaused: () => {} }));

import { SearchResults } from "../SearchResults";
import { MobileHeader } from "@/components/shared/MobileHeader";

function screenWidth(phone: boolean) {
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: phone && q === PHONE_QUERY,
    media: q,
    addEventListener() {},
    removeEventListener() {},
  }));
  refreshLayout();
}

const row = (uid: number, folder: string) =>
  document.querySelector(`[data-search-result-folder="${folder}"][data-search-result-uid="${uid}"]`) as HTMLElement;
const selected = () => useUiStore.getState().selectedMessageUids;

beforeEach(() => {
  vi.clearAllMocks();
  data.results = [hit(1, "INBOX", false), hit(1, "Work"), hit(2, "INBOX"), hit(3, "Work")];
  useUiStore.setState({
    activeFolder: "INBOX",
    activeTagId: null,
    viewMode: "mail",
    selectedMessageUid: null,
    searchQuery: "from:noreply@example.com",
    searchActive: true,
    mobileSearchOpen: false,
    listAvatarsPhone: true,
    listAvatarsWide: false,
    selectedMessageUids: [],
    bulkSelectMode: false,
  });
  screenWidth(false);
});

afterEach(() => vi.unstubAllGlobals());

describe("mail search is mail only", () => {
  it("lists the mail hits and no chat messages (those are in global search and the chat's own search)", () => {
    const fetchMock = vi.fn<(input: RequestInfo | URL) => Promise<Response>>(async () => new Response("{}", { status: 404 }));
    vi.stubGlobal("fetch", fetchMock);
    render(<SearchResults />);
    expect(document.querySelectorAll("[data-search-result-uid]")).toHaveLength(4);
    expect(screen.queryByTestId("chat-search-section")).toBeNull();
    expect(screen.queryByTestId("chat-search-hit")).toBeNull();
    expect(screen.queryByRole("region", { name: "Chats" })).toBeNull();
    expect(fetchMock.mock.calls.some(([u]) => String(u).includes("/chat/search"))).toBe(false);
  });
});

describe("selecting search results", () => {
  it("selects with the row's box, by folder (the same UID in two folders is two hits)", () => {
    render(<SearchResults />);
    fireEvent.click(within(row(1, "Work")).getByTestId("row-checkbox"));
    expect(selected()).toEqual(["1:Work"]);
    // The box does not open the hit.
    expect(useUiStore.getState().selectedMessageUid).toBeNull();
    expect(within(row(1, "Work")).getByTestId("row-checkbox").getAttribute("aria-checked")).toBe("true");
    expect(within(row(1, "INBOX")).getByTestId("row-checkbox").getAttribute("aria-checked")).toBe("false");
  });

  it("selects with the sender's circle when list circles are on", () => {
    useUiStore.setState({ listAvatarsWide: true });
    render(<SearchResults />);
    expect(screen.queryByTestId("row-checkbox")).toBeNull();
    fireEvent.click(within(row(2, "INBOX")).getByTestId("avatar-toggle"));
    expect(selected()).toEqual(["2:INBOX"]);
    fireEvent.click(within(row(2, "INBOX")).getByTestId("avatar-toggle"));
    expect(selected()).toEqual([]);
  });

  it("toggles with Ctrl/⌘-click and selects a range with Shift-click", () => {
    render(<SearchResults />);
    fireEvent.click(row(1, "INBOX"), { ctrlKey: true });
    expect(selected()).toEqual(["1:INBOX"]);
    fireEvent.click(row(2, "INBOX"), { metaKey: true });
    expect(selected()).toEqual(["1:INBOX", "2:INBOX"]);
    fireEvent.click(row(2, "INBOX"), { ctrlKey: true });
    expect(selected()).toEqual(["1:INBOX"]);

    fireEvent.click(row(1, "Work"), { ctrlKey: true });
    fireEvent.click(row(3, "Work"), { shiftKey: true });
    expect(selected()).toEqual(["1:Work", "2:INBOX", "3:Work"]);
    expect(useUiStore.getState().selectedMessageUid).toBeNull();
  });

  it("opens a hit with a plain click and keeps the selection", () => {
    render(<SearchResults />);
    fireEvent.click(row(3, "Work"), { ctrlKey: true });
    fireEvent.click(row(1, "INBOX"));
    expect(useUiStore.getState().activeFolder).toBe("INBOX");
    expect(useUiStore.getState().selectedMessageUid).toBe(1);
    expect(selected()).toEqual(["3:Work"]);
  });

  it("turns the results' header into the bulk bar in place, and Select all takes the loaded hits", () => {
    render(<SearchResults />);
    const header = screen.getByTestId("search-results-header");
    expect(screen.getByText("4 results")).toBeTruthy();
    expect(screen.queryByTestId("bulk-action-bar-transition")).toBeNull();

    fireEvent.click(within(row(2, "INBOX")).getByTestId("row-checkbox"));
    expect(header.getAttribute("data-selecting")).toBe("true");
    expect(within(header).getByTestId("bulk-action-bar-transition")).toBeTruthy();
    expect(within(header).getByRole("status").textContent).toBe("1 selected");
    expect(screen.queryByText("4 results")).toBeNull();
    // Same row height as the count and sort row, so the results do not move.
    expect(header.firstElementChild?.className).toContain("h-6");

    fireEvent.click(within(header).getByRole("checkbox", { name: "Select all" }));
    expect(selected()).toEqual(["1:INBOX", "1:Work", "2:INBOX", "3:Work"]);
    fireEvent.click(within(header).getByRole("checkbox", { name: "Deselect all" }));
    expect(selected()).toEqual([]);
    expect(screen.getByText("4 results")).toBeTruthy();
  });

  it("deletes across two folders with one move to the trash per folder", async () => {
    render(<SearchResults />);
    act(() => useUiStore.getState().selectAllMessages(["1:INBOX", "1:Work", "3:Work"]));
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Delete" })));
    expect(bulkMove).toHaveBeenCalledTimes(2);
    expect(bulkMove).toHaveBeenCalledWith({ fromFolder: "INBOX", toFolder: "Trash", uids: [1] });
    expect(bulkMove).toHaveBeenCalledWith({ fromFolder: "Work", toFolder: "Trash", uids: [1, 3] });
    expect(bulkDelete).not.toHaveBeenCalled();
    expect(selected()).toEqual([]);
  });

  it("exports the selected hits across folders as one mbox, by folder id", () => {
    render(<SearchResults />);
    act(() => useUiStore.getState().selectAllMessages(["1:INBOX", "3:Work"]));
    fireEvent.click(screen.getByRole("button", { name: "Export as mbox" }));
    expect(exportMbox).toHaveBeenCalledWith({
      kind: "messages",
      messages: [{ folder: "INBOX-id", uid: 1 }, { folder: "Work-id", uid: 3 }],
    });
    // Nothing changed: the selection stays.
    expect(selected()).toEqual(["1:INBOX", "3:Work"]);
  });

  it("marks read, archives and moves each hit in its own folder", async () => {
    render(<SearchResults />);
    act(() => useUiStore.getState().selectAllMessages(["1:INBOX", "3:Work"]));
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Mark as read" })));
    expect(flags).toHaveBeenCalledWith({ folder: "INBOX", uids: [1], flags: ["\\Seen"], add: true });
    expect(flags).toHaveBeenCalledWith({ folder: "Work", uids: [3], flags: ["\\Seen"], add: true });

    act(() => useUiStore.getState().selectAllMessages(["1:INBOX", "3:Work"]));
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Archive" })));
    expect(bulkMove).toHaveBeenCalledWith({ fromFolder: "INBOX", toFolder: "Archive", uids: [1] });
    expect(bulkMove).toHaveBeenCalledWith({ fromFolder: "Work", toFolder: "Archive", uids: [3] });
  });

  it("closes the open hit when it is moved away", async () => {
    render(<SearchResults />);
    fireEvent.click(row(3, "Work"));
    expect(useUiStore.getState().selectedMessageUid).toBe(3);
    fireEvent.click(within(row(3, "Work")).getByTestId("row-checkbox"));
    await act(async () => fireEvent.click(screen.getByRole("button", { name: "Delete" })));
    expect(useUiStore.getState().selectedMessageUid).toBeNull();
  });

  it("ends the selection with a new search or when the search closes", () => {
    act(() => useUiStore.getState().selectAllMessages(["1:INBOX"]));
    act(() => useUiStore.getState().setSearchQuery("from:other@example.com"));
    expect(selected()).toEqual([]);
    act(() => useUiStore.getState().selectAllMessages(["1:INBOX"]));
    act(() => useUiStore.getState().clearSearch());
    expect(selected()).toEqual([]);
  });
});

describe("selecting search results on a phone", () => {
  function Column() {
    return (
      <div>
        <MobileHeader panel="list" />
        <SearchResults />
      </div>
    );
  }

  beforeEach(() => {
    screenWidth(true);
    useUiStore.setState({ mobileSearchOpen: true });
  });

  it("a tap on the circle starts selection and the top bar becomes the selection bar", async () => {
    render(<Column />);
    expect(screen.getByTestId("search-bar")).toBeTruthy();
    fireEvent.click(within(row(1, "Work")).getByTestId("avatar-toggle"));
    const bar = screen.getByTestId("selection-app-bar");
    expect(screen.queryByTestId("search-bar")).toBeNull();
    // No bar in the results' header on a phone.
    expect(screen.queryByTestId("bulk-action-bar-transition")).toBeNull();
    expect(within(bar).getByTestId("selection-count").getAttribute("aria-label")).toBe("1 selected");

    fireEvent.click(within(row(1, "INBOX")).getByTestId("avatar-toggle"));
    // One of them is unread, so the bar offers Mark as read.
    expect(within(bar).getByRole("button", { name: "Mark as read" })).toBeTruthy();

    // Select all in the More menu takes the loaded hits.
    fireEvent.click(within(bar).getByRole("button", { name: "More actions" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Select all" }));
    expect(selected()).toEqual(["1:INBOX", "1:Work", "2:INBOX", "3:Work"]);

    await act(async () => fireEvent.click(within(bar).getByRole("button", { name: "Delete" })));
    expect(bulkMove).toHaveBeenCalledWith({ fromFolder: "INBOX", toFolder: "Trash", uids: [1, 2] });
    expect(bulkMove).toHaveBeenCalledWith({ fromFolder: "Work", toFolder: "Trash", uids: [1, 3] });
    // The search field comes back.
    expect(screen.queryByTestId("selection-app-bar")).toBeNull();
    expect(screen.getByTestId("search-bar")).toBeTruthy();
  });
});

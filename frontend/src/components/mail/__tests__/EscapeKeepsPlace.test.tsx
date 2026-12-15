import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { useUiStore } from "@/stores/useUiStore";

// Escape keeps your place in the list, like Gmail: cancelling a search, or
// closing the open message, leaves the list at that message, not at the top.
// The real UI store, search bar, message list and keyboard shortcuts together.

const { mockUseMessages } = vi.hoisted(() => ({ mockUseMessages: vi.fn() }));

vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: ({ count, estimateSize }: { count: number; estimateSize: () => number }) => {
    const size = estimateSize();
    return {
      getVirtualItems: () => Array.from({ length: count }, (_, index) => ({ index, start: index * size, size })),
      getTotalSize: () => count * size,
    };
  },
}));

vi.mock("@/hooks/useMessages", () => ({
  useMessages: mockUseMessages,
  usePrefetchMessage: () => () => {},
  useMessage: () => ({ data: null, isPending: false }),
  useMessageByMessageId: () => ({ data: undefined, isPending: false }),
  useUpdateFlags: () => ({ mutate: vi.fn() }),
  useRefreshFolder: () => vi.fn(),
}));
vi.mock("@/hooks/useSearch", () => ({ useSearch: () => ({ data: undefined }) }));
vi.mock("@/hooks/useReplyToOpenMessage", () => ({ useReplyToOpenMessage: () => null }));
vi.mock("@/hooks/useLayoutPrefs", () => ({
  useLayoutPrefs: () => ({ setReadingPane: vi.fn(), setConversationView: vi.fn(), setMarkReadDelay: vi.fn() }),
}));
vi.mock("@/hooks/useShownQuickFilters", () => ({ useShownQuickFilters: () => [] }));
vi.mock("@/hooks/useFolderSources", () => ({
  useListScope: () => ({ year: null, source: null, filters: [] }),
  useListTitle: () => "Inbox",
  useFolderSources: () => ({ data: undefined }),
}));
vi.mock("@/hooks/useTags", () => ({
  useTags: () => ({ data: { tags: [] } }),
  useTagMessages: () => ({ data: { messages: [], total_count: 0 }, isLoading: false, isFetching: false, isError: false, refetch: vi.fn() }),
}));
vi.mock("@/hooks/useCompose", () => ({
  useGetDraftAttachments: () => ({ data: null, isPending: false }),
  useOutboxList: () => ({ data: { entries: [] } }),
}));
vi.mock("@/hooks/useSwipeActions", () => ({
  useRowSwipe: () => ({ swipe: undefined, snoozeTarget: null, closeSnooze: () => {}, pickSnooze: () => {} }),
}));
vi.mock("@/hooks/useSnooze", () => ({
  DEFAULT_SNOOZED_FOLDER: "Snoozed",
  useSnoozedFolder: () => "Snoozed",
  useSnoozeTimes: () => new Map(),
}));
vi.mock("../BulkActionBar", () => ({ BulkActionBar: () => null }));
vi.mock("@/hooks/useSavedSearches", () => ({
  useSavedSearches: () => ({ data: [] }),
  useSaveSearch: () => ({ mutate: vi.fn() }),
  useDeleteSavedSearch: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/hooks/useAutocomplete", () => ({ useAutocomplete: () => ({ results: [], isLoading: false, error: null }) }));
vi.mock("@/hooks/useFolders", () => ({ useFolders: () => ({ data: { folders: [{ name: "INBOX" }] } }) }));
vi.mock("@/hooks/useRecentSearches", () => ({
  useRecentSearches: () => ({ data: [] }),
  useRememberSearch: () => vi.fn(),
  useForgetSearch: () => vi.fn(),
}));
vi.mock("@tanstack/react-query", () => ({
  useQuery: () => ({ data: undefined }),
  useQueryClient: () => ({ invalidateQueries: vi.fn() }),
}));

// Expanded conversations' messages (none loaded here).
vi.mock("@/hooks/useConversationThreads", () => ({ useConversationThreads: () => new Map() }));
import { MessageList } from "../MessageList";
import { SearchBar } from "../SearchBar";
import { useKeyboardShortcuts } from "@/hooks/useKeyboardShortcuts";

const ROW = 64; // comfortable density on a wide screen
const VIEW = 5 * ROW; // the list shows five rows

function message(uid: number) {
  return {
    uid,
    folder_id: "inbox-token",
    folder_name: "INBOX",
    subject: `Subject ${uid}`,
    from_address: "sender@example.com",
    from_name: `Sender ${uid}`,
    to_addresses: "receiver@example.com",
    cc_addresses: "",
    date: "2026-03-14T00:00:00Z",
    flags: [],
    size: 1024,
    has_attachments: false,
    snippet: "Snippet",
    reaction: null,
    tags: [],
    thread_count: 1,
    unread_count: 0,
  };
}

/** Newest first: uid 100 at the top, 61 at the bottom. */
function setMessages(uids: number[]) {
  const messages = uids.map(message);
  mockUseMessages.mockReturnValue({
    data: { pages: [{ messages, total_count: messages.length, syncing: false }] },
    isPending: false,
    isLoading: false,
    isFetching: false,
    isError: false,
    isPlaceholderData: false,
    refetch: vi.fn(),
    fetchNextPage: vi.fn(),
    hasNextPage: false,
    isFetchingNextPage: false,
  });
}
const range = (from: number, to: number) => Array.from({ length: from - to + 1 }, (_, i) => from - i);

/** The app's center column: the list, or (while searching) the results. */
function Mail() {
  useKeyboardShortcuts();
  const searchActive = useUiStore((s) => s.searchActive);
  return (
    <>
      <SearchBar />
      {searchActive ? <div data-testid="search-results" /> : <MessageList />}
    </>
  );
}

// jsdom has no layout: give the list a height and a scroll position.
const scrollTops = new WeakMap<Element, number>();
const scrollTopDesc = Object.getOwnPropertyDescriptor(Element.prototype, "scrollTop");
const clientHeightDesc = Object.getOwnPropertyDescriptor(Element.prototype, "clientHeight");
beforeAll(() => {
  Object.defineProperty(Element.prototype, "scrollTop", {
    configurable: true,
    get() { return scrollTops.get(this) ?? 0; },
    set(v: number) { scrollTops.set(this, v); },
  });
  Object.defineProperty(Element.prototype, "clientHeight", { configurable: true, get: () => VIEW });
});
afterAll(() => {
  if (scrollTopDesc) Object.defineProperty(Element.prototype, "scrollTop", scrollTopDesc);
  if (clientHeightDesc) Object.defineProperty(Element.prototype, "clientHeight", clientHeightDesc);
});

function list(): HTMLElement {
  const row = document.querySelector('[data-row-uid="100"]') as HTMLElement;
  return row.parentElement!.parentElement as HTMLElement;
}
/** Whether the row of this message is inside the list's visible part. */
function inView(uid: number, uids: number[]): boolean {
  const top = uids.indexOf(uid) * ROW;
  const scrollTop = list().scrollTop;
  return top >= scrollTop && top + ROW <= scrollTop + VIEW;
}
const pressKey = (key: string) =>
  act(() => {
    document.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }));
  });

describe("Escape keeps the place in the list", () => {
  const uids = range(100, 61);

  beforeEach(() => {
    vi.useFakeTimers();
    setMessages(uids);
    useUiStore.setState({
      viewMode: "mail",
      shortcutPreset: "gmail",
      activeFolder: "INBOX",
      activeTagId: null,
      readingPane: "right",
      density: "comfortable",
      effectiveAnimationMode: "off",
      selectedMessageUid: 75,
      listCursorUid: null,
      selectedMessageUids: [],
      bulkSelectMode: false,
      searchActive: false,
      searchQuery: "",
      shortcutsOpen: false,
      commandPaletteOpen: false,
    });
  });

  it("cancelling a search with Escape keeps the open message and scrolls the list to it", () => {
    render(<Mail />);
    expect(inView(75, uids)).toBe(true);
    expect(list().scrollTop).toBeGreaterThan(0);

    const input = screen.getByPlaceholderText("Search mail...") as HTMLInputElement;
    act(() => input.focus());
    fireEvent.change(input, { target: { value: "invoice" } });
    act(() => vi.advanceTimersByTime(400));
    expect(screen.getByTestId("search-results")).toBeTruthy();

    fireEvent.keyDown(input, { key: "Escape" });

    const ui = useUiStore.getState();
    expect(ui.searchActive).toBe(false);
    expect(ui.selectedMessageUid).toBe(75);
    // The list is back, at the message, not at its top.
    expect(screen.queryByTestId("search-results")).toBeNull();
    expect(inView(75, uids)).toBe(true);
    expect(list().scrollTop).toBeGreaterThan(0);
    expect(document.querySelector('[data-row-uid="75"] [aria-selected="true"]')).toBeTruthy();

    // j goes on from it.
    pressKey("j");
    expect(useUiStore.getState().selectedMessageUid).toBe(74);
  });

  it("Escape with the list focused clears the search and keeps the message", () => {
    useUiStore.setState({ searchActive: true, searchQuery: "invoice" });
    render(<Mail />);
    expect(screen.getByTestId("search-results")).toBeTruthy();

    pressKey("Escape");

    expect(useUiStore.getState().searchActive).toBe(false);
    expect(useUiStore.getState().selectedMessageUid).toBe(75);
    expect(inView(75, uids)).toBe(true);
    expect(list().scrollTop).toBeGreaterThan(0);
  });

  it("a search result not loaded in its folder yet is scrolled to when its page arrives", () => {
    useUiStore.setState({ searchActive: true, searchQuery: "invoice", selectedMessageUid: 30 });
    const { rerender } = render(<Mail />);
    pressKey("Escape");
    expect(useUiStore.getState().selectedMessageUid).toBe(30);
    expect(list().scrollTop).toBe(0);

    const more = range(100, 21);
    setMessages(more);
    rerender(<Mail />); // the next page arrives
    expect(useUiStore.getState().selectedMessageUid).toBe(30);
    expect(inView(30, more)).toBe(true);
  });

  it("Escape on an open message goes back to the list with its row highlighted and in view", () => {
    render(<Mail />);

    pressKey("Escape");

    const ui = useUiStore.getState();
    expect(ui.selectedMessageUid).toBeNull();
    expect(ui.listCursorUid).toBe(75);
    expect(document.querySelector('[data-row-uid="75"]')?.getAttribute("data-row-cursor")).toBe("true");
    expect(inView(75, uids)).toBe(true);
    expect(list().scrollTop).toBeGreaterThan(0);

    // j and k go on from that row, not from the top; Enter opens it again.
    pressKey("j");
    expect(useUiStore.getState().selectedMessageUid).toBe(74);
    pressKey("Escape");
    pressKey("Enter");
    expect(useUiStore.getState().selectedMessageUid).toBe(74);
  });

  it("without a reading pane, Escape closes the message and keeps the cursor on its row", () => {
    useUiStore.setState({ readingPane: "off" });
    render(<Mail />);

    pressKey("Escape");

    expect(useUiStore.getState().selectedMessageUid).toBeNull();
    expect(useUiStore.getState().listCursorUid).toBe(75);
    pressKey("k");
    expect(useUiStore.getState().selectedMessageUid).toBe(76);
  });

  it("opening another folder drops the cursor", () => {
    render(<Mail />);
    pressKey("Escape");
    act(() => useUiStore.getState().setActiveFolder("Archive"));
    expect(useUiStore.getState().listCursorUid).toBeNull();
  });
});

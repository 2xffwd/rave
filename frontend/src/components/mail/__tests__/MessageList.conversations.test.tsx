import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import { useUiStore } from "@/stores/useUiStore";
import { useConversationRowsStore } from "@/stores/useConversationRowsStore";

// Conversation view: a conversation's row expands (its count badge) into its
// messages, one line each under it, those in other folders with a folder
// chip. The open message's conversation expands by itself when its row
// stands for the message (an older one, opened from the thread view).

const { mockUseMessages, mockUseMessage, mockUseThreads, updateFlags, lines, tag } = vi.hoisted(() => ({
  tag: { messages: [] as unknown[] },
  mockUseMessages: vi.fn(),
  mockUseMessage: vi.fn(),
  mockUseThreads: vi.fn(),
  updateFlags: vi.fn(),
  lines: { all: [] as { key: string; start: number; size: number }[] },
}));

vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: ({ count, estimateSize, getItemKey, getScrollElement }: {
    count: number;
    estimateSize: (index: number) => number;
    getItemKey: (index: number) => string;
    getScrollElement: () => HTMLElement | null;
  }) => {
    const items: { index: number; start: number; size: number }[] = [];
    let start = 0;
    for (let index = 0; index < count; index++) {
      const size = estimateSize(index);
      items.push({ index, start, size });
      start += size;
    }
    lines.all = items.map((item) => ({ key: getItemKey(item.index), start: item.start, size: item.size }));
    return {
      getVirtualItems: () => {
        const bottom = (getScrollElement()?.scrollTop ?? 0) + 15 * 64;
        return items.filter((item) => item.start < bottom);
      },
      getTotalSize: () => start,
    };
  },
}));
vi.mock("@/hooks/useMessages", () => ({
  useMessages: mockUseMessages,
  useMessage: mockUseMessage,
  usePrefetchMessage: () => () => {},
  useMessageByMessageId: () => ({ data: undefined, isPending: false }),
  useUpdateFlags: () => ({ mutate: updateFlags }),
  useRefreshFolder: () => vi.fn(),
}));
vi.mock("@/hooks/useConversationThreads", () => ({ useConversationThreads: mockUseThreads }));
vi.mock("@/hooks/useLayoutPrefs", () => ({
  useLayoutPrefs: () => ({ setReadingPane: vi.fn(), setConversationView: vi.fn(), setMarkReadDelay: vi.fn() }),
}));
vi.mock("@/hooks/useShownQuickFilters", () => ({ useShownQuickFilters: () => [] }));
vi.mock("@/hooks/useFolderSources", () => ({
  useListScope: () => ({ year: null, source: null, filters: [] }),
  useListTitle: () => "Mail",
  useFolderSources: () => ({ data: undefined }),
}));
vi.mock("@/hooks/useTags", () => ({
  useTags: () => ({ data: { tags: [] } }),
  useTagMessages: (id: string | null) => ({
    data: { messages: id ? tag.messages : [], total_count: id ? tag.messages.length : 0 },
    isLoading: false,
    isFetching: false,
    isError: false,
    refetch: vi.fn(),
  }),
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
vi.mock("@/hooks/useFolders", () => ({ useFolders: () => ({ data: { folders: [{ name: "INBOX" }, { name: "Sent" }] } }) }));
vi.mock("@tanstack/react-query", () => ({
  useQuery: () => ({ data: undefined }),
  useQueryClient: () => ({ invalidateQueries: vi.fn() }),
}));

import { MessageList } from "../MessageList";

const VIEW = 5 * 64; // the list shows five rows

/** Message uid n is dated n days after the epoch, so a higher uid is newer. */
function message(folder: string, uid: number) {
  return {
    uid,
    folder_id: `${folder}-token`,
    folder_name: folder,
    subject: `Subject ${uid}`,
    from_address: "sender@example.com",
    from_name: `Sender ${uid}`,
    to_addresses: "receiver@example.com",
    date: new Date(uid * 86_400_000).toISOString(),
    flags: "",
    size: 1024,
    has_attachments: false,
    snippet: "Snippet",
    reaction: null,
    tags: [],
    thread_count: threadCounts[`${folder}:${uid}`] ?? 1,
    unread_count: 0,
    fetched_from: null,
  };
}
function threadMessage(folder: string, uid: number) {
  const m = message(folder, uid);
  return { ...m, message_id: `<${folder}-${uid}@example.com>`, in_reply_to: null, cc_addresses: "", flags: "\\Seen" };
}
const range = (from: number, to: number) => Array.from({ length: from - to + 1 }, (_, i) => from - i);

let uids: Record<string, number[]> = {};
let threadCounts: Record<string, number> = {};
/** The threads the conversation endpoint returns, by "folder:uid" of the row. */
let threads: Record<string, [string, number][]> = {};
let detail: { uid: number; folder_name: string; date: string; thread: ReturnType<typeof threadMessage>[] } | null = null;

function listQuery(folder: string) {
  const list = uids[folder] ?? [];
  return {
    data: { pages: [{ messages: list.map((uid) => message(folder, uid)), page: 0, per_page: 50, total_count: list.length, syncing: false }] },
    isPending: false,
    isLoading: false,
    isFetching: false,
    isError: false,
    isPlaceholderData: false,
    refetch: vi.fn(),
    fetchNextPage: vi.fn(),
    hasNextPage: false,
    isFetchingNextPage: false,
  };
}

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

const list = () => document.querySelector("[data-row-uid]")!.parentElement!.parentElement as HTMLElement;
/** The expanded conversations' lines on screen, in order ("folder:uid"). */
const subRows = () => Array.from(document.querySelectorAll("[data-sub-row]")).map((el) => el.getAttribute("data-sub-row"));
const selectedLine = () => {
  const line = document.querySelector('[aria-selected="true"]')?.closest("[data-row-uid], [data-sub-row]");
  const sub = line?.getAttribute("data-sub-row");
  return sub ? `sub:${sub}` : line?.getAttribute("data-row-uid");
};
const toggleOf = (uid: number) =>
  document.querySelector(`[data-row-uid="${uid}"]`)?.querySelector<HTMLElement>('[data-testid="conversation-toggle"]') ?? null;
/** Whether a sub-row is inside the visible part of the list. */
function subInView(folder: string, uid: number): boolean {
  const line = lines.all.find((l) => l.key.startsWith("sub:") && l.key.endsWith(`:${folder}:${uid}`));
  if (!line) return false;
  const top = list().scrollTop;
  return line.start >= top && line.start + line.size <= top + VIEW;
}

/** Open a message, as the thread view does (in its folder). */
function open(folder: string, uid: number, thread: [string, number][]) {
  detail = { uid, folder_name: folder, date: message(folder, uid).date, thread: thread.map(([f, u]) => threadMessage(f, u)) };
  act(() => {
    if (useUiStore.getState().activeFolder !== folder) useUiStore.getState().setActiveFolder(folder);
    useUiStore.getState().selectMessage(uid);
  });
}

describe("expandable conversation rows", () => {
  beforeEach(() => {
    // INBOX: rows 1000..971; the conversation of row 998 also holds 975 here
    // (no row of its own) and a reply in Sent; row 975 is not in the list.
    uids = { INBOX: range(1000, 971).filter((u) => u !== 975), Sent: [990, 980, 970] };
    threadCounts = { "INBOX:998": 2 };
    threads = { "INBOX:998": [["INBOX", 975], ["Sent", 980], ["INBOX", 998]] };
    detail = null;
    updateFlags.mockClear();
    mockUseMessages.mockImplementation((folder: string) => listQuery(folder));
    mockUseMessage.mockReset();
    mockUseMessage.mockImplementation((folder: string, uid: number) => ({
      data: detail && detail.folder_name === folder && detail.uid === uid ? detail : undefined,
      isPending: false,
      isLoading: false,
    }));
    mockUseThreads.mockReset();
    mockUseThreads.mockImplementation((rows: { folder_name: string; uid: number }[]) => {
      const out = new Map();
      for (const r of rows) {
        const t = threads[`${r.folder_name}:${r.uid}`];
        if (t) out.set(`${r.folder_name}\n${r.uid}`, t.map(([f, u]) => threadMessage(f, u)));
      }
      return out;
    });
    useConversationRowsStore.setState({ expanded: [], folded: null, order: null, orderAt: -1 });
    useUiStore.setState({
      viewMode: "mail",
      activeFolder: "INBOX",
      activeTagId: null,
      readingPane: "right",
      density: "comfortable",
      effectiveAnimationMode: "off",
      conversationView: true,
      selectedMessageUid: 1000,
      listCursorUid: null,
      selectedMessageUids: [],
      bulkSelectMode: false,
      searchActive: false,
    });
  });

  it("expands and collapses a conversation with its count badge, newest first", () => {
    render(<MessageList />);
    expect(toggleOf(1000)).toBeNull(); // a single message has no badge
    const toggle = toggleOf(998)!;
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggle);
    expect(toggleOf(998)!.getAttribute("aria-expanded")).toBe("true");
    expect(subRows()).toEqual(["INBOX:998", "Sent:980", "INBOX:975"]);
    // The reply in Sent carries its folder.
    const sent = document.querySelector('[data-sub-row="Sent:980"]')!;
    expect(sent.textContent).toContain("Sent");
    // The badge does not open the conversation.
    expect(useUiStore.getState().selectedMessageUid).toBe(1000);
    fireEvent.click(toggleOf(998)!);
    expect(subRows()).toEqual([]);
  });

  it("shows a loading line until the conversation's messages arrive", () => {
    threads = {};
    const { rerender } = render(<MessageList />);
    fireEvent.click(toggleOf(998)!);
    expect(subRows()).toEqual(["loading"]);
    threads = { "INBOX:998": [["INBOX", 975], ["INBOX", 998]] };
    rerender(<MessageList />);
    expect(subRows()).toEqual(["INBOX:998", "INBOX:975"]);
  });

  it("expanding marks nothing read: it opens no message and loads the thread only", () => {
    render(<MessageList />);
    fireEvent.click(toggleOf(998)!);
    expect(mockUseThreads).toHaveBeenLastCalledWith([expect.objectContaining({ folder_name: "INBOX", uid: 998 })]);
    // The only message details asked for are the open message's.
    const asked = new Set(mockUseMessage.mock.calls.map(([f, u]) => `${f}:${u}`));
    expect([...asked].filter((k) => k !== "INBOX:1000" && k !== ":0" && k !== "INBOX:0")).toEqual([]);
    expect(updateFlags).not.toHaveBeenCalled();
    expect(useUiStore.getState().selectedMessageUid).toBe(1000);
  });

  it("a click on a message in another folder opens it there", () => {
    render(<MessageList />);
    fireEvent.click(toggleOf(998)!);
    fireEvent.click(document.querySelector('[data-sub-row="Sent:980"] [data-testid="conversation-sub-row"]')!);
    expect(useUiStore.getState().activeFolder).toBe("Sent");
    expect(useUiStore.getState().selectedMessageUid).toBe(980);
  });

  it("a click on a message in the folder opens it, highlighted under its row", () => {
    const { rerender } = render(<MessageList />);
    fireEvent.click(toggleOf(998)!);
    detail = { uid: 975, folder_name: "INBOX", date: message("INBOX", 975).date, thread: threads["INBOX:998"].map(([f, u]) => threadMessage(f, u)) };
    fireEvent.click(document.querySelector('[data-sub-row="INBOX:975"] [data-testid="conversation-sub-row"]')!);
    rerender(<MessageList />);
    expect(useUiStore.getState().selectedMessageUid).toBe(975);
    expect(selectedLine()).toBe("sub:INBOX:975");
  });

  it("expands the open message's conversation by itself, highlights and scrolls to the message", () => {
    // A conversation further down: row 972 holds 950 (no row of its own).
    threadCounts = { "INBOX:972": 2 };
    const { rerender } = render(<MessageList />);
    expect(list().scrollTop).toBe(0);
    open("INBOX", 950, [["INBOX", 950], ["INBOX", 972]]);
    rerender(<MessageList />);
    expect(subRows()).toContain("INBOX:950");
    expect(toggleOf(972)!.getAttribute("aria-expanded")).toBe("true");
    expect(selectedLine()).toBe("sub:INBOX:950");
    expect(list().scrollTop).toBeGreaterThan(0);
    expect(subInView("INBOX", 950)).toBe(true);
    // The row itself is not shown as open; its message is.
    expect(document.querySelector('[data-row-uid="972"] [aria-selected="true"]')).toBeNull();
  });

  it("collapses the self-expanded conversation when another is opened, but not one expanded by hand", () => {
    const { rerender } = render(<MessageList />);
    open("INBOX", 975, threads["INBOX:998"]);
    rerender(<MessageList />);
    expect(subRows()).toEqual(["INBOX:998", "Sent:980", "INBOX:975"]);
    open("INBOX", 990, [["INBOX", 990]]);
    rerender(<MessageList />);
    expect(subRows()).toEqual([]);

    // By hand: it stays.
    fireEvent.click(toggleOf(998)!);
    open("INBOX", 985, [["INBOX", 985]]);
    rerender(<MessageList />);
    expect(subRows()).toEqual(["INBOX:998", "Sent:980", "INBOX:975"]);
  });

  it("a self-expanded conversation collapsed by hand stays collapsed while its message is open", () => {
    const { rerender } = render(<MessageList />);
    open("INBOX", 975, threads["INBOX:998"]);
    rerender(<MessageList />);
    fireEvent.click(toggleOf(998)!);
    rerender(<MessageList />);
    expect(subRows()).toEqual([]);
    // The row stands for the message again.
    expect(selectedLine()).toBe("998");
    fireEvent.click(toggleOf(998)!);
    expect(subRows()).toEqual(["INBOX:998", "Sent:980", "INBOX:975"]);
  });

  it("gives j / k the lines: an expanded conversation's messages in this folder", () => {
    const { rerender } = render(<MessageList />);
    open("INBOX", 975, threads["INBOX:998"]);
    rerender(<MessageList />);
    const { order, orderAt } = useConversationRowsStore.getState();
    const keys = order!.map((r) => `${r.folder}:${r.uid}`);
    // Its row is replaced by its messages here; the reply in Sent is skipped.
    expect(keys.slice(0, 5)).toEqual(["INBOX:1000", "INBOX:999", "INBOX:998", "INBOX:975", "INBOX:997"]);
    expect(orderAt).toBe(3);
  });

  it("changes nothing with conversation view off", () => {
    useUiStore.setState({ conversationView: false });
    const { rerender } = render(<MessageList />);
    // The count is shown, but it expands nothing.
    expect(toggleOf(998)).toBeNull();
    expect(document.querySelector('[data-row-uid="998"]')!.textContent).toContain("2");
    open("INBOX", 975, threads["INBOX:998"]);
    rerender(<MessageList />);
    expect(subRows()).toEqual([]);
    expect(useConversationRowsStore.getState().order).toBeNull();
    expect(mockUseThreads).toHaveBeenLastCalledWith([]);
  });

  it("is not offered in a tag's list", () => {
    tag.messages = [message("INBOX", 998), message("Sent", 980)];
    useUiStore.setState({ activeTagId: "t1" });
    render(<MessageList />);
    expect(document.querySelector('[data-row-uid="998"]')).not.toBeNull();
    expect(screen.queryAllByTestId("conversation-toggle")).toEqual([]);
    tag.messages = [];
  });
});

describe("the list's count", () => {
  beforeEach(() => {
    uids = { INBOX: [3, 2, 1] };
    threadCounts = { "INBOX:3": 4 };
    threads = {};
    detail = null;
    mockUseMessages.mockImplementation((folder: string) => listQuery(folder));
    mockUseMessage.mockImplementation(() => ({ data: undefined, isPending: false, isLoading: false }));
    mockUseThreads.mockImplementation(() => new Map());
    useConversationRowsStore.setState({ expanded: [], folded: null, order: null, orderAt: -1 });
    useUiStore.setState({
      viewMode: "mail",
      activeFolder: "INBOX",
      activeTagId: null,
      conversationView: true,
      selectedMessageUid: null,
      selectedMessageUids: [],
      bulkSelectMode: false,
      searchActive: false,
    });
  });

  it("counts conversations in conversation view", () => {
    render(<MessageList />);
    expect(screen.getByText("3 conversations")).toBeTruthy();
    expect(screen.queryByText(/messages$/)).toBeNull();
  });

  it("says one conversation for a single one", () => {
    uids = { INBOX: [3] };
    render(<MessageList />);
    expect(screen.getByText("1 conversation")).toBeTruthy();
  });

  it("counts messages with conversation view off", () => {
    useUiStore.setState({ conversationView: false });
    render(<MessageList />);
    expect(screen.getByText("3 messages")).toBeTruthy();
    expect(screen.queryByText(/conversations?$/)).toBeNull();
  });

  it("counts messages in a tag's list, which has a row per message", () => {
    tag.messages = [message("INBOX", 3), message("Sent", 2)];
    useUiStore.setState({ activeTagId: "t1" });
    render(<MessageList />);
    expect(screen.getByText("2 messages")).toBeTruthy();
    tag.messages = [];
  });
});

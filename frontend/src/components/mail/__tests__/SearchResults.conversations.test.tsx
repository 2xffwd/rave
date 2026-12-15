import { act, fireEvent, render } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { useUiStore } from "@/stores/useUiStore";
import { useConversationRowsStore } from "@/stores/useConversationRowsStore";
import { useUrlSync } from "@/hooks/useUrlSync";
import { PHONE_QUERY } from "@/lib/breakpoints";
import { refreshLayout } from "@/lib/layout";

// Search results and the thread view: a message of a hit's conversation that
// is no hit itself (opened from the thread view, often in another folder) is
// listed under the hit the user came from, highlighted and scrolled to; the
// conversation's other messages that are no hits are subdued. The search stays.

vi.mock("framer-motion", async () => {
  const React = await import("react");
  return {
    AnimatePresence: ({ children }: { children: React.ReactNode }) => <>{children}</>,
    motion: {
      div: ({ children, ...props }: React.HTMLAttributes<HTMLDivElement>) => <div {...props}>{children}</div>,
    },
  };
});

const DAY = 86_400;

/** Uid n is dated n days after the epoch, so a higher uid is newer. */
const hit = (uid: number, folder: string) => ({
  uid,
  folder_id: `${folder}-id`,
  folder_name: folder,
  score: 1,
  from_name: `Sender ${uid}`,
  from_address: `s${uid}@example.com`,
  to_addresses: "",
  subject: `Invoice ${uid}`,
  snippet: "",
  date: new Date(uid * DAY * 1000).toISOString(),
  date_epoch: uid * DAY,
  flags: "\\Seen",
  has_attachments: false,
  tags: [],
  attachment_match: null,
  highlights: { subject: [], from_name: [], from_address: [], snippet: [] },
});
const threadMessage = (folder: string, uid: number) => ({
  ...hit(uid, folder),
  message_id: `<${folder}-${uid}@example.com>`,
  in_reply_to: null,
  cc_addresses: "",
  size: 1024,
  snippet: `Snippet ${uid}`,
});

// The conversation: hits INBOX 4 and INBOX 7; no hits: Sent 8 (a reply) and INBOX 9.
const CONVERSATION = [threadMessage("INBOX", 4), threadMessage("INBOX", 7), threadMessage("Sent", 8), threadMessage("INBOX", 9)];
const inConversation = (folder: string, uid: number) =>
  CONVERSATION.some((m) => m.folder_name === folder && m.uid === uid);

const { data, useMessageCalls, updateFlags } = vi.hoisted(() => ({
  data: { results: [] as ReturnType<typeof hit>[] },
  useMessageCalls: [] as [string, number][],
  updateFlags: vi.fn(),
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
  // The reading pane's query: the open message with its conversation.
  useMessage: (folder: string, uid: number) => {
    useMessageCalls.push([folder, uid]);
    if (!folder || uid <= 0) return { data: undefined };
    const thread = inConversation(folder, uid) ? CONVERSATION : [threadMessage(folder, uid)];
    return { data: { uid, folder_name: folder, thread }, isLoading: false };
  },
  useUpdateFlags: () => ({ mutate: updateFlags }),
}));
vi.mock("@/hooks/useFolders", () => ({
  useFolders: () => ({ data: { folders: [{ name: "INBOX" }, { name: "Sent" }, { name: "Work" }] } }),
}));
vi.mock("@/hooks/useRecentSearches", () => ({ useRememberSearch: () => vi.fn() }));
vi.mock("@/hooks/useShownQuickFilters", () => ({ useShownQuickFilters: () => [] }));
vi.mock("@/hooks/useSenderImage", () => ({ useSenderImage: () => undefined, setSenderImageLookupsPaused: () => {} }));
vi.mock("../BulkActionBar", () => ({ BulkActionBar: () => null }));

import { SearchResults } from "../SearchResults";

function Harness() {
  useUrlSync();
  return <SearchResults />;
}

function screenWidth(phone: boolean) {
  vi.stubGlobal("matchMedia", (q: string) => ({
    matches: phone && q === PHONE_QUERY,
    media: q,
    addEventListener() {},
    removeEventListener() {},
  }));
  refreshLayout();
}

const ROW = 50;
const VIEW = 150;
const list = () => document.querySelector('[data-testid="search-results-list-transition"]') as HTMLElement;
const hitRow = (folder: string, uid: number) =>
  document.querySelector(`[data-search-result-folder="${folder}"][data-search-result-uid="${uid}"]`) as HTMLElement | null;
const subLine = (folder: string, uid: number) =>
  document.querySelector(`[data-search-sub-row="${folder}:${uid}"]`) as HTMLElement | null;
const subRow = (folder: string, uid: number) =>
  subLine(folder, uid)?.querySelector('[data-testid="conversation-sub-row"]') as HTMLElement | null;
/** The lines in order: "hit INBOX:4", "sub Sent:8", ... */
const lines = () =>
  Array.from(document.querySelectorAll<HTMLElement>("[data-search-result-uid], [data-search-sub-row]")).map((el) =>
    el.dataset.searchSubRow ? `sub ${el.dataset.searchSubRow}` : `hit ${el.dataset.searchResultFolder}:${el.dataset.searchResultUid}`,
  );
const isOpenHit = (el: HTMLElement | null) => !!el && el.className.split(" ").includes("bg-accent");

/** As ThreadView.openMessage: the message's folder, then the message. */
function openFromThreadView(folder: string, uid: number) {
  act(() => {
    const ui = useUiStore.getState();
    if (ui.activeFolder !== folder) ui.setActiveFolder(folder);
    useUiStore.getState().selectMessage(uid);
  });
}

const originalRect = Element.prototype.getBoundingClientRect;

beforeEach(() => {
  vi.clearAllMocks();
  useMessageCalls.length = 0;
  // Newest first: INBOX 10 and Work 5 belong to other conversations.
  data.results = [hit(10, "INBOX"), hit(7, "INBOX"), hit(5, "Work"), hit(4, "INBOX"), hit(3, "Work"), hit(2, "Work")];
  window.history.replaceState(null, "", "/mail");
  useConversationRowsStore.setState({ searchOrder: null, searchOrderAt: -1 });
  useUiStore.setState({
    viewMode: "mail",
    activeFolder: "INBOX",
    activeTagId: null,
    activeYear: null,
    activeSource: null,
    listFilters: [],
    selectedMessageUid: null,
    listCursorUid: null,
    searchQuery: "Invoice",
    searchActive: true,
    selectedMessageUids: [],
    bulkSelectMode: false,
    listAvatarsPhone: true,
    listAvatarsWide: false,
  });
  screenWidth(false);
  // Every line is ROW high, in order; the list shows three.
  Element.prototype.getBoundingClientRect = function (this: HTMLElement): DOMRect {
    const rect = (top: number, height: number) =>
      ({ top, bottom: top + height, height, left: 0, right: 200, width: 200, x: 0, y: top, toJSON: () => ({}) }) as DOMRect;
    if (this.dataset?.testid === "search-results-list-transition") return rect(0, VIEW);
    const all = Array.from(document.querySelectorAll("[data-search-result-uid], [data-search-sub-row]"));
    const i = all.indexOf(this);
    if (i < 0) return rect(0, 0);
    return rect(i * ROW - (list()?.scrollTop ?? 0), ROW);
  };
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockImplementation(function (this: HTMLElement) {
    return this.dataset?.testid === "search-results-list-transition" ? VIEW : 0;
  });
});

afterEach(() => {
  Element.prototype.getBoundingClientRect = originalRect;
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("search results and the thread view", () => {
  it("a jump to a message that is no hit expands the hit it came from, the message highlighted and in view", () => {
    render(<Harness />);
    fireEvent.click(hitRow("INBOX", 4)!);
    expect(useUiStore.getState().selectedMessageUid).toBe(4);
    expect(lines().filter((l) => l.startsWith("sub"))).toEqual([]);

    // The reply in Sent, from the thread view.
    openFromThreadView("Sent", 8);

    // Under hit 4 (the one it came from), not hit 7 (the conversation's newest).
    expect(lines()).toEqual([
      "hit INBOX:10",
      "hit INBOX:7",
      "hit Work:5",
      "hit INBOX:4",
      "sub INBOX:9",
      "sub Sent:8",
      "sub INBOX:7",
      "sub INBOX:4",
      "hit Work:3",
      "hit Work:2",
    ]);
    expect(subRow("Sent", 8)!.getAttribute("aria-selected")).toBe("true");
    expect(subRow("INBOX", 9)!.getAttribute("aria-selected")).toBe("false");
    // Not hits: subdued; hits: as usual.
    expect(subRow("Sent", 8)!.dataset.subdued).toBe("true");
    expect(subRow("INBOX", 9)!.dataset.subdued).toBe("true");
    expect(subRow("INBOX", 9)!.title).toBe("In the conversation, not a search hit");
    expect(subRow("INBOX", 7)!.dataset.subdued).toBeUndefined();
    expect(subRow("INBOX", 4)!.dataset.subdued).toBeUndefined();
    // Every line names its folder, as the hits do.
    expect(subRow("INBOX", 9)!.textContent).toContain("Inbox");
    // No hit is shown as open.
    expect(data.results.some((r) => isOpenHit(hitRow(r.folder_name, r.uid)))).toBe(false);

    // Line 5 (Sent 8) is in view, with three lines' buffer.
    const top = 5 * ROW;
    const scrollTop = list().scrollTop;
    expect(top).toBeGreaterThanOrEqual(scrollTop);
    expect(top + ROW).toBeLessThanOrEqual(scrollTop + VIEW + 3 * ROW);
    expect(scrollTop).toBeGreaterThan(0);

    // j / k step through the lines: the conversation instead of hit 4.
    expect(useConversationRowsStore.getState().searchOrder?.map((r) => `${r.folder}:${r.uid}`)).toEqual([
      "INBOX:10", "INBOX:7", "Work:5", "INBOX:9", "Sent:8", "INBOX:7", "INBOX:4", "Work:3", "Work:2",
    ]);
    expect(useConversationRowsStore.getState().searchOrderAt).toBe(4);
  });

  it("without a hit to come from (a reload) uses the conversation's newest hit", () => {
    useUiStore.setState({ activeFolder: "Sent", selectedMessageUid: 8 });
    render(<Harness />);
    const at = lines().indexOf("hit INBOX:7");
    expect(lines().slice(at, at + 5)).toEqual(["hit INBOX:7", "sub INBOX:9", "sub Sent:8", "sub INBOX:7", "sub INBOX:4"]);
    expect(subRow("Sent", 8)!.getAttribute("aria-selected")).toBe("true");
  });

  it("a jump to another hit highlights that hit, also after a folder change, and folds the conversation away", () => {
    render(<Harness />);
    fireEvent.click(hitRow("INBOX", 4)!);
    openFromThreadView("Sent", 8);
    expect(subLine("Sent", 8)).not.toBeNull();

    // Back to INBOX, to hit 7.
    openFromThreadView("INBOX", 7);
    expect(isOpenHit(hitRow("INBOX", 7))).toBe(true);
    expect(isOpenHit(hitRow("INBOX", 4))).toBe(false);
    expect(lines().some((l) => l.startsWith("sub"))).toBe(false);
    // Hit 7 (line 1) is in view.
    expect(list().scrollTop).toBeLessThanOrEqual(ROW);

    // And a hit in the same folder.
    openFromThreadView("INBOX", 4);
    expect(isOpenHit(hitRow("INBOX", 4))).toBe(true);
    expect(isOpenHit(hitRow("INBOX", 7))).toBe(false);
  });

  it("keeps the search, in the store and the URL, when the thread view changes folder", () => {
    render(<Harness />);
    fireEvent.click(hitRow("INBOX", 4)!);
    openFromThreadView("Sent", 8);
    const ui = useUiStore.getState();
    expect(ui.searchActive).toBe(true);
    expect(ui.searchQuery).toBe("Invoice");
    expect(ui.activeFolder).toBe("Sent");
    expect(window.location.hash).toContain("q=Invoice");
    expect(window.location.hash).toContain("/Sent/8");
    // Every hit is still listed.
    expect(lines().filter((l) => l.startsWith("hit"))).toHaveLength(data.results.length);
  });

  it("a click on a line opens that message in its own folder, the conversation still listed", () => {
    render(<Harness />);
    fireEvent.click(hitRow("INBOX", 4)!);
    openFromThreadView("Sent", 8);
    fireEvent.click(subRow("INBOX", 9)!);
    const ui = useUiStore.getState();
    expect(ui.activeFolder).toBe("INBOX");
    expect(ui.selectedMessageUid).toBe(9);
    expect(ui.searchActive).toBe(true);
    expect(subRow("INBOX", 9)!.getAttribute("aria-selected")).toBe("true");
    expect(subRow("Sent", 8)!.getAttribute("aria-selected")).toBe("false");
  });

  it("marks nothing read: only the open message's own details are asked for", () => {
    render(<Harness />);
    fireEvent.click(hitRow("INBOX", 4)!);
    openFromThreadView("Sent", 8);
    fireEvent.click(subRow("INBOX", 9)!);
    expect(updateFlags).not.toHaveBeenCalled();
    const asked = new Set(useMessageCalls.filter(([f]) => f).map(([f, u]) => `${f}:${u}`));
    expect([...asked].sort()).toEqual(["INBOX:4", "INBOX:9", "Sent:8"]);
  });

  it("on a phone a tap on a line opens it", () => {
    screenWidth(true);
    render(<Harness />);
    fireEvent.click(hitRow("INBOX", 4)!);
    openFromThreadView("Sent", 8);
    expect(subLine("Sent", 8)!.style.height).toBe("52px");
    act(() => useUiStore.setState({ mobilePanelView: "list" }));
    fireEvent.click(subRow("INBOX", 9)!);
    expect(useUiStore.getState().selectedMessageUid).toBe(9);
    expect(useUiStore.getState().mobilePanelView).toBe("reading");
  });
});

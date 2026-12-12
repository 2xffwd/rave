import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { Children, isValidElement, type Key, type ReactNode } from "react";

vi.mock("@/hooks/useMute", async () => (await import("@/test/muteFollowUpMocks")).muteModule);
vi.mock("@/hooks/useFollowUps", async () => (await import("@/test/muteFollowUpMocks")).followUpModule);
vi.mock("framer-motion", async () => {
  const React = await import("react");
  const { useRef, useEffect, useState } = React;

  function getKeyedChildren(children: ReactNode) {
    return Children.toArray(children).filter(
      (child): child is React.ReactElement => isValidElement(child) && child.key != null,
    );
  }

  function AnimatePresence({ children }: { children: ReactNode }) {
    const prevChildrenByKeyRef = useRef(new Map<Key, React.ReactElement>());
    const prevKeysRef = useRef(new Set<Key>());
    const [displayChildren, setDisplayChildren] = useState<React.ReactElement[]>([]);

    useEffect(() => {
      const keyedChildren = getKeyedChildren(children);
      const currentKeys = new Set(keyedChildren.map((child) => child.key as Key));

      const exitingChildren = Array.from(prevKeysRef.current)
        .filter((key) => !currentKeys.has(key))
        .map((key) => prevChildrenByKeyRef.current.get(key))
        .filter((child): child is React.ReactElement => child != null);

      const nextChildren = [...keyedChildren, ...exitingChildren];
      setDisplayChildren(nextChildren);

      for (const child of keyedChildren) {
        prevChildrenByKeyRef.current.set(child.key as Key, child);
      }
      prevKeysRef.current = currentKeys;
    }, [children]);

    return <>{displayChildren}</>;
  }

  return {
    AnimatePresence,
    motion: {
      div: ({ children, ...props }: React.HTMLAttributes<HTMLDivElement>) => <div {...props}>{children}</div>,
    },
  };
});

const { mockUiState, mockUseMessages, mockUseTagMessages } = vi.hoisted(() => ({
  mockUiState: {
    activeFolder: "INBOX",
    activeSource: null as string | null,
    listFilters: [] as string[],
    activeTagId: null as string | null,
    density: "comfortable" as "compact" | "comfortable",
    selectedMessageUid: 1 as number | null,
    selectedMessageUids: [] as number[],
    bulkSelectMode: false,
    keyboardNav: false,
    readingPane: "right" as "right" | "bottom" | "off",
    lastReadingPane: "right" as "right" | "bottom",
    effectiveAnimationMode: "medium" as "rich" | "medium" | "subtle" | "off",
    listAvatarsPhone: true,
    listAvatarsWide: false,
    selectMessage: vi.fn(),
    toggleBulkSelect: vi.fn(),
    selectAllMessages: vi.fn(),
    clearBulkSelection: vi.fn(),
    setKeyboardNav: vi.fn(),
  },
  mockUseMessages: vi.fn(),
  mockUseTagMessages: vi.fn(),
}));

const mobile = vi.hoisted(() => ({ value: true }));
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => mobile.value }));
vi.mock("@/hooks/useSenderImage", () => ({ useSenderImage: () => undefined, setSenderImageLookupsPaused: () => {} }));

vi.mock("@/hooks/useLayoutPrefs", () => ({
  useLayoutPrefs: () => ({ setReadingPane: vi.fn(), setConversationView: vi.fn(), setMarkReadDelay: vi.fn() }),
}));

vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: ({ count, estimateSize }: { count: number; estimateSize: () => number }) => {
    const size = estimateSize();
    return {
      getVirtualItems: () =>
        Array.from({ length: count }, (_, index) => ({
          index,
          start: index * size,
          size,
        })),
      getTotalSize: () => count * size,
    };
  },
}));

vi.mock("@/hooks/useShownQuickFilters", () => ({
  useShownQuickFilters: () => ["unread", "flagged", "attachments"],
}));

vi.mock("@/hooks/useFolderSources", () => ({
  useListScope: () => ({ year: null, source: null, filters: [] }),
  useListTitle: () => "List",
  useFolderSources: () => ({ data: undefined }),
}));

vi.mock("@/stores/useUiStore", () => {
  const useUiStore = (selector: (state: typeof mockUiState) => unknown) => selector(mockUiState);
  useUiStore.getState = () => mockUiState;
  return { useUiStore };
});

vi.mock("@/hooks/useTags", () => ({
  useTags: () => ({ data: { tags: [] } }),
  useTagMessages: mockUseTagMessages,
}));

vi.mock("@/hooks/useCompose", () => ({
  useGetDraftAttachments: () => ({ data: null, isPending: false }),
  useOutboxList: () => ({ data: { entries: [] } }),
}));

vi.mock("@/stores/useComposeStore", () => ({
  useComposeStore: () => ({
    openDraft: vi.fn(),
    isOpen: false,
  }),
}));

vi.mock("@/hooks/useSwipeActions", () => ({
  useRowSwipe: () => ({ swipe: undefined, snoozeTarget: null, closeSnooze: () => {}, pickSnooze: () => {} }),
}));

// The folder list (for "Empty trash") is not part of these tests.
vi.mock("@/hooks/useFolders", () => ({
  useFolders: () => ({ data: undefined }),
  useEmptyFolder: () => ({ mutate: vi.fn(), isPending: false }),
}));
vi.mock("../BulkActionBar", () => ({
  BulkActionBar: () => <div data-testid="bulk-action-bar" />,
}));

const mockUpdateFlags = vi.fn();

vi.mock("@/hooks/useSnooze", () => ({
  DEFAULT_SNOOZED_FOLDER: "Snoozed",
  useSnoozes: () => ({ data: undefined }),
  useSnoozedFolder: () => "Snoozed",
  useSnoozeTimes: () => new Map(),
  useSnooze: () => ({ mutate: vi.fn() }),
  useUnsnooze: () => ({ mutate: vi.fn() }),
}));

vi.mock("@/hooks/useMessages", async () => {
  const actual = await vi.importActual<typeof import("@/hooks/useMessages")>("@/hooks/useMessages");
  return {
    ...actual,
    useMessages: mockUseMessages,
    usePrefetchMessage: () => () => {},
    useMessage: () => ({ data: null, isPending: false }),
    useMessageByMessageId: () => ({ data: undefined, isPending: false }),
    useUpdateFlags: () => ({ mutate: mockUpdateFlags }),
    useRefreshFolder: () => vi.fn(),
  };
});

// Expanded conversations' messages (none loaded here).
vi.mock("@/hooks/useConversationThreads", () => ({ useConversationThreads: () => new Map() }));
import { MessageList } from "../MessageList";
import type { FolderId } from "@/types/folder";

function buildMessage(uid: number) {
  return {
    uid,
    folder_id: "encrypted-inbox-token" as FolderId,
    folder_name: "INBOX",
    subject: `Subject ${uid}`,
    from_address: "sender@example.com",
    from_name: `Sender ${uid}`,
    to_addresses: "receiver@example.com",
    cc_addresses: "",
    date: "2026-03-14T00:00:00Z",
    flags: "",
    size: 1024,
    has_attachments: false,
    snippet: "Snippet",
    reaction: null,
    tags: [],
    thread_count: 1,
    unread_count: 0,
  };
}

function setMessages(uids: number[]) {
  const messages = uids.map((uid) => buildMessage(uid));
  mockUseMessages.mockReturnValue({
    data: { pages: [{ messages, total_count: messages.length, syncing: false }] },
    isLoading: false,
    isFetching: false,
    isError: false,
    refetch: vi.fn(),
    fetchNextPage: vi.fn(),
    hasNextPage: false,
    isFetchingNextPage: false,
  });
}

beforeEach(() => {
  mockUiState.activeTagId = null;
  mockUseTagMessages.mockReturnValue({ data: { messages: [], total_count: 0 } });
  mockUiState.selectedMessageUid = null;
  mockUiState.selectedMessageUids = [];
  mockUiState.bulkSelectMode = false;
  mockUiState.selectMessage.mockReset();
  mockUiState.toggleBulkSelect.mockReset();
  mockUiState.clearBulkSelection.mockReset();
  setMessages([1, 2, 3]);
});

describe("opening a message while messages are selected", () => {
  it.each([
    ["a phone", true],
    ["a wide screen", false],
  ])("on %s a tap opens it and keeps the selection", (_, phone) => {
    mobile.value = phone;
    mockUiState.selectedMessageUids = [1];
    mockUiState.bulkSelectMode = true;
    render(<MessageList />);

    fireEvent.click(screen.getByText("Subject 2"));
    expect(mockUiState.selectMessage).toHaveBeenCalledWith(2);
    expect(mockUiState.clearBulkSelection).not.toHaveBeenCalled();
    expect(mockUiState.toggleBulkSelect).not.toHaveBeenCalled();
  });

  it("on a phone the circle selects without opening the message", () => {
    mobile.value = true;
    render(<MessageList />);
    fireEvent.click(screen.getAllByRole("button", { name: "Select" })[1]);
    expect(mockUiState.toggleBulkSelect).toHaveBeenCalledWith(2);
    expect(mockUiState.selectMessage).not.toHaveBeenCalled();
  });
});

describe("selecting on a wide screen", () => {
  beforeEach(() => {
    mobile.value = false;
    mockUiState.listAvatarsWide = false;
    mockUiState.selectAllMessages.mockReset();
  });

  /** Everything between the list header and the rows: if this does not change, nothing below moves. */
  function layoutAboveRows() {
    const scroller = screen.getByText("Subject 1").closest(".overflow-y-auto")!;
    const out: string[] = [];
    for (let el = scroller.previousElementSibling; el; el = el.previousElementSibling) out.unshift(el.className);
    return out;
  }

  it("the list header turns into the selection bar in place, at the same height", () => {
    const { rerender } = render(<MessageList />);
    const header = screen.getByTestId("list-header");
    expect(header.dataset.selecting).toBeUndefined();
    expect(header.textContent).toContain("List");
    expect(screen.queryByTestId("bulk-action-bar")).toBeNull();
    const before = layoutAboveRows();

    mockUiState.selectedMessageUids = [1, 2];
    mockUiState.bulkSelectMode = true;
    rerender(<MessageList />);

    // The same element, with a muted background and the same fixed height.
    expect(screen.getByTestId("list-header")).toBe(header);
    expect(header.dataset.selecting).toBe("true");
    expect(header.className.split(" ")).toEqual(expect.arrayContaining(["h-10", "bg-muted/50"]));
    // The actions sit inside it, next to the select-all box (now half-checked).
    expect(header.contains(screen.getByTestId("bulk-action-bar"))).toBe(true);
    const selectAll = screen.getByRole("checkbox", { name: "Select all" });
    expect(header.contains(selectAll)).toBe(true);
    expect(selectAll.getAttribute("aria-checked")).toBe("mixed");
    expect(header.textContent).not.toContain("List");
    // No bar of its own above the list: what sits above the rows is unchanged
    // apart from the header's background.
    const after = layoutAboveRows();
    expect(after).toHaveLength(before.length);
    expect(after.slice(1)).toEqual(before.slice(1));

    mockUiState.selectedMessageUids = [];
    mockUiState.bulkSelectMode = false;
    rerender(<MessageList />);
    expect(screen.getByTestId("list-header")).toBe(header);
    expect(header.className).not.toContain("bg-muted/50");
    expect(header.textContent).toContain("List");
  });

  it.each(["comfortable", "compact"] as const)("%s rows without circles each have a checkbox that selects without opening", (density) => {
    mockUiState.density = density;
    try {
      render(<MessageList />);
      const boxes = screen.getAllByRole("checkbox", { name: "Select" });
      expect(boxes).toHaveLength(3);
      fireEvent.click(boxes[1]);
      expect(mockUiState.toggleBulkSelect).toHaveBeenCalledWith(2);
      expect(mockUiState.selectMessage).not.toHaveBeenCalled();
    } finally {
      mockUiState.density = "comfortable";
    }
  });

  it("Shift-click on a checkbox adds the range from the last one toggled", () => {
    setMessages([1, 2, 3, 4, 5]);
    const { rerender } = render(<MessageList />);
    fireEvent.click(screen.getAllByRole("checkbox", { name: "Select" })[1]);
    expect(mockUiState.toggleBulkSelect).toHaveBeenCalledWith(2);

    // The store now holds 5 (selected earlier) and 2.
    mockUiState.selectedMessageUids = [5, 2];
    mockUiState.bulkSelectMode = true;
    rerender(<MessageList />);
    fireEvent.click(screen.getAllByRole("checkbox", { name: "Select" })[2], { shiftKey: true });
    expect(mockUiState.selectAllMessages).toHaveBeenCalledWith([5, 2, 3, 4]);
    expect(mockUiState.toggleBulkSelect).toHaveBeenCalledTimes(1);
    expect(mockUiState.selectMessage).not.toHaveBeenCalled();
  });

  it("Shift-click on a circle selects the range too", () => {
    mockUiState.listAvatarsWide = true;
    try {
      render(<MessageList />);
      expect(screen.queryAllByTestId("row-checkbox")).toHaveLength(0);
      fireEvent.click(screen.getAllByRole("button", { name: "Select" })[2]);
      fireEvent.click(screen.getAllByRole("button", { name: "Select" })[0], { shiftKey: true });
      expect(mockUiState.selectAllMessages).toHaveBeenCalledWith([1, 2, 3]);
    } finally {
      mockUiState.listAvatarsWide = false;
    }
  });
});


it("opens and selects tagged messages by folder when their UIDs match", () => {
  mobile.value = false;
  mockUiState.activeTagId = "imported-label";
  mockUseTagMessages.mockReturnValue({
    data: {
      messages: [
        buildMessage(1),
        { ...buildMessage(1), folder_name: "Archive", subject: "Imported message" },
      ],
      total_count: 2,
    },
  });
  render(<MessageList />);

  fireEvent.click(screen.getByText("Imported message"));
  expect(mockUiState.selectMessage).toHaveBeenCalledWith(1, "Archive");
  fireEvent.click(screen.getByRole("checkbox", { name: "Select all" }));
  expect(mockUiState.selectAllMessages).toHaveBeenCalledWith(["1:INBOX", "1:Archive"]);
});

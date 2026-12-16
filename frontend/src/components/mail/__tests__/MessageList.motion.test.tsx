import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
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

const { mockUiState, mockUseMessages, mockSetReadingPane } = vi.hoisted(() => ({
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
    selectMessage: vi.fn(),
    closeMessage: vi.fn(),
    toggleBulkSelect: vi.fn(),
    selectAllMessages: vi.fn(),
    clearBulkSelection: vi.fn(),
    setKeyboardNav: vi.fn(),
  },
  mockUseMessages: vi.fn(),
  mockSetReadingPane: vi.fn(),
}));

// The folder list (for "Empty trash") is not part of these tests.
vi.mock("@/hooks/useFolders", () => ({
  useFolders: () => ({ data: undefined }),
  useEmptyFolder: () => ({ mutate: vi.fn(), isPending: false }),
}));

vi.mock("@/hooks/useLayoutPrefs", () => ({
  useLayoutPrefs: () => ({ setReadingPane: mockSetReadingPane, setConversationView: vi.fn(), setMarkReadDelay: vi.fn() }),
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
  useTagMessages: () => ({ data: { messages: [], total_count: 0 }, isLoading: false, isFetching: false, isError: false, refetch: vi.fn() }),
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

vi.mock("@/hooks/useContactPhotos", () => ({ useSenderPhoto: () => undefined }));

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
import { MessageListItem, messageRowHeight } from "../MessageListItem";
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
    fetched_from: null,
  };
}

function setMessages(uids: number[]) {
  const messages = uids.map((uid) => buildMessage(uid));
  mockUseMessages.mockReturnValue({
    data: {
      pages: [{ messages, total_count: messages.length, syncing: false }],
    },
    isLoading: false,
    isFetching: false,
    isError: false,
    refetch: vi.fn(),
    fetchNextPage: vi.fn(),
    hasNextPage: false,
    isFetchingNextPage: false,
  });
}

describe("messageRowHeight", () => {
  it.each([
    ["compact", false, 36, 36],
    ["comfortable", false, 64, 82],
    // Phones keep their three-line layout whatever the density.
    ["compact", true, 84, 102],
    ["comfortable", true, 84, 102],
  ] as const)("sizes %s rows (mobile: %s)", (density, mobile, untagged, tagged) => {
    const tags = [{ id: "t1", name: "Work", color: "#f97316", keyword: "$label1" }];
    expect(messageRowHeight(density, mobile)).toBe(untagged);
    expect(messageRowHeight(density, mobile, [])).toBe(untagged);
    expect(messageRowHeight(density, mobile, tags)).toBe(tagged);
  });
});

describe("MessageList and MessageListItem motion transitions", () => {
  it("animates message rows enter/exit in non-off modes", () => {
    mockUiState.effectiveAnimationMode = "medium";
    setMessages([1, 2]);

    const { rerender } = render(<MessageList />);

    expect(screen.getAllByTestId("message-list-row-transition").length).toBe(2);

    setMessages([1]);
    rerender(<MessageList />);

    expect(screen.getByText("Subject 1")).toBeTruthy();
    expect(screen.queryAllByTestId("message-list-row-transition").length).toBeGreaterThanOrEqual(1);
  });

  it("applies bounded stagger only to newly changed visible rows", () => {
    mockUiState.effectiveAnimationMode = "rich";
    setMessages([1, 2, 3]);

    const { rerender } = render(<MessageList />);
    expect(screen.getAllByTestId("message-list-row-transition").length).toBe(3);

    setMessages([1, 2, 3, 4]);
    rerender(<MessageList />);

    const rows = screen.getAllByTestId("message-list-row-transition");
    const changedRows = rows.filter((row) => row.getAttribute("data-row-changed") === "true");
    expect(changedRows.length).toBe(1);
    expect(changedRows[0]?.getAttribute("data-row-uid")).toBe("4");

    const delay = Number(changedRows[0]?.getAttribute("data-row-stagger-delay") ?? "0");
    expect(delay).toBeGreaterThanOrEqual(0);
    expect(delay).toBeLessThanOrEqual(0.2);
  });

  it("renders static rows without motion wrappers when mode is off", () => {
    mockUiState.effectiveAnimationMode = "off";
    setMessages([1]);

    render(<MessageList />);

    expect(screen.queryByTestId("message-list-row-transition")).toBeNull();
    expect(screen.getByText("Subject 1")).toBeTruthy();
  });

  it("animates selected state transitions for medium and rich modes", () => {
    const message = buildMessage(42);

    mockUiState.effectiveAnimationMode = "medium";
    const { rerender } = render(
      <MessageListItem
        message={message}
        isSelected
        density="comfortable"
        onClick={vi.fn()}
        bulkSelectMode={false}
        isBulkSelected={false}
        onBulkToggle={vi.fn()}
        effectiveAnimationMode="medium"
      />,
    );
    expect(screen.getByTestId("message-list-item-selection-transition")).toBeTruthy();

    mockUiState.effectiveAnimationMode = "rich";
    rerender(
      <MessageListItem
        message={message}
        isSelected
        density="comfortable"
        onClick={vi.fn()}
        bulkSelectMode={false}
        isBulkSelected={false}
        onBulkToggle={vi.fn()}
        effectiveAnimationMode="rich"
      />,
    );
    expect(screen.getByTestId("message-list-item-selection-transition")).toBeTruthy();
  });

  it("uses transform/opacity-only transition declarations", () => {
    mockUiState.effectiveAnimationMode = "medium";
    setMessages([1]);

    render(<MessageList />);

    const row = screen.getByTestId("message-list-row-transition");
    const serialized = row.getAttribute("data-motion-props") ?? "";

    for (const forbidden of ["width", "height", "top", "left"]) {
      expect(serialized.includes(forbidden)).toBe(false);
    }
  });

  it("keeps virtualization offset in top so motion transforms cannot stack rows", () => {
    mockUiState.effectiveAnimationMode = "medium";
    setMessages([1, 2]);

    render(<MessageList />);

    const rows = screen.getAllByTestId("message-list-row-transition");
    const secondRow = rows[1];

    expect(secondRow?.style.top).toBe("64px");
    expect(secondRow?.style.transform).toBe("");
  });
});

describe("the reading pane button", () => {
  it("hiding the pane closes the open message, so the list takes the width", () => {
    mockUiState.readingPane = "right";
    mockUiState.selectedMessageUid = 1;
    mockUiState.closeMessage.mockClear();
    mockSetReadingPane.mockClear();
    setMessages([1, 2]);

    render(<MessageList />);
    fireEvent.click(screen.getByRole("button", { name: "Hide reading pane" }));

    expect(mockUiState.closeMessage).toHaveBeenCalledTimes(1);
    expect(mockSetReadingPane).toHaveBeenCalledWith("off");
  });

  it("showing it again brings back the position from Settings and closes nothing", () => {
    mockUiState.readingPane = "off";
    mockUiState.lastReadingPane = "bottom";
    mockUiState.closeMessage.mockClear();
    mockSetReadingPane.mockClear();
    setMessages([1]);

    render(<MessageList />);
    fireEvent.click(screen.getByRole("button", { name: "Show reading pane" }));

    expect(mockSetReadingPane).toHaveBeenCalledWith("bottom");
    expect(mockUiState.closeMessage).not.toHaveBeenCalled();
    mockUiState.readingPane = "right";
    mockUiState.lastReadingPane = "right";
  });
});

import { render, screen, fireEvent } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";

vi.mock("@/hooks/useMute", async () => (await import("@/test/muteFollowUpMocks")).muteModule);
vi.mock("@/hooks/useFollowUps", async () => (await import("@/test/muteFollowUpMocks")).followUpModule);
vi.mock("framer-motion", () => ({
  AnimatePresence: ({ children }: { children: ReactNode }) => <>{children}</>,
  motion: { div: ({ children, ...props }: React.HTMLAttributes<HTMLDivElement>) => <div {...props}>{children}</div> },
}));

const { mockUiState } = vi.hoisted(() => ({
  mockUiState: {
    activeFolder: "Drafts",
    activeSource: null as string | null,
    listFilters: [] as string[],
    activeTagId: null as string | null,
    density: "comfortable" as "compact" | "comfortable",
    selectedMessageUid: null as number | null,
    selectedMessageUids: [] as number[],
    bulkSelectMode: false,
    keyboardNav: false,
    readingPane: "right" as "right" | "bottom" | "off",
    lastReadingPane: "right" as "right" | "bottom",
    effectiveAnimationMode: "off" as "rich" | "medium" | "subtle" | "off",
    selectMessage: vi.fn(),
    toggleBulkSelect: vi.fn(),
    selectAllMessages: vi.fn(),
    clearBulkSelection: vi.fn(),
    setKeyboardNav: vi.fn(),
    setOutboxOpen: vi.fn(),
    setMobilePanelView: vi.fn(),
  },
}));

// The folder list (for "Empty trash") is not part of these tests.
vi.mock("@/hooks/useFolders", () => ({
  useFolders: () => ({ data: undefined }),
  useEmptyFolder: () => ({ mutate: vi.fn(), isPending: false }),
}));

vi.mock("@/hooks/useLayoutPrefs", () => ({
  useLayoutPrefs: () => ({ setReadingPane: vi.fn(), setConversationView: vi.fn(), setMarkReadDelay: vi.fn() }),
}));

vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: ({ count, estimateSize }: { count: number; estimateSize: () => number }) => ({
    getVirtualItems: () =>
      Array.from({ length: count }, (_, i) => ({ index: i, start: i * estimateSize(), size: estimateSize() })),
    getTotalSize: () => count * estimateSize(),
  }),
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

const { outbox } = vi.hoisted(() => ({ outbox: { entries: [] as Record<string, unknown>[] } }));

vi.mock("@/hooks/useCompose", () => ({
  useGetDraftAttachments: () => ({ data: null, isPending: false }),
  useOutboxList: () => ({ data: outbox }),
}));

const mockOpenDraft = vi.fn();

vi.mock("@/stores/useComposeStore", () => ({
  useComposeStore: (selector?: (s: { openDraft: () => void; isOpen: boolean }) => unknown) => {
    const state = { openDraft: mockOpenDraft, isOpen: false };
    return selector ? selector(state) : state;
  },
}));

vi.mock("@/hooks/useSwipeActions", () => ({
  useRowSwipe: () => ({ swipe: undefined, snoozeTarget: null, closeSnooze: () => {}, pickSnooze: () => {} }),
}));

vi.mock("../BulkActionBar", () => ({
  BulkActionBar: () => null,
}));

const draftMessage = {
  uid: 1,
  folder_name: "Drafts",
  subject: "Draft subject",
  from_address: "me@example.com",
  from_name: "Me",
  to_addresses: "alice@example.com",
  cc_addresses: "",
  date: "2026-06-15T10:00:00Z",
  flags: "\\Draft \\Seen",
  size: 100,
  has_attachments: false,
  snippet: "Draft content",
  reaction: null,
  tags: [],
  thread_count: 1,
  unread_count: 0,
};

const mockMessageDetail = {
  uid: 1,
  folder_name: "Drafts",
  subject: "Draft subject",
  from_address: "me@example.com",
  from_name: "Me",
  to_addresses: [{ name: null, address: "alice@example.com" }],
  cc_addresses: [],
  date: "2026-06-15T10:00:00Z",
  flags: ["\\Draft", "\\Seen"],
  html: "<p>Draft body</p>",
  text: null,
  raw_headers: "Message-ID: <test-uuid-123@draft>\r\nSubject: Draft subject\r\n",
  attachments: [],
  thread: [],
  pgp_status: null,
};

vi.mock("@/hooks/useSnooze", () => ({
  DEFAULT_SNOOZED_FOLDER: "Snoozed",
  useSnoozes: () => ({ data: undefined }),
  useSnoozedFolder: () => "Snoozed",
  useSnoozeTimes: () => new Map(),
  useSnooze: () => ({ mutate: vi.fn() }),
  useUnsnooze: () => ({ mutate: vi.fn() }),
}));

vi.mock("@/hooks/useContactPhotos", () => ({ useSenderPhoto: () => undefined }));

vi.mock("@/hooks/useMessages", () => ({
  useRefreshFolder: () => vi.fn(),
  usePrefetchMessage: () => () => {},
  useMessages: () => ({
    data: { pages: [{ messages: [draftMessage], total_count: 1, syncing: false }] },
    isLoading: false,
    isFetching: false,
    isError: false,
    refetch: vi.fn(),
    fetchNextPage: vi.fn(),
    hasNextPage: false,
    isFetchingNextPage: false,
  }),
  useMessage: () => ({ data: mockMessageDetail, isPending: false }),
  useMessageByMessageId: () => ({ data: undefined, isPending: false }),
  useUpdateFlags: () => ({ mutate: vi.fn() }),
}));

// Expanded conversations' messages (none loaded here).
vi.mock("@/hooks/useConversationThreads", () => ({ useConversationThreads: () => new Map() }));
import { MessageList } from "../MessageList";

describe("Draft message in IMAP list", () => {
  it("renders the draft message row", () => {
    render(<MessageList />);
    expect(screen.getByText("Draft subject")).toBeTruthy();
  });

  it("clicking a draft message does not call selectMessage", () => {
    mockUiState.selectMessage = vi.fn();
    render(<MessageList />);
    const row = screen.getByText("Draft subject").closest("[data-testid]") ?? screen.getByText("Draft subject");
    fireEvent.click(row);
    expect(mockUiState.selectMessage).not.toHaveBeenCalled();
  });

  describe("scheduled with Send later", () => {
    afterEach(() => {
      outbox.entries = [];
    });

    it("shows when it goes and opens the Outbox instead of the editor", () => {
      outbox.entries = [
        { id: "o1", draft_id: "test-uuid-123", draft_uid: 1, scheduled: true, state: "scheduled", send_after: "2026-12-07T07:00:00Z" },
      ];
      mockOpenDraft.mockClear();
      mockUiState.setOutboxOpen = vi.fn();
      render(<MessageList />);
      expect(screen.getByText(/^Scheduled for /)).toBeTruthy();
      fireEvent.click(screen.getByText("Draft subject"));
      expect(mockUiState.setOutboxOpen).toHaveBeenCalledWith(true);
      expect(mockOpenDraft).not.toHaveBeenCalled();
    });

    it("a failed entry leaves the draft editable", () => {
      outbox.entries = [
        { id: "o1", draft_id: "test-uuid-123", draft_uid: 1, scheduled: true, state: "failed", send_after: "2026-12-07T07:00:00Z" },
      ];
      mockUiState.setOutboxOpen = vi.fn();
      render(<MessageList />);
      expect(screen.queryByText(/^Scheduled for /)).toBeNull();
      fireEvent.click(screen.getByText("Draft subject"));
      expect(mockUiState.setOutboxOpen).not.toHaveBeenCalled();
    });
  });
});

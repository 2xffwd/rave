import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";

vi.mock("@/hooks/useMute", async () => (await import("@/test/muteFollowUpMocks")).muteModule);
vi.mock("@/hooks/useFollowUps", async () => (await import("@/test/muteFollowUpMocks")).followUpModule);
vi.mock("framer-motion", () => ({
  AnimatePresence: ({ children }: { children: ReactNode }) => <>{children}</>,
  motion: { div: ({ children, ...props }: React.HTMLAttributes<HTMLDivElement>) => <div {...props}>{children}</div> },
}));

const { mockUiState, mockUseMessage, mockMutate, mockIsMobile } = vi.hoisted(() => ({
  mockUiState: {
    activeFolder: "INBOX",
    selectedMessageUid: 1 as number | null,
    mobilePanelView: "list" as "sidebar" | "list" | "reading",
    effectiveAnimationMode: "off" as "rich" | "medium" | "subtle" | "off",
    conversationView: true,
    markReadDelay: 0,
    readingBodyMode: "html" as "html" | "plain",
    readingShowHeaders: false,
    selectMessage: vi.fn(),
    setReadingBodyMode: vi.fn(),
    toggleReadingBodyMode: vi.fn(),
    toggleReadingShowHeaders: vi.fn(),
  },
  mockUseMessage: vi.fn(),
  mockMutate: vi.fn(),
  mockIsMobile: { value: false },
}));

vi.mock("@tanstack/react-query", () => ({
  useQueryClient: () => ({
    invalidateQueries: vi.fn(),
    getQueryData: () => ({ folders: [{ name: "INBOX" }, { name: "Sent" }] }),
  }),
}));

vi.mock("@/stores/useUiStore", () => {
  const useUiStore = (selector: (state: typeof mockUiState) => unknown) => selector(mockUiState);
  useUiStore.getState = () => mockUiState;
  return { useUiStore };
});

vi.mock("@/stores/useAuthStore", () => ({
  useAuthStore: (selector: (state: { activeAccountId: string }) => unknown) => selector({ activeAccountId: "acc-1" }),
}));

vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => mockIsMobile.value }));

vi.mock("@/hooks/useRemoteImages", () => ({
  useRemoteImageSettings: () => ({ data: undefined }),
  useAllowImagesFrom: () => ({ mutate: vi.fn(), isPending: false }),
}));

vi.mock("@/hooks/useMessages", () => ({
  useMessage: mockUseMessage,
  useUpdateFlags: () => ({ mutate: mockMutate }),
  prefetchNextMessage: vi.fn(),
}));

vi.mock("@/hooks/usePgp", () => ({
  usePgpKeys: () => ({ data: null }),
  useServerHealth: () => ({ data: undefined }),
  useServerCapability: () => false,
}));

vi.mock("../EmailRenderer", () => ({
  EmailRenderer: () => <div data-testid="email-renderer" />,
  hasRemoteResources: () => false,
}));

vi.mock("../ThreadView", () => ({
  ThreadView: () => <div data-testid="thread-view" />,
}));

vi.mock("../InviteCard", () => ({ InviteCard: () => null }));

vi.mock("@/hooks/useSenderImage", () => ({ useSenderImage: () => undefined }));
vi.mock("@/hooks/useDisplayPreferences", () => ({ useDisplayPreferences: () => ({ data: {} }) }));
vi.mock("../ReadingPane/index", () => ({
  AddressChip: ({ address }: { address: string }) => <span>{address}</span>,
  AddressList: () => null,
  AttachmentPreviewer: () => null,
  HeaderSkeleton: () => <div data-testid="header-skeleton" />,
  BodySkeleton: () => <div data-testid="body-skeleton" />,
  formatFileSize: (size: number) => `${size} B`,
  humanizeDate: () => "date",
  UnsubscribeButton: () => null,
}));

import { ReadingPane } from "../ReadingPane";

const threadMember = (uid: number, folder: string, seen: boolean) => ({
  uid,
  folder_name: folder,
  subject: `Subject ${uid}`,
  from_address: "sender@example.com",
  from_name: "Sender",
  date: "2026-03-14T00:00:00Z",
  flags: seen ? ["\\Seen"] : [],
  message_id: `<${uid}@ex>`,
  in_reply_to: null,
  has_attachments: false,
  snippet: "",
});

/** Show message `uid` (unread), in a thread with an older unread message 99. */
function show(uid: number) {
  mockUiState.selectedMessageUid = uid;
  mockUseMessage.mockReturnValue({
    data: {
      uid,
      folder_id: "inbox-id",
      folder_name: "INBOX",
      subject: `Subject ${uid}`,
      from_address: "sender@example.com",
      from_name: "Sender",
      to_addresses: [{ name: null, address: "receiver@example.com" }],
      cc_addresses: [],
      date: "2026-03-14T00:00:00Z",
      flags: [],
      html: "<p>Hello</p>",
      text: "Hello",
      raw_headers: "X-Test: yes",
      attachments: [],
      thread: [threadMember(99, "INBOX", false), threadMember(uid, "INBOX", false)],
    },
    isPending: false,
    isError: false,
    error: null,
    refetch: vi.fn(),
  });
}

const markedRead = () =>
  mockMutate.mock.calls.map(([args]) => args).filter((a) => a.flags.includes("\\Seen") && a.add).map((a) => a.uid);

describe("ReadingPane mark as read", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    mockMutate.mockReset();
    mockIsMobile.value = false;
    mockUiState.mobilePanelView = "list";
    mockUiState.conversationView = true;
    mockUiState.markReadDelay = 0;
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("'when opened' marks the message (and its conversation) read after the short dwell", () => {
    show(1);
    render(<ReadingPane />);
    act(() => vi.advanceTimersByTime(1499));
    expect(markedRead()).toEqual([]);
    act(() => vi.advanceTimersByTime(1));
    expect(markedRead().sort()).toEqual([1, 99]);
  });

  it("'when opened' is immediate on phones", () => {
    mockIsMobile.value = true;
    mockUiState.mobilePanelView = "reading";
    show(1);
    render(<ReadingPane />);
    act(() => vi.advanceTimersByTime(0));
    expect(markedRead()).toContain(1);
  });

  it("waits the chosen number of seconds", () => {
    mockUiState.markReadDelay = 5;
    show(1);
    render(<ReadingPane />);
    act(() => vi.advanceTimersByTime(4999));
    expect(markedRead()).toEqual([]);
    act(() => vi.advanceTimersByTime(1));
    expect(markedRead()).toContain(1);
  });

  it("moving on to another message before the delay leaves the first unread", () => {
    mockUiState.markReadDelay = 5;
    show(1);
    const { rerender } = render(<ReadingPane />);
    act(() => vi.advanceTimersByTime(3000));
    show(2);
    rerender(<ReadingPane />);
    act(() => vi.advanceTimersByTime(3000));
    expect(markedRead()).toEqual([]);
    act(() => vi.advanceTimersByTime(2000));
    expect(markedRead()).toContain(2);
    expect(markedRead()).not.toContain(1);
  });

  it("going back to the list before the delay leaves it unread", () => {
    mockUiState.markReadDelay = 2;
    show(1);
    const { rerender } = render(<ReadingPane />);
    act(() => vi.advanceTimersByTime(1000));
    mockUiState.selectedMessageUid = null;
    mockUseMessage.mockReturnValue({ data: undefined, isPending: true, isError: false, error: null, refetch: vi.fn() });
    rerender(<ReadingPane />);
    act(() => vi.advanceTimersByTime(10_000));
    expect(markedRead()).toEqual([]);
  });

  it("never marks read automatically when set to never", () => {
    mockUiState.markReadDelay = -1;
    show(1);
    render(<ReadingPane />);
    act(() => vi.advanceTimersByTime(120_000));
    expect(markedRead()).toEqual([]);
  });

  it("with conversation view off, marks only the message itself and shows no thread", () => {
    mockUiState.conversationView = false;
    show(1);
    render(<ReadingPane />);
    expect(screen.queryByTestId("thread-view")).toBeNull();
    act(() => vi.advanceTimersByTime(1500));
    expect(markedRead()).toEqual([1]);
  });

  it("with conversation view on, shows the thread", () => {
    show(1);
    render(<ReadingPane />);
    expect(screen.getByTestId("thread-view")).toBeTruthy();
  });

  it("plain text mode makes web addresses links, and the toggle is a lit Plain text button", () => {
    mockUiState.readingBodyMode = "plain";
    show(1);
    mockUseMessage.mockReturnValue({ ...mockUseMessage(), data: { ...mockUseMessage().data, text: "Review it at https://www.example.com/view/1" } });
    render(<ReadingPane />);
    const link = screen.getByRole("link", { name: "https://www.example.com/view/1" });
    expect(link.getAttribute("href")).toBe("https://www.example.com/view/1");
    const toggle = document.querySelector('button[aria-pressed="true"]');
    expect(toggle?.textContent).toMatch(/plain text/i);
    mockUiState.readingBodyMode = "html";
  });

  it("a cut-off subject expands on a tap and folds again", () => {
    show(1);
    const sh = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "scrollHeight");
    const ch = Object.getOwnPropertyDescriptor(HTMLElement.prototype, "clientHeight");
    Object.defineProperty(HTMLElement.prototype, "scrollHeight", { configurable: true, get() { return this.dataset?.testid === "reading-subject" ? 90 : 0; } });
    Object.defineProperty(HTMLElement.prototype, "clientHeight", { configurable: true, get() { return this.dataset?.testid === "reading-subject" ? 48 : 0; } });
    try {
      render(<ReadingPane />);
      const h = screen.getByTestId("reading-subject");
      expect(h.className).toContain("line-clamp-2");
      expect(h.getAttribute("aria-expanded")).toBe("false");
      act(() => h.click());
      expect(h.className).not.toContain("line-clamp-2");
      expect(h.getAttribute("aria-expanded")).toBe("true");
      act(() => h.click());
      expect(h.className).toContain("line-clamp-2");
    } finally {
      if (sh) Object.defineProperty(HTMLElement.prototype, "scrollHeight", sh);
      if (ch) Object.defineProperty(HTMLElement.prototype, "clientHeight", ch);
    }
  });
});

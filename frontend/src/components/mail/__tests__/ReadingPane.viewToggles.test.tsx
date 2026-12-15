import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";

// The view toggles under the headers stay on one line; icons alone when narrow.

vi.mock("@/hooks/useMute", async () => (await import("@/test/muteFollowUpMocks")).muteModule);
vi.mock("@/hooks/useFollowUps", async () => (await import("@/test/muteFollowUpMocks")).followUpModule);
vi.mock("framer-motion", () => ({
  AnimatePresence: ({ children }: { children: ReactNode }) => <>{children}</>,
  motion: { div: ({ children, ...props }: React.HTMLAttributes<HTMLDivElement>) => <div {...props}>{children}</div> },
}));

const { mockUiState, mockUseMessage, allowFrom, settings, proxy } = vi.hoisted(() => ({
  mockUiState: {
    activeFolder: "INBOX",
    selectedMessageUid: 1 as number | null,
    mobilePanelView: "reading",
    effectiveAnimationMode: "off",
    conversationView: false,
    markReadDelay: -1,
    readingBodyMode: "html",
    readingShowHeaders: false,
    selectMessage: vi.fn(),
    setReadingBodyMode: vi.fn(),
    toggleReadingBodyMode: vi.fn(),
    toggleReadingShowHeaders: vi.fn(),
  },
  mockUseMessage: vi.fn(),
  allowFrom: vi.fn(),
  settings: { value: { mode: "known", proxy_available: true, senders: [] as string[] } },
  proxy: { on: true },
}));

vi.mock("@tanstack/react-query", () => ({
  useQueryClient: () => ({ invalidateQueries: vi.fn(), getQueryData: () => ({ folders: [{ name: "INBOX" }] }) }),
}));
vi.mock("@/stores/useUiStore", () => {
  const useUiStore = (selector: (state: typeof mockUiState) => unknown) => selector(mockUiState);
  useUiStore.getState = () => mockUiState;
  return { useUiStore };
});
vi.mock("@/stores/useAuthStore", () => {
  const useAuthStore = (selector: (state: { activeAccountId: string }) => unknown) => selector({ activeAccountId: "acc-1" });
  useAuthStore.getState = () => ({ activeAccountId: "acc-1" });
  return { useAuthStore };
});
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => false }));
vi.mock("@/hooks/useRemoteImages", () => ({
  useRemoteImageSettings: () => ({ data: settings.value }),
  useAllowImagesFrom: () => ({ mutate: allowFrom, isPending: false }),
}));
vi.mock("@/hooks/useMessages", () => ({
  useMessage: mockUseMessage,
  useUpdateFlags: () => ({ mutate: vi.fn() }),
  prefetchNextMessage: vi.fn(),
}));
vi.mock("@/hooks/usePgp", () => ({
  usePgpKeys: () => ({ data: null }),
  useServerHealth: () => ({ data: undefined }),
  useServerCapability: (cap: string) => (cap === "image_proxy" ? proxy.on : false),
}));
vi.mock("../EmailRenderer", async () => {
  const { hasRemoteResources } = await import("@/lib/remoteResources");
  return {
    EmailRenderer: ({ blockRemoteResources, blockProxiedImages }: { blockRemoteResources?: boolean; blockProxiedImages?: boolean }) => (
      <div data-testid="email-renderer" data-block-remote={String(!!blockRemoteResources)} data-block-proxied={String(!!blockProxiedImages)} />
    ),
    hasRemoteResources,
  };
});
vi.mock("../ThreadView", () => ({ ThreadView: () => null }));
vi.mock("../InviteCard", () => ({ InviteCard: () => null }));
vi.mock("@/hooks/useSenderImage", () => ({ useSenderImage: () => undefined }));
vi.mock("@/hooks/useDisplayPreferences", () => ({ useDisplayPreferences: () => ({ data: {} }) }));
vi.mock("../ReadingPane/index", () => ({
  AddressChip: ({ address }: { address: string }) => <span>{address}</span>,
  AddressList: () => null,
  AttachmentPreviewer: () => null,
  HeaderSkeleton: () => null,
  BodySkeleton: () => null,
  formatFileSize: (size: number) => `${size} B`,
  humanizeDate: () => "date",
  UnsubscribeButton: () => null,
}));

import { COMPACT_VIEW_TOGGLES_PX, ReadingPane } from "../ReadingPane";

function show(uid: number, remoteImages: "load" | "ask" | undefined, attachments: unknown[] = []) {
  mockUiState.selectedMessageUid = uid;
  mockUseMessage.mockReturnValue({
    data: {
      uid,
      folder_id: "inbox-id",
      folder_name: "INBOX",
      subject: "News",
      from_address: "news@shop.example",
      from_name: "Shop",
      to_addresses: [],
      cc_addresses: [],
      date: "2026-03-14T00:00:00Z",
      flags: ["\\Seen"],
      html: '<p>Hi</p><img src="/api/img/u/1/s/x">',
      text: "Hi",
      raw_headers: "",
      attachments,
      thread: [],
      remote_images: remoteImages,
    },
    isPending: false,
    isError: false,
    error: null,
    refetch: vi.fn(),
  });
}

/** ResizeObserver stand-in: the test says how wide every observed element is. */
const observers = new Set<(width: number) => void>();
class FakeResizeObserver {
  constructor(private cb: ResizeObserverCallback) {}
  observe() {
    observers.add(this.fire);
  }
  fire = (width: number) => this.cb([{ contentRect: { width } } as ResizeObserverEntry], this as unknown as ResizeObserver);
  unobserve() {}
  disconnect() {
    observers.delete(this.fire);
  }
}
const setWidth = (width: number) => act(() => observers.forEach((f) => f(width)));

const NAMES = ["Collapse", "Plain text", "Headers", "Auto theme"];

describe("ReadingPane view toggles", () => {
  beforeEach(() => {
    vi.stubGlobal("ResizeObserver", FakeResizeObserver);
    allowFrom.mockReset();
    show(1, "load");
  });
  afterEach(() => {
    observers.clear();
    vi.unstubAllGlobals();
  });

  it("show their labels in a wide pane, on one line", () => {
    render(<ReadingPane />);
    setWidth(800);
    const row = screen.getByTestId("view-toggles");
    expect(row.dataset.compact).toBeUndefined();
    expect(row.className).toContain("flex-nowrap");
    for (const name of NAMES) {
      const button = within(row).getByRole("button", { name });
      expect(button.textContent).toBe(name);
      expect(button.className).toContain("whitespace-nowrap");
    }
  });

  it("are icons alone at 380 px, named and with a tooltip", () => {
    render(<ReadingPane />);
    setWidth(380);
    expect(380).toBeLessThan(COMPACT_VIEW_TOGGLES_PX);
    const row = screen.getByTestId("view-toggles");
    expect(row.dataset.compact).toBe("true");
    for (const name of NAMES) {
      const button = within(row).getByRole("button", { name });
      expect(button.textContent).toBe("");
      expect(button.getAttribute("title")).toBe(name);
    }
    setWidth(COMPACT_VIEW_TOGGLES_PX + 20);
    expect(within(row).getByRole("button", { name: "Headers" }).textContent).toBe("Headers");
  });
});

describe("ReadingPane attachment chips", () => {
  beforeEach(() => vi.stubGlobal("ResizeObserver", FakeResizeObserver));
  afterEach(() => {
    observers.clear();
    vi.unstubAllGlobals();
  });

  it("drag out of the browser as the attachment's download (#123)", () => {
    show(1, "load", [{ id: "2", filename: "Q4: report.pdf", content_type: "application/pdf", size: 10, content_id: null, inline: false }]);
    render(<ReadingPane />);
    const chip = screen.getByRole("button", { name: /Q4: report\.pdf/ });
    expect(chip.getAttribute("draggable")).toBe("true");
    const data = new Map<string, string>();
    const dt = { effectAllowed: "uninitialized", setData: (k: string, v: string) => void data.set(k, v), getData: (k: string) => data.get(k) ?? "" };
    fireEvent.dragStart(chip, { dataTransfer: dt });
    expect(data.get("DownloadURL")).toBe(`application/pdf:Q4_ report.pdf:${window.location.origin}/api/messages/inbox-id/1/attachments/2?account_id=acc-1`);
  });
});

"use client";

import { renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { InfiniteData } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createElement, type ReactNode } from "react";
import type { MessagesResponse } from "@/types/message";
import type { FolderId } from "@/types/folder";

const { mockApiGet } = vi.hoisted(() => ({
  mockApiGet: vi.fn(),
}));

vi.mock("@/lib/api", () => ({
  apiGet: mockApiGet,
}));

vi.mock("@/lib/ws-context", () => ({
  useWsStatus: () => ({ status: "connected", failCount: 0 }),
}));

import { useFolders } from "../useFolders";

function createWrapper() {
  const queryClient = new QueryClient({
    defaultOptions: { queries: { retry: false } },
  });
  return {
    queryClient,
    wrapper: function Wrapper({ children }: { children: ReactNode }) {
      return createElement(QueryClientProvider, { client: queryClient }, children);
    },
  };
}

const mockMessage = {
  uid: 1,
  folder_id: "encrypted-inbox-token" as FolderId,
  folder_name: "INBOX",
  subject: "Hello",
  from_address: "a@b.com",
  from_name: "Alice",
  to_addresses: "[]",
  cc_addresses: "[]",
  date: "2024-01-01",
  flags: "",
  size: 100,
  has_attachments: false,
  snippet: "Hello there",
  reaction: null,
  tags: [],
  thread_count: 1,
  unread_count: 1,
  fetched_from: null,
};

describe("useFolders", () => {
  afterEach(() => {
    mockApiGet.mockReset();
  });

  it("seeds the message cache for each folder from recent_messages", async () => {
    mockApiGet.mockResolvedValue({
      folders: [
        {
          name: "INBOX",
          delimiter: "/",
          attributes: [],
          is_subscribed: true,
          total_count: 1,
          unread_count: 1,
          recent_messages: [mockMessage],
        },
      ],
    });

    const { queryClient, wrapper } = createWrapper();
    const { result } = renderHook(() => useFolders(), { wrapper });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));

    const cached = queryClient.getQueryData<InfiniteData<MessagesResponse>>(["messages", "INBOX"]);
    expect(cached).toBeDefined();
    expect(cached!.pages[0].messages[0].subject).toBe("Hello");
    expect(cached!.pages[0].total_count).toBe(1);
  });

  it("gives the seeded list the folder's conversation count, as the list counts (#84)", async () => {
    // 359 messages in 205 conversations: the folder's own count is messages.
    mockApiGet.mockResolvedValue({
      folders: [
        {
          name: "Sent",
          delimiter: "/",
          attributes: ["\\Sent"],
          is_subscribed: true,
          total_count: 359,
          unread_count: 0,
          recent_messages: [{ ...mockMessage, folder_name: "Sent", thread_count: 3 }],
          thread_total: 205,
        },
      ],
    });

    const { queryClient, wrapper } = createWrapper();
    const { result } = renderHook(() => useFolders(), { wrapper });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));

    const cached = queryClient.getQueryData<InfiniteData<MessagesResponse>>(["messages", "Sent"]);
    expect(cached!.pages[0].total_count).toBe(205);
  });

  it("does not overwrite an existing message cache entry", async () => {
    mockApiGet.mockResolvedValue({
      folders: [
        {
          name: "INBOX",
          delimiter: "/",
          attributes: [],
          is_subscribed: true,
          total_count: 5,
          unread_count: 2,
          recent_messages: [{ ...mockMessage, subject: "Newer from folders" }],
        },
      ],
    });

    const { queryClient, wrapper } = createWrapper();

    // Pre-populate the cache as if a real messages fetch already ran.
    const existing: InfiniteData<MessagesResponse> = {
      pages: [{ messages: [{ ...mockMessage, subject: "Already cached" }], total_count: 5, page: 0, per_page: 50, syncing: false, folder_unread: 0 }],
      pageParams: [0],
    };
    queryClient.setQueryData(["messages", "INBOX"], existing);

    renderHook(() => useFolders(), { wrapper });

    await waitFor(() =>
      expect(mockApiGet).toHaveBeenCalledTimes(1),
    );

    const cached = queryClient.getQueryData<InfiniteData<MessagesResponse>>(["messages", "INBOX"]);
    expect(cached!.pages[0].messages[0].subject).toBe("Already cached");
  });

  it("keeps an invalidated message cache entry stale", async () => {
    mockApiGet.mockResolvedValue({
      folders: [
        {
          name: "INBOX",
          delimiter: "/",
          attributes: [],
          is_subscribed: true,
          total_count: 5,
          unread_count: 2,
          recent_messages: [{ ...mockMessage, subject: "Newer from folders" }],
        },
      ],
    });

    const { queryClient, wrapper } = createWrapper();
    queryClient.setDefaultOptions({ queries: { retry: false, staleTime: 60_000 } });

    // A cached list for a folder nobody is viewing, then new mail arrives
    // and the WebSocket handler invalidates it.
    const existing: InfiniteData<MessagesResponse> = {
      pages: [{ messages: [{ ...mockMessage, subject: "Already cached" }], total_count: 5, page: 0, per_page: 50, syncing: false, folder_unread: 0 }],
      pageParams: [0],
    };
    queryClient.setQueryData(["messages", "INBOX"], existing);
    await queryClient.invalidateQueries({ queryKey: ["messages", "INBOX"] });
    const updatedBefore = queryClient.getQueryState(["messages", "INBOX"])!.dataUpdatedAt;

    const { result } = renderHook(() => useFolders(), { wrapper });
    await waitFor(() => expect(result.current.isSuccess).toBe(true));

    // The folder-list refetch must not mark the old list fresh again, or
    // opening the folder shows it without refetching.
    const state = queryClient.getQueryState(["messages", "INBOX"])!;
    expect(state.isInvalidated).toBe(true);
    expect(state.dataUpdatedAt).toBe(updatedBefore);
  });

  it("skips folders with no recent messages", async () => {
    mockApiGet.mockResolvedValue({
      folders: [
        {
          name: "Sent",
          delimiter: "/",
          attributes: [],
          is_subscribed: true,
          total_count: 0,
          unread_count: 0,
          recent_messages: [],
        },
      ],
    });

    const { queryClient, wrapper } = createWrapper();
    const { result } = renderHook(() => useFolders(), { wrapper });

    await waitFor(() => expect(result.current.isSuccess).toBe(true));

    const cached = queryClient.getQueryData(["messages", "Sent"]);
    expect(cached).toBeUndefined();
  });
});

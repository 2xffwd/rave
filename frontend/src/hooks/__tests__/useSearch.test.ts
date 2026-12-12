import { renderHook, waitFor } from "@testing-library/react";
import {
  QueryClient,
  QueryClientProvider,
} from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { createElement, type ReactNode } from "react";

const { mockApiPost } = vi.hoisted(() => ({
  mockApiPost: vi.fn(),
}));

vi.mock("@/lib/api", () => ({
  apiPost: mockApiPost,
}));

import { useSearch } from "../useSearch";

function createWrapper() {
  const queryClient = new QueryClient({
    defaultOptions: {
      queries: {
        retry: false,
      },
    },
  });

  return function Wrapper({ children }: { children: ReactNode }) {
    return createElement(
      QueryClientProvider,
      { client: queryClient },
      children,
    );
  };
}

describe("useSearch", () => {
  afterEach(() => {
    mockApiPost.mockReset();
  });

  it("normalizes committed query before building params", async () => {
    mockApiPost.mockResolvedValue({ total_count: 0, results: [] });

    renderHook(() => useSearch("   from:alice    report   "), {
      wrapper: createWrapper(),
    });

    await waitFor(() => {
      expect(mockApiPost).toHaveBeenCalledTimes(1);
    });

    expect(mockApiPost).toHaveBeenCalledWith("/search", {
      q: "from:alice report",
      sort: "date_desc",
      limit: 200,
      offset: 0,
    }, {}, expect.any(AbortSignal));
  });

  it("asks the server separately once the query settles and merges its new hits", async () => {
    const hit = (folder_name: string, uid: number, date_epoch: number) => ({
      uid, folder_name, folder_id: folder_name, date_epoch, subject: `s${uid}`,
      from_address: "", from_name: "", to_addresses: "", date: "", flags: "",
      has_attachments: false, snippet: "", score: 1,
    });
    mockApiPost.mockImplementation((_path: string, body: Record<string, unknown>) =>
      Promise.resolve(
        body.server
          ? { total_count: 2, results: [hit("INBOX", 1, 100), hit("Archive", 7, 300)], query: "report" }
          : { total_count: 2, results: [hit("INBOX", 1, 100), hit("INBOX", 2, 200)], query: "report" },
      ),
    );

    const { result } = renderHook(() => useSearch("report"), { wrapper: createWrapper() });

    await waitFor(() => expect(result.current.data?.pages[0].results.length).toBe(2));
    expect(mockApiPost).toHaveBeenCalledTimes(1);
    expect(result.current.serverHitsMerged).toBe(false);

    await waitFor(() => expect(result.current.data?.pages[0].results.length).toBe(3), { timeout: 3000 });
    expect(mockApiPost).toHaveBeenLastCalledWith(
      "/search",
      expect.objectContaining({ q: "report", server: true }),
      {},
      expect.any(AbortSignal),
    );
    // Newest first, the duplicate INBOX/1 only once.
    expect(result.current.data?.pages[0].results.map((r) => r.uid)).toEqual([7, 2, 1]);
    expect(result.current.data?.pages[0].total_count).toBe(3);
    // "Select all N matching" would leave the server's hit out: not offered.
    expect(result.current.serverHitsMerged).toBe(true);
  });

  it("does not call apiPost for empty or whitespace queries", async () => {
    mockApiPost.mockResolvedValue({ total_count: 0, results: [] });

    const { rerender } = renderHook(
      ({ query }) => useSearch(query),
      {
        wrapper: createWrapper(),
        initialProps: { query: "" },
      },
    );

    rerender({ query: "     " });

    await waitFor(() => {
      expect(mockApiPost).not.toHaveBeenCalled();
    });
  });
});

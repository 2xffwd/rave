import { act, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createElement, type ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const api = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn(), put: vi.fn(), del: vi.fn() }));
vi.mock("@/lib/api", () => ({ apiGet: api.get, apiPost: api.post, apiPut: api.put, apiDelete: api.del }));

import { useFetchAccounts, useSaveFetchAccount, type FetchAccountInput } from "../useFetchAccounts";
import { useServerStatus } from "../useStatus";
import { useAuthStore } from "@/stores/useAuthStore";

function wrapper() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return function Wrapper({ children }: { children: ReactNode }) {
    return createElement(QueryClientProvider, { client }, children);
  };
}

// "Fetched today" counts from the browser's midnight: each request that
// answers with it names the browser's zone.
describe("fetched today in the browser's time zone", () => {
  beforeEach(() => {
    vi.restoreAllMocks();
    api.get.mockReset().mockResolvedValue({});
    api.put.mockReset().mockResolvedValue({});
    vi.spyOn(Intl.DateTimeFormat.prototype, "resolvedOptions").mockReturnValue({
      timeZone: "America/New_York",
    } as Intl.ResolvedDateTimeFormatOptions);
    useAuthStore.setState({ activeAccountId: "acc" });
  });

  it("Status", async () => {
    renderHook(() => useServerStatus(), { wrapper: wrapper() });
    await waitFor(() => expect(api.get).toHaveBeenCalledWith("/status?time_zone=America%2FNew_York"));
  });

  it("the accounts list", async () => {
    renderHook(() => useFetchAccounts(), { wrapper: wrapper() });
    await waitFor(() => expect(api.get).toHaveBeenCalledWith("/fetch-accounts?time_zone=America%2FNew_York"));
  });

  it("an account's update, which answers with its count", async () => {
    const { result } = renderHook(() => useSaveFetchAccount(), { wrapper: wrapper() });
    const input = { host: "imap.example.com", port: 993, username: "a@example.com" } as FetchAccountInput;
    await act(() => result.current.mutateAsync({ id: 4, input }));
    expect(api.put).toHaveBeenCalledWith("/fetch-accounts/4?time_zone=America%2FNew_York", expect.anything());
  });

  it("no zone: the server's fallback", async () => {
    vi.spyOn(Intl.DateTimeFormat.prototype, "resolvedOptions").mockReturnValue({ timeZone: "" } as Intl.ResolvedDateTimeFormatOptions);
    renderHook(() => useFetchAccounts(), { wrapper: wrapper() });
    await waitFor(() => expect(api.get).toHaveBeenCalledWith("/fetch-accounts"));
  });
});

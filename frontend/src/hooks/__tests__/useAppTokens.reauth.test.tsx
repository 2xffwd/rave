import { act, renderHook, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { ApiRequestError } from "@/lib/apiErrors";

const apiPost = vi.fn();
vi.mock("@/lib/api", () => ({
  apiPost: (path: string, body: unknown) => apiPost(path, body),
  apiGet: vi.fn(),
  apiPatch: vi.fn(),
  apiDelete: vi.fn(),
}));

import { useCreateMcpToken, useCreateWebdavPassword } from "../useAppTokens";
import { useAgentsReauthStore, useSecurityReauthStore } from "../useReauth";

const reauthRequired = () => new ApiRequestError({ code: "REAUTH_REQUIRED", message: "again", status: 401 });
const wrapper = ({ children }: { children: ReactNode }) => (
  <QueryClientProvider client={new QueryClient({ defaultOptions: { mutations: { retry: false } } })}>{children}</QueryClientProvider>
);

beforeEach(() => apiPost.mockReset());

describe("creating tokens that can change files", () => {
  it("a WebDAV app password asks through Settings → Security's reauth and is sent again", async () => {
    apiPost.mockRejectedValueOnce(reauthRequired()).mockResolvedValueOnce({ id: "a", token: "t" });
    const { result } = renderHook(() => useCreateWebdavPassword(), { wrapper });
    act(() => result.current.mutate("Phone"));
    await waitFor(() => expect(useSecurityReauthStore.getState().pending).not.toBeNull());
    act(() => useSecurityReauthStore.getState().finish(true));
    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(apiPost).toHaveBeenCalledTimes(2);
    expect(apiPost).toHaveBeenLastCalledWith("/tokens", { name: "Phone", scope: "files:webdav" });
  });

  it("an agent token asks through the agents' reauth", async () => {
    apiPost.mockRejectedValueOnce(reauthRequired()).mockResolvedValueOnce({ id: "b", token: "t" });
    const { result } = renderHook(() => useCreateMcpToken(), { wrapper });
    act(() => result.current.mutate({ name: "Bot", scopes: ["files.write"] }));
    await waitFor(() => expect(useAgentsReauthStore.getState().pending).not.toBeNull());
    act(() => useAgentsReauthStore.getState().finish(true));
    await waitFor(() => expect(result.current.isSuccess).toBe(true));
    expect(apiPost).toHaveBeenCalledTimes(2);
  });
});

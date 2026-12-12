import { describe, it, expect, vi, beforeEach } from "vitest";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { toast } from "sonner";
import type { TagJob } from "@/types/generated/TagJob";
import { applyJobProgress } from "@/hooks/useTagJobs";
import { BulkJobProgress } from "../BulkJobProgress";

vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn() }) }));

const api = vi.hoisted(() => ({
  jobs: [] as unknown[],
  post: vi.fn(async (path: string): Promise<unknown> => (path.endsWith("/undo") ? { job_id: "job-2", total: 3 } : {})),
  del: vi.fn(async (path: string): Promise<unknown> => ({ path })),
}));
vi.mock("@/lib/api", async (orig) => ({
  ...(await orig<typeof import("@/lib/api")>()),
  apiGet: async () => ({ jobs: api.jobs }),
  apiPost: (path: string) => api.post(path),
  apiDelete: (path: string) => api.del(path),
}));

function job(over: Partial<TagJob>): TagJob {
  return {
    id: "job-1",
    kind: "bulk:archive",
    state: "running",
    title: "Archive",
    total: 5000,
    done: 1500,
    failed: 0,
    current: "INBOX",
    error: null,
    failures: [],
    cancel_requested: false,
    created_at: "2026-01-01T00:00:00Z",
    finished_at: null,
    undoable: false,
    ...over,
  };
}

beforeEach(() => {
  vi.mocked(toast).mockClear();
  api.post.mockClear();
  api.del.mockClear();
});

describe("BulkJobProgress", () => {
  it("shows a running bulk job with Stop, then its end with Undo for a move", async () => {
    api.jobs = [job({})];
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <BulkJobProgress />
      </QueryClientProvider>,
    );
    expect(await screen.findByText("Archive")).toBeTruthy();
    expect(screen.getByText("1,500 of 5,000 messages")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/tag-jobs/job-1/cancel"));

    // The end comes over the WebSocket.
    const ended = job({ state: "done", done: 5000, undoable: true, finished_at: "2026-01-01T00:01:00Z" });
    api.jobs = [ended];
    act(() => applyJobProgress(client, ended));
    await waitFor(() => expect(screen.queryByTestId("bulk-job")).toBeNull());
    await waitFor(() => expect(toast).toHaveBeenCalledTimes(1));
    const [message, options] = vi.mocked(toast).mock.calls[0] as unknown as [string, { action: { label: string; onClick: () => void } }];
    expect(message).toBe("Archive: 5,000 of 5,000 done");
    expect(options.action.label).toBe("Undo");
    act(() => options.action.onClick());
    await waitFor(() => expect(api.post).toHaveBeenCalledWith("/tag-jobs/job-1/undo"));
    expect(api.del).not.toHaveBeenCalled();
  });

  it("leaves other jobs to Settings → Tags, and a job without undo is dismissed once announced", async () => {
    api.jobs = [job({ kind: "merge", title: "A → B" }), job({ id: "job-3", kind: "bulk:read", title: "" })];
    const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
    render(
      <QueryClientProvider client={client}>
        <BulkJobProgress />
      </QueryClientProvider>,
    );
    expect(await screen.findByText("Mark as read")).toBeTruthy();
    expect(screen.getAllByTestId("bulk-job")).toHaveLength(1);
    const ended = job({ id: "job-3", kind: "bulk:read", title: "", state: "cancelled", done: 2000 });
    api.jobs = [ended];
    act(() => applyJobProgress(client, ended));
    await waitFor(() => expect(toast).toHaveBeenCalled());
    expect(vi.mocked(toast).mock.calls[0][0]).toBe("Mark as read: stopped after 2,000 of 5,000");
    await waitFor(() => expect(api.del).toHaveBeenCalledWith("/tag-jobs/job-3"));
  });
});

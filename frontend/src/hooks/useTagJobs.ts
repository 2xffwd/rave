"use client";

import { useQuery, useMutation, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { apiDelete, apiGet, apiPost } from "@/lib/api";
import { resolveFolderId } from "@/lib/folders";
import { refreshSearchResults } from "@/lib/searchCache";
import type { TagJob } from "@/types/generated/TagJob";
import type { TagJobsResponse } from "@/types/generated/TagJobsResponse";
import type { JobStarted } from "@/types/generated/JobStarted";
import type { ArchivePreview } from "@/types/generated/ArchivePreview";

export type { TagJob, ArchivePreview, JobStarted };

/** How often the jobs are asked for while one runs. */
const POLL_MS = 2000;

/** What a finished job changed: tags, folders and the lists in them. */
export function refreshAfterJob(queryClient: QueryClient): void {
  void queryClient.invalidateQueries({ queryKey: ["tags"] });
  void queryClient.invalidateQueries({ queryKey: ["folders"] });
  void queryClient.invalidateQueries({ queryKey: ["messages"] });
  void queryClient.invalidateQueries({ queryKey: ["message-tags"] });
  void queryClient.invalidateQueries({ queryKey: ["tag-messages"] });
  refreshSearchResults(queryClient);
  void queryClient.invalidateQueries({ queryKey: ["bulk-count"] });
}

/**
 * Tag jobs (merge, archive a folder as tags, restore a tag as a folder) and
 * the bulk actions of "Select all N matching": running ones and those that
 * ended this week. Their progress comes over the WebSocket (`JobProgress`,
 * applyJobProgress); they are also polled while one runs, for a page without
 * live updates. When one ends, tags, folders and lists are loaded again.
 */
export function useTagJobs(enabled = true) {
  const queryClient = useQueryClient();
  return useQuery({
    queryKey: ["tag-jobs"],
    queryFn: async () => {
      const before = queryClient.getQueryData<TagJobsResponse>(["tag-jobs"]);
      const res = await apiGet<TagJobsResponse>("/tag-jobs");
      const wasRunning = new Set(before?.jobs.filter((j) => j.state === "running").map((j) => j.id));
      const ended = res.jobs.some((j) => wasRunning.has(j.id) && j.state !== "running");
      if (ended) {
        refreshAfterJob(queryClient);
      } else if (res.jobs.some((j) => j.state === "running" && j.current !== before?.jobs.find((b) => b.id === j.id)?.current)) {
        // On to the next folder: the folder counts and tag counts moved.
        void queryClient.invalidateQueries({ queryKey: ["folders"] });
        void queryClient.invalidateQueries({ queryKey: ["tags"] });
      }
      return res;
    },
    enabled,
    refetchInterval: (q) => (q.state.data?.jobs.some((j) => j.state === "running") ? POLL_MS : false),
  });
}

/**
 * A job pushed over the WebSocket (`JobProgress`): put it into the list, and
 * load what it changed once it has ended.
 */
export function applyJobProgress(queryClient: QueryClient, job: TagJob): void {
  const before = queryClient.getQueryData<TagJobsResponse>(["tag-jobs"])?.jobs.find((j) => j.id === job.id);
  queryClient.setQueryData<TagJobsResponse>(["tag-jobs"], (old) => {
    const jobs = old?.jobs ?? [];
    const i = jobs.findIndex((j) => j.id === job.id);
    return { jobs: i === -1 ? [job, ...jobs] : jobs.map((j, k) => (k === i ? job : j)) };
  });
  if (job.state !== "running" && before?.state !== job.state) refreshAfterJob(queryClient);
}

/** The job running now, if any. */
export function runningJob(jobs: TagJob[] | undefined): TagJob | undefined {
  return jobs?.find((j) => j.state === "running");
}

function useJobAction<V>(fn: (v: V) => Promise<unknown>) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: fn,
    onSettled: () => queryClient.invalidateQueries({ queryKey: ["tag-jobs"] }),
  });
}

export function useCancelTagJob() {
  return useJobAction((id: string) => apiPost(`/tag-jobs/${id}/cancel`, {}));
}

export function useResumeTagJob() {
  return useJobAction((id: string) => apiPost(`/tag-jobs/${id}/resume`, {}));
}

export function useDismissTagJob() {
  return useJobAction((id: string) => apiDelete(`/tag-jobs/${id}`));
}

/** Merge a tag into another (its messages get the other one; it is deleted). */
export function useMergeTag() {
  return useJobAction(({ id, into }: { id: string; into: string }) => apiPost<JobStarted>(`/tags/${id}/merge`, { into }));
}

/** Move the archived messages with this tag back into a folder of its name. */
export function useRestoreTag() {
  return useJobAction((id: string) => apiPost<JobStarted>(`/tags/${id}/restore`, {}));
}

/** What archiving `folder` as tags would cover. */
export function useArchivePreview(folder: string | null) {
  const queryClient = useQueryClient();
  return useQuery({
    queryKey: ["archive-as-tags", folder],
    queryFn: () =>
      apiGet<ArchivePreview>(`/folders/${encodeURIComponent(resolveFolderId(queryClient, folder!))}/archive-as-tags`),
    enabled: !!folder,
    staleTime: 0,
    gcTime: 0,
  });
}

export interface ArchiveRequest {
  /** The archived folder's id (from the folder list). */
  folderId: string;
  entries: { folderId: string; tags: string[] }[];
  hideNewTags: boolean;
  rewriteFilters: boolean;
  createArchive: boolean;
}

export function useStartArchive() {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (r: ArchiveRequest) =>
      apiPost<JobStarted>(`/folders/${encodeURIComponent(r.folderId)}/archive-as-tags`, {
        entries: r.entries.map((e) => ({ folder: e.folderId, tags: e.tags })),
        hide_new_tags: r.hideNewTags,
        rewrite_filters: r.rewriteFilters,
        create_archive: r.createArchive,
      }),
    onSuccess: () => {
      void queryClient.invalidateQueries({ queryKey: ["tag-jobs"] });
      void queryClient.invalidateQueries({ queryKey: ["tags"] });
      void queryClient.invalidateQueries({ queryKey: ["filters"] });
    },
  });
}

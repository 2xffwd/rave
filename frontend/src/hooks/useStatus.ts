"use client";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { apiGet, apiPost } from "@/lib/api";
import { timeZoneQuery } from "@/lib/timeZoneQuery";
import { useAuthStore } from "@/stores/useAuthStore";
import type { FilesUsage } from "@/types/files";

/** GET /api/status (backend routes/status.rs). Times are Unix seconds. */
export interface ServerStatus {
  version: string;
  sync: {
    idle: "connected" | "connecting" | "error" | "off";
    idle_since: number | null;
    idle_error: string | null;
    worker_running: boolean;
    last_sync: number | null;
    last_error: string | null;
    last_error_at: number | null;
  };
  background: {
    enabled: boolean;
    remembered: boolean;
    watching: boolean;
    last_client: number | null;
  };
  push: {
    available: boolean;
    devices: number;
    last_sent: number | null;
  };
  storage: {
    database_bytes: number;
    search_index_bytes: number;
    messages_cached: number;
    bodies_cached: number;
    indexed: number;
    rebuild_progress: number | null;
    /** Message bodies kept on the server (backend body_cache.rs). */
    body_cache?: BodyCacheStatus;
  };
  /** Files (FILES_ENABLED): what the user's files take and their quota; null when Files are off. */
  files?: FilesUsage | null;
  /** Other accounts mail is fetched from; null when the server has the feature off. */
  other_accounts?: {
    id: number;
    name: string;
    enabled: boolean;
    last_ok_at: number | null;
    last_error: string | null;
    last_error_code: string | null;
    last_error_at: number | null;
    fetched_today: number;
    not_delivered: number;
    last_not_delivered: string | null;
  }[] | null;
  /** Attachment text (Rave's own readers, built-in OCR, optional Tika) and whether search still asks the mail server. */
  search?: {
    /** The optional Tika server: "off" (not set up, nothing missing), "connected" or "unreachable". */
    tika: "off" | "connected" | "unreachable";
    /** Rave reads PDF, Office, OpenDocument, RTF and text attachments itself. */
    builtin_text?: boolean;
    /** null when nothing reads attachments. */
    attachments: {
      messages: number;
      done: number;
      failed: number;
      retrying: number;
      attachments: number;
    } | null;
    /** Files: the user's files and those whose text is still to be read for search; null without Files or before the first file. */
    files_text?: { files: number; pending: number; with_text: number } | null;
    /** Scanned pages and images are read (built-in OCR, or TIKA_OCR). */
    ocr?: boolean;
    /** By Rave itself (built-in OCR), not Tika. */
    builtin_ocr?: boolean;
    /** The built-in OCR's languages (Tesseract codes, "eng+swe"). */
    ocr_langs?: string | null;
    /** After the Tika setup changed: the look for attachments to read again, while it runs. */
    recheck?: { checked: number; requeued: number } | null;
    server_search: "auto" | "always" | "off";
    index_complete: boolean;
  };
  /**
   * The server's hourly copy of this login's mailbox from the server it is
   * handed on to (rave-admin mail-backup); null when there is none for it.
   */
  mail_backup?: MailBackupStatus | null;
  /**
   * Sign in with Google / Microsoft as set up on the server (backend
   * fetch/oauth.rs sign_in_setup); only for administrators, else null.
   */
  sign_in?: SignInSetup[] | null;
}

export interface SignInSetup {
  provider: "google" | "microsoft";
  /** off: none of its variables set; incomplete: some missing or a bad redirect URI. */
  state: "offered" | "off" | "incomplete";
  /** Names of the variables not set (only when some others are). */
  missing: string[];
  redirect_var: string;
  redirect_problem: "not_https" | "no_host" | null;
}

export interface MailBackupStatus {
  enabled: boolean;
  /** The last copy that worked (Unix seconds) and the messages in it. */
  last_ok_at: number | null;
  messages: number | null;
  /** A failure since that copy. */
  last_error: string | null;
  last_error_at: number | null;
}

export interface BodyCacheStatus {
  /** Bodies of mail at most this many days old stay cached; null: every body. */
  recent_days: number | null;
  /** Bodies of mail opened in the last this many days stay cached. */
  open_days: number;
  bodies_bytes: number;
  /** Free space inside the database file that reclaiming gives back. */
  reclaimable_bytes: number;
  auto_vacuum: "none" | "full" | "incremental";
  /** Bodies the search index still waits for (fetched by the deep indexer). */
  to_index: number;
  /** Free disk space the one-time rewrite needs while it runs (0 when not needed). */
  reclaim_needs_bytes: number;
  reclaim: {
    running: boolean;
    finished_at: number | null;
    freed_bytes: number | null;
    error: string | null;
  } | null;
}

export function useServerStatus() {
  const account = useAuthStore((s) => s.activeAccountId);
  return useQuery({
    queryKey: ["server-status", account],
    // The browser's zone: "fetched today" counts from local midnight.
    queryFn: () => apiGet<ServerStatus>(`/status${timeZoneQuery()}`),
    enabled: !!account,
    // Faster while the search index is being rebuilt.
    refetchInterval: (q) =>
      q.state.data?.storage.rebuild_progress != null || q.state.data?.storage.body_cache?.reclaim?.running ? 2000 : 30_000,
  });
}

export function useReclaimSpace() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: () => apiPost<{ status: string; reclaimable_bytes: number }>("/status/reclaim", {}),
    onSettled: () => qc.invalidateQueries({ queryKey: ["server-status"] }),
  });
}

export function useRebuildSearchIndex() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: () => apiPost<{ status: string }>("/search/rebuild", {}),
    onSettled: () => qc.invalidateQueries({ queryKey: ["server-status"] }),
  });
}

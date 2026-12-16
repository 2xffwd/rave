"use client";

import { useCallback } from "react";
import { toast } from "sonner";
import { apiPost, downloadViaLink } from "@/lib/api";
import { useTranslations } from "@/lib/i18n";

/** A message by its folder id (as the API gives it) and UID. */
export interface MboxMessageRef {
  folder: string;
  uid: number;
}

/**
 * What `POST /api/export/mbox` exports (`kind` says which; folders are the
 * API's folder ids). `matching` is a whole folder list or search, as
 * "Select all N matching" has it.
 */
export type MboxSelection =
  | { kind: "thread"; folder: string; uid: number }
  | { kind: "messages"; messages: MboxMessageRef[] }
  /** Conversation rows: each row's whole conversation, across folders (as "thread"). */
  | { kind: "threads"; messages: MboxMessageRef[] }
  | { kind: "folder"; folder: string }
  /** "Select all N matching": a folder's list (its id and list query) or a search. */
  | { kind: "matching"; set: { folder: string; list: string } | { query: string } };

/** The server's one-time ticket for the download. */
export interface MboxTicket {
  token: string;
  fileName: string;
  count: number;
}

/** The download link of a prepared export. */
export function mboxDownloadPath(token: string): string {
  return `/export/mbox/${encodeURIComponent(token)}`;
}

/**
 * Export messages as one `.mbox` file: the server prepares the export and
 * returns a one-time ticket, then the browser follows a plain link, so the
 * file goes to disk as it is made (and the browser's download can be
 * cancelled). The public demo refuses it; the error says so.
 */
export function useExportMbox(): (selection: MboxSelection) => Promise<void> {
  const t = useTranslations("mboxExport");
  return useCallback(
    async (selection: MboxSelection) => {
      try {
        const ticket = await apiPost<MboxTicket>("/export/mbox", selection as unknown as Record<string, unknown>);
        downloadViaLink(mboxDownloadPath(ticket.token), ticket.fileName);
        toast.info(t("started", { count: ticket.count, file: ticket.fileName }));
      } catch (e) {
        toast.error(t("failed", { error: e instanceof Error ? e.message : String(e) }));
      }
    },
    [t],
  );
}

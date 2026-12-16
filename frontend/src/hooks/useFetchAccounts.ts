"use client";

import { isNativeApp } from "@/lib/nativeBridge";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { apiDelete, apiGet, apiPost, apiPut } from "@/lib/api";
import { timeZoneQuery } from "@/lib/timeZoneQuery";
import { useAuthStore } from "@/stores/useAuthStore";

/** An other account as the server shows it (backend routes/fetch_accounts.rs); never its password. */
export interface FetchAccount {
  id: number;
  name: string;
  host: string;
  port: number;
  security: FetchSecurity;
  username: string;
  /** "password", or "google" / "microsoft" for accounts signed in with OAuth. */
  auth: string;
  fetch_spam: boolean;
  enabled: boolean;
  apply_filters: boolean;
  cleanup_days: number | null;
  backfill_pending: boolean;
  last_ok_at: number | null;
  last_error: string | null;
  last_error_code: string | null;
  last_error_at: number | null;
  last_cleanup_at: number | null;
  last_cleanup_moved: number | null;
  fetched_today: number;
  /** Local folder fetched mail goes into (IMAP name); null: the Inbox. */
  deliver_folder?: string | null;
  /** Delete at the source too: what is deleted here goes to the source's trash on the next run. */
  mirror_deletes?: MirrorLevel;
  /** Why deletions are not passed on at the source (they wait): no trash folder there, the picked one gone, or no safe move. */
  mirror_blocked?: MoveBlocked | null;
  /** The folder at the source (IMAP name) picked as its trash, for a server that marks none; null: none picked. */
  trash_folder?: string | null;
  /** Its dot's colour on message rows where the inbox mixes accounts (lib/accountColours.ts): "auto", "none" or a colour. */
  colour?: string;
  /** Left at the source, not delivered here (refused here, or too large), and the latest reason. */
  not_delivered: number;
  last_not_delivered: string | null;
  /** "Import the whole account": its progress; null/absent when never asked for. */
  import?: ImportJob | null;
  /** Imported mail being (or last) removed at the source; absent when never. */
  source_cleanup?: SourceCleanupBatch | null;
  /** The signed-in mailbox itself (the server hands this login on to the account): receiving stays off. */
  own_mailbox?: boolean;
}

/** What an import has done so far (backend db/fetch_import.rs `Counts`). */
export interface ImportCounts {
  processed: number;
  imported: number;
  already_here: number;
  deleted_here: number;
  drafts: number;
  /** Folders import: marked deleted at the source, not imported. */
  deleted_at_source?: number;
  too_large: number;
  failed: number;
  bytes: number;
}

/** A source folder a folders import left out (backend db/fetch_import.rs `LeftOut`). */
export interface ImportLeftOut {
  display: string;
  /** "here": the folder here could not be made or opened; "source": the account's server refused to open it. */
  reason: "here" | "source";
  detail: string | null;
}

/** An account's import (backend fetch/import.rs `ImportView`). */
export interface ImportJob {
  state: "offered" | "running" | "stopped" | "done" | "error";
  started_at: number | null;
  finished_at: number | null;
  total_estimate: number | null;
  bytes_estimate: number | null;
  /** Tags could be stored here; else labels are only in the X-Gmail-Labels header (Gmail), or keywords are left out (folders). */
  tags_ok: boolean | null;
  wait_until: number | null;
  wait_reason: "budget" | "lockout" | "throttled" | "backoff" | "login" | "sign_in" | "indexing" | null;
  /** null: Gmail's import (All Mail); "folders": the chosen folders of any IMAP server. */
  kind?: "folders" | null;
  last_error: string | null;
  last_error_code: string | null;
  counts: ImportCounts;
  /** The latest reasons messages failed. */
  failures: string[];
  /** Folders import: source folders left out so far; the import is not complete while there are any (also once done). */
  left_out?: ImportLeftOut[];
  /** Downloaded from the account in the last 24 hours, and the daily budget. */
  bytes_today: number;
  daily_bytes: number;
}

/** A folder of the account as the import plans it (backend fetch/import_plan.rs `PlanFolder`). */
export interface ImportPlanFolder {
  /** As the server lists it: sent back to say whether it is chosen. */
  name: string;
  /** Decoded, its levels joined by "/". */
  display: string;
  role: "inbox" | "sent" | "archive" | "drafts" | "junk" | "trash" | "other";
  /** The folder here (raw name); null for Drafts (not imported). */
  target: string | null;
  target_display: string | null;
  messages: number | null;
  chosen: boolean;
  /** The folder here is made by the import. */
  new_here: boolean;
}

/** What importing the whole account would take (backend `Estimate`). */
export interface ImportEstimate {
  /** "gmail": All Mail; "folders": any other IMAP server, folder by folder. */
  kind?: "gmail" | "folders";
  /** All Mail's (localised) name; empty for folders. */
  folder: string;
  messages: number;
  bytes: number;
  /** What Gmail says the account uses (Drive and Photos included). */
  storage_used: number | null;
  days: number;
  daily_bytes: number;
  /** Free space in the mailbox here, when it has a quota. */
  local_free: number | null;
  disk_warning: boolean;
  /** Folders: the account's folders, where each goes here and whether it is chosen. */
  folders?: ImportPlanFolder[];
  /** Folders: the average message size, to estimate other choices. */
  average_bytes?: number;
  /** Folders: where the source's own folders go here. */
  prefix?: string | null;
}

/** What starting an import may say: the folders chosen (any IMAP server but Gmail). */
export interface ImportStartArgs {
  id: number;
  folders?: { name: string; chosen: boolean }[];
  prefix?: string;
}

export type FetchSecurity = "tls" | "starttls" | "plain";

export interface FetchAccountsResponse {
  accounts: FetchAccount[];
  /** Fetched mail is delivered over LMTP, so the server's filters run. */
  lmtp: boolean;
  /** Unencrypted IMAP is allowed (test servers). */
  allow_plain: boolean;
  /** OAuth sign-in offered for these providers. */
  oauth?: string[];
}

/**
 * Delete at the source too: "off"; "deleted" for mail deleted for good here
 * (Delete forever, the Trash emptied); "trash" also for mail moved to the Trash here.
 */
export type MirrorLevel = "off" | "deleted" | "trash";

/**
 * Why nothing is moved at the source: "no_trash" (no folder marked as its
 * trash and none picked; mail there is never deleted outright),
 * "trash_missing" (the folder picked as its trash is gone there) or
 * "no_move" (the server offers neither MOVE nor UIDPLUS, so a move could
 * delete other messages).
 */
export type MoveBlocked = "no_trash" | "trash_missing" | "no_move";

/** Whether nothing is moved for want of a trash folder (one can be picked). */
export function needsTrash(blocked: MoveBlocked | null | undefined): boolean {
  return blocked === "no_trash" || blocked === "trash_missing";
}

/** What the settings form sends. A missing password keeps the stored one. */
export interface FetchAccountInput {
  name: string;
  host: string;
  port: number;
  security: FetchSecurity;
  username: string;
  password?: string;
  fetch_spam: boolean;
  enabled: boolean;
  apply_filters: boolean;
  cleanup_days: number | null;
  backfill_days: number | null;
  /** Local folder for fetched mail (IMAP name); null or "": the Inbox. */
  deliver_folder?: string | null;
  /** Delete at the source too; left out, the saved level stays (off for a new account). */
  mirror_deletes?: MirrorLevel;
  /** New accounts: also send through the account as its address. */
  send?: boolean;
  /** New accounts: the sender name of the account's identity. */
  sender_name?: string;
  /** New accounts: "The whole account" was chosen (the card then offers the import with its estimate). */
  import_whole?: boolean;
}

/** A created account; `send_error` when sending could not be turned on. */
export type CreatedFetchAccount = FetchAccount & { send_error?: { code: string; message: string; detail?: string | null } | null };

export interface FetchTestResult {
  ok: boolean;
  folders: number;
  spam_folder: string | null;
  trash_folder: string | null;
  all_mail: boolean;
}

export interface AutoconfigResult {
  server: { source: "ispdb" | "autoconfig" | "srv" | "provider"; host: string; port: number; security: FetchSecurity; username: string } | null;
  /** The outgoing server, for an identity sending through the account. */
  smtp?: { source: string; host: string; port: number; security: FetchSecurity; username: string } | null;
  provider: "google" | "microsoft" | "icloud" | "yahoo" | null;
  hint: "app_password" | "oauth" | null;
}

export interface FetchReport {
  fetched: number;
  skipped: number;
  rejected: number;
  too_large: number;
}

export interface CleanupPlan {
  trash: string | null;
  /** Nothing is cleaned up, and why. */
  blocked?: MoveBlocked | null;
  folders: string[];
  /** Fetched by Rave and still here. */
  by_ledger: number;
  /** Fetched by Rave and deleted here on purpose. */
  by_deleted?: number;
  by_local: number;
  kept: number;
  /** Of the kept: fetched but never delivered here. */
  not_delivered: number;
  /** Of the kept: delivered, but gone here without being deleted on purpose. */
  missing_here?: number;
  /** Of the kept: brought by an import (never cleaned up). */
  imported?: number;
  kept_examples: {
    folder: string;
    date: string;
    from: string;
    subject: string;
    reason: "not_here" | "not_delivered" | "different" | "missing_here" | "deleted_elsewhere" | "imported";
    detail: string | null;
  }[];
  capped: boolean;
  moved: number;
  /** Deletions here that go at the source on the next run; absent when that is off. */
  mirror?: MirrorPlan;
}

/** What "delete at the source too" would do (or did). */
export interface MirrorPlan {
  level: MirrorLevel;
  trash: string | null;
  /** Nothing is passed on (the deletions wait), and why. */
  blocked?: MoveBlocked | null;
  /** To go: deleted for good here. */
  deleted: number;
  /** To go: in the Trash here. */
  trashed: number;
  /** Already gone at the source. */
  gone: number;
  /** Another message with that Message-ID at the source: left there. */
  different: number;
  /** Several messages at the source match the one deleted here: all left there. */
  ambiguous?: number;
  /** A copy is still here after all: left for now. */
  still_here: number;
  items: { folder: string; date: string; from: string; subject: string; reason: "deleted" | "trash" }[];
  capped: boolean;
  moved: number;
}

const KEY = "fetch-accounts";

/**
 * The connected accounts. Settings polls them for their status; elsewhere
 * (`poll: false`) they are only read, and `enabled: false` skips the request
 * on a server without the feature.
 */
export function useFetchAccounts({ enabled = true, poll = true }: { enabled?: boolean; poll?: boolean } = {}) {
  const account = useAuthStore((s) => s.activeAccountId);
  return useQuery({
    queryKey: [KEY, account],
    // The browser's zone: "fetched today" counts from local midnight.
    queryFn: () => apiGet<FetchAccountsResponse>(`/fetch-accounts${timeZoneQuery()}`),
    enabled: !!account && enabled,
    refetchInterval: poll ? 60_000 : false,
    staleTime: poll ? 0 : 5 * 60_000,
  });
}

function useInvalidate() {
  const qc = useQueryClient();
  return () => {
    void qc.invalidateQueries({ queryKey: [KEY] });
    void qc.invalidateQueries({ queryKey: ["server-status"] });
    // An account's identity and calendar link change with it.
    void qc.invalidateQueries({ queryKey: ["identities"] });
    void qc.invalidateQueries({ queryKey: ["google-calendars"] });
  };
}

export function useAutoconfig() {
  return useMutation({
    mutationFn: (email: string) => apiGet<AutoconfigResult>(`/fetch-accounts/autoconfig?email=${encodeURIComponent(email)}`),
  });
}

export function useTestFetchAccount() {
  return useMutation({
    mutationFn: (input: FetchAccountInput & { id?: number }) =>
      apiPost<FetchTestResult>("/fetch-accounts/test", input as unknown as Record<string, unknown>),
  });
}

export function useSaveFetchAccount() {
  const invalidate = useInvalidate();
  return useMutation({
    mutationFn: ({ id, input }: { id?: number; input: FetchAccountInput }) =>
      id === undefined
        ? apiPost<CreatedFetchAccount>("/fetch-accounts", input as unknown as Record<string, unknown>)
        : apiPut<CreatedFetchAccount>(`/fetch-accounts/${id}${timeZoneQuery()}`, input as unknown as Record<string, unknown>),
    onSuccess: invalidate,
  });
}

/** What removing an account does with its identity and its calendar connection. */
export interface RemoveOptions {
  identity: "keep" | "delete";
  calendar: "keep" | "disconnect";
  /** Google tasks of a disconnected calendar connection: kept in Rave as local lists (default) or removed from Rave. */
  tasks?: "keep" | "remove";
  /** Google contacts of a disconnected calendar connection: kept in Rave as its own (default) or removed from Rave. */
  contacts?: "keep" | "remove";
}

export function useDeleteFetchAccount() {
  const invalidate = useInvalidate();
  return useMutation({
    mutationFn: ({ id, identity = "keep", calendar = "keep", tasks = "keep", contacts = "keep" }: { id: number } & Partial<RemoveOptions>) =>
      apiDelete<{ deleted: boolean; unrouted?: string[] }>(
        `/fetch-accounts/${id}?identity=${identity}&calendar=${calendar}${tasks === "remove" ? "&tasks=remove" : ""}${contacts === "remove" ? "&contacts=remove" : ""}`,
      ),
    onSuccess: invalidate,
  });
}

/**
 * What the account Send switch changed (backend `SendOutcome`): on, the
 * addresses that now send through the account and those left alone because
 * they have a route of their own; off, those that lost their route.
 */
export interface SendResult {
  send: boolean;
  updated?: string[];
  skipped?: { email: string; via: string }[];
  unrouted?: string[];
}

/** Send as the account's address through its own server (tried first), or stop. */
export function useSetSend() {
  const invalidate = useInvalidate();
  return useMutation({
    mutationFn: ({ id, enabled, host, port, security }: { id: number; enabled: boolean; host?: string; port?: number; security?: string }) =>
      apiPut<SendResult>(`/fetch-accounts/${id}/send`, { enabled, host, port, security }),
    onSuccess: invalidate,
  });
}

export function useFetchNow() {
  const invalidate = useInvalidate();
  return useMutation({
    mutationFn: (id: number) => apiPost<FetchReport>(`/fetch-accounts/${id}/fetch`, {}),
    onSettled: invalidate,
  });
}

export interface OAuthOptions {
  name: string;
  fetch_spam: boolean;
  apply_filters: boolean;
  cleanup_days: number | null;
  backfill_days: number | null;
  /** Fetch mail (off: only send through the account). */
  receive?: boolean;
  deliver_folder?: string | null;
  send?: boolean;
  sender_name?: string;
  /** Google: the calendar too, with the same sign-in. */
  calendar?: boolean;
  /** The address to sign in as. */
  login_hint?: string;
  /** "The whole account" was chosen. */
  import_whole?: boolean;
}

/** Start "Sign in with Google / Microsoft": the browser goes to the provider and comes back to Settings. */
export function useOAuthStart() {
  return useMutation({
    mutationFn: ({ provider, options }: { provider: string; options: OAuthOptions }) =>
            // In the Android app the provider opens in a Custom Tab, which hands the
      // callback back to the app (`app=1`, see backend routes/oauth_bounce.rs).
      apiPost<{ url: string }>(
        `/fetch-accounts/oauth/${provider}/start${isNativeApp() ? "?app=1" : ""}`,
        options as unknown as Record<string, unknown>,
      ),
    onSuccess: ({ url }) => {
      window.location.href = url;
    },
  });
}

export function useCleanup() {
  const invalidate = useInvalidate();
  return useMutation({
    mutationFn: ({ id, days, execute, mirrorOnly }: { id: number; days: number; execute: boolean; mirrorOnly?: boolean }) =>
      apiPost<CleanupPlan>(`/fetch-accounts/${id}/cleanup`, mirrorOnly ? { days, execute, mirror_only: true } : { days, execute }),
    onSettled: invalidate,
  });
}

/** The folders at the source that may be picked as its trash (backend fetch/cleanup.rs `TrashChoices`). */
export interface TrashChoices {
  /** The folder the server marks as its trash: that one is used, nothing to pick. */
  marked: string | null;
  picked: string | null;
  /** The picked folder is still at the source. */
  picked_present: boolean;
  /** IMAP names; `likely`: the name says it holds deleted mail (listed first). */
  folders: { name: string; likely: boolean }[];
}

const TRASH_KEY = "fetch-trash-folders";

/** List the folders at the source (a connection to it) while the picker is open. */
export function useTrashChoices(id: number, enabled: boolean) {
  return useQuery({
    queryKey: [TRASH_KEY, id],
    queryFn: () => apiGet<TrashChoices>(`/fetch-accounts/${id}/trash-folders`),
    enabled,
    staleTime: 0,
  });
}

/** Pick the folder at the source mail is moved to as its trash; null forgets the pick. */
export function usePickTrashFolder() {
  const invalidate = useInvalidate();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ id, folder }: { id: number; folder: string | null }) =>
      apiPut<{ trash_folder: string | null }>(`/fetch-accounts/${id}/trash-folder`, { folder }),
    onSettled: (_data, _error, { id }) => {
      invalidate();
      void qc.invalidateQueries({ queryKey: [TRASH_KEY, id] });
    },
  });
}

/** Sets the colour of an account's dot ("auto", "none" or a colour name). */
export function useSetAccountColour() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ id, colour }: { id: number; colour: string }) =>
      apiPut<{ colour: string }>(`/fetch-accounts/${id}/colour`, { colour }),
    onMutate: ({ id, colour }) => {
      // Shown at once, in the settings and on the rows.
      qc.setQueriesData<FetchAccountsResponse>({ queryKey: [KEY] }, (old) =>
        old ? { ...old, accounts: old.accounts.map((a) => (a.id === id ? { ...a, colour } : a)) } : old,
      );
    },
    onSettled: () => void qc.invalidateQueries({ queryKey: [KEY] }),
  });
}

const IMPORT_KEY = "fetch-import";

/** An account's import, polled while it runs. */
export function useImportStatus(id: number, running: boolean) {
  return useQuery({
    queryKey: [IMPORT_KEY, id],
    queryFn: () => apiGet<ImportJob | null>(`/fetch-accounts/${id}/import`),
    enabled: running,
    refetchInterval: running ? 5_000 : false,
  });
}

/** Look at the account: messages, size and days (Gmail's All Mail, or every folder of another server). */
export function useImportEstimate() {
  return useMutation({
    mutationFn: (id: number) => apiPost<ImportEstimate>(`/fetch-accounts/${id}/import/estimate`, {}),
  });
}

function useImportAction(action: "start" | "stop") {
  const invalidate = useInvalidate();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (arg: number | ImportStartArgs) => {
      const { id, ...body } = typeof arg === "number" ? { id: arg } : arg;
      return apiPost<ImportJob | null>(`/fetch-accounts/${id}/import/${action}`, body);
    },
    onSuccess: (job, arg) => qc.setQueryData([IMPORT_KEY, typeof arg === "number" ? arg : arg.id], job),
    onSettled: invalidate,
  });
}

/** Start the import (with the folders chosen, for any IMAP server but Gmail), or resume it after Stop. */
export function useImportStart() {
  return useImportAction("start");
}

/** Stop the import; what was imported stays. */
export function useImportStop() {
  return useImportAction("stop");
}

/** A folder here in the preview of removing imported mail at the source (backend db/import_cleanup.rs). */
export interface SourceCleanupFolder {
  folder: string;
  /** Imported, the copy here checked: can go at the source. */
  verified: number;
  /** Stay at the source. */
  skipped: number;
}

export interface SourceCleanupPreview {
  folders: SourceCleanupFolder[];
  verified: number;
  /** Failed, too large, drafts, deleted here before. */
  not_imported: number;
  no_id: number;
  ambiguous: number;
  not_here: number;
  /** Removed at the source by earlier batches. */
  removed: number;
  /** Stands for the verified messages shown; confirming sends it back. */
  token: string;
}

/** The confirmed batch moving originals to the source's trash. */
export interface SourceCleanupBatch {
  state: "running" | "done" | "stopped" | "error";
  folders: string[];
  total: number;
  moved: number;
  gone: number;
  skipped: number;
  trash: string | null;
  created_at: number;
  updated_at: number;
  finished_at: number | null;
  wait_until: number | null;
  last_error: string | null;
  remaining: number;
}

export interface SourceCleanupView {
  preview: SourceCleanupPreview;
  batch: SourceCleanupBatch | null;
}

const SOURCE_CLEANUP_KEY = "fetch-source-cleanup";

/** The preview (read only) and the batch, polled while one runs. */
export function useSourceCleanup(id: number, enabled: boolean) {
  return useQuery({
    queryKey: [SOURCE_CLEANUP_KEY, id],
    queryFn: () => apiGet<SourceCleanupView>(`/fetch-accounts/${id}/import/source-cleanup`),
    enabled,
    refetchInterval: (q) => (q.state.data?.batch?.state === "running" ? 5_000 : false),
  });
}

/** Confirm a batch: the verified messages of these folders go to the source's trash. */
export function useSourceCleanupStart() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ id, folders, token }: { id: number; folders: string[]; token: string }) =>
      apiPost<SourceCleanupView>(`/fetch-accounts/${id}/import/source-cleanup/start`, { folders, token }),
    onSuccess: (view, { id }) => qc.setQueryData([SOURCE_CLEANUP_KEY, id], view),
  });
}

/** Stop the batch: the rest stays at the source. */
export function useSourceCleanupStop() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (id: number) => apiPost<SourceCleanupView>(`/fetch-accounts/${id}/import/source-cleanup/stop`, {}),
    onSuccess: (view, id) => qc.setQueryData([SOURCE_CLEANUP_KEY, id], view),
  });
}

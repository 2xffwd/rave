"use client";

import { isNativeApp } from "@/lib/nativeBridge";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { apiDelete, apiGet, apiPost, apiPut } from "@/lib/api";
import type { AccountTasksView } from "@/types/task";

/** One calendar of a connected Google account (backend calendar/google.rs). */
export interface GoogleCalendarItem {
  calendar_id: string;
  summary: string;
  color: string | null;
  access_role: string;
  primary: boolean;
  selected: boolean;
}

/** A Google account connected for calendars. */
export interface GoogleAccount {
  id: number;
  email: string;
  /** The connected account (Settings → Accounts) it belongs to. */
  fetch_account_id?: number | null;
  calendars: GoogleCalendarItem[];
  /** Its Google Tasks lists (absent from servers before Tasks). */
  tasks?: AccountTasksView;
  /** Google has granted Rave the Tasks scope for this account. */
  tasks_scope?: boolean;
  /** Its Google Contacts (absent from servers before Google Contacts). */
  contacts?: GoogleContactsView;
  /** Google has granted Rave the contacts scope for this account. */
  contacts_scope?: boolean;
  /** Google has granted Rave read access to this account's Drive (importing it into Files). */
  drive_scope?: boolean;
  /** Google has granted Rave the calendar (false: connected for Drive alone; absent from older servers: true). */
  calendar_scope?: boolean;
}

/** Whether the account's calendar is on (it may be connected for Drive alone). */
export function calendarOn(a: GoogleAccount | null | undefined): a is GoogleAccount {
  return a != null && a.calendar_scope !== false;
}

/** An account's Google Contacts (backend contacts/google.rs `GoogleContactsView`). */
export interface GoogleContactsView {
  enabled: boolean;
  status: "pending" | "ok" | "error" | "needs_scope" | null;
  error: string | null;
  /** `api_disabled`: the People API is off in the Cloud project; `error_detail` enables it. */
  error_code?: string | null;
  error_detail?: string | null;
  last_ok_at: number | null;
  /** The account's address book ("My Contacts"). */
  book?: { id: number; name: string; contacts: number; can_write: boolean; enabled: boolean } | null;
  /** How the first sync went, until dismissed. */
  summary?: { linked: number; added: number } | null;
}

export interface GoogleResponse {
  /** The server has a Google OAuth client. */
  configured: boolean;
  accounts: GoogleAccount[];
}

const KEY = ["google-calendars"];

export function useGoogleCalendars(enabled = true) {
  return useQuery({ queryKey: KEY, queryFn: () => apiGet<GoogleResponse>("/calendar/google"), enabled });
}

function useRefresh() {
  const qc = useQueryClient();
  return () => {
    void qc.invalidateQueries({ queryKey: KEY });
    void qc.invalidateQueries({ queryKey: ["calendar-events"] });
    void qc.invalidateQueries({ queryKey: ["task-lists"] });
    void qc.invalidateQueries({ queryKey: ["tasks"] });
    void qc.invalidateQueries({ queryKey: ["contacts"] });
    void qc.invalidateQueries({ queryKey: ["contact-books"] });
  };
}

/** Go to Google to connect an account for its calendars (`hint`: the address to sign in as). */
export function useConnectGoogle() {
  return useMutation({
    mutationFn: (arg?: string | { hint?: string; tasks?: boolean; contacts?: boolean; drive?: boolean; returnTo?: "files-import" }) => {
      const { hint, tasks, contacts, drive, returnTo } =
        typeof arg === "string" || arg === undefined ? { hint: arg, tasks: false, contacts: false, drive: false, returnTo: undefined } : arg;
      const q = new URLSearchParams();
      if (hint) q.set("hint", hint);
      // Asks Google for the Tasks or contacts scope too (an added grant; calendars keep theirs).
      if (tasks) q.set("tasks", "1");
      if (contacts) q.set("contacts", "1");
      // Drive, read only: importing it into Files.
      if (drive) q.set("drive", "1");
      // Where Google sends the browser back to (an allow-listed name; default Settings → Accounts).
      if (returnTo) q.set("return", returnTo);
      // In the Android app: back through the app (see backend routes/oauth_bounce.rs).
      if (isNativeApp()) q.set("app", "1");
      const query = q.toString();
      return apiGet<{ url: string }>(`/calendar/google/connect${query ? `?${query}` : ""}`);
    },
    onSuccess: ({ url }) => {
      window.location.href = url;
    },
  });
}

export function useSelectGoogleCalendar() {
  const refresh = useRefresh();
  return useMutation({
    mutationFn: (b: { account_id: number; calendar_id: string; selected: boolean }) => apiPut("/calendar/google/calendars", b),
    onSuccess: refresh,
  });
}

export function useSyncGoogle() {
  const refresh = useRefresh();
  return useMutation({ mutationFn: () => apiPost("/calendar/google/sync", {}), onSuccess: refresh });
}

/** Disconnect; `keepTasks` and `keepContacts` (the defaults) keep its tasks and contacts in Rave as its own. */
export function useDisconnectGoogle() {
  const refresh = useRefresh();
  return useMutation({
    mutationFn: (arg: number | { id: number; keepTasks?: boolean; keepContacts?: boolean }) => {
      const { id, keepTasks = true, keepContacts = true } = typeof arg === "number" ? { id: arg } : arg;
      const q = new URLSearchParams();
      if (!keepTasks) q.set("tasks", "remove");
      if (!keepContacts) q.set("contacts", "remove");
      const query = q.toString();
      return apiDelete(`/calendar/google/accounts/${id}${query ? `?${query}` : ""}`);
    },
    onSuccess: refresh,
  });
}

/**
 * The account's Google Tasks on or off (`keep` as for CalDAV). `needs_scope`:
 * Google has not granted the Tasks scope yet; the user approves it at Google.
 */
export function useGoogleTasksSwitch() {
  const refresh = useRefresh();
  return useMutation({
    mutationFn: ({ id, enabled, keep }: { id: number; enabled: boolean; keep?: boolean }) =>
      apiPut<{ tasks: AccountTasksView; needs_scope: boolean }>(`/tasks/google/${id}`, keep === undefined ? { enabled } : { enabled, keep }),
    onSettled: refresh,
  });
}

/** One Google task list on or off. */
export function useGoogleTaskList() {
  const refresh = useRefresh();
  return useMutation({
    mutationFn: ({ id, list, enabled, keep }: { id: number; list: number; enabled: boolean; keep?: boolean }) =>
      apiPut(`/tasks/google/${id}/lists/${list}`, keep === undefined ? { enabled } : { enabled, keep }),
    onSettled: refresh,
  });
}

/**
 * The account's Google Contacts on or off (`keep`: its contacts stay in Rave
 * as its own when switched off). `needs_scope`: Google has not granted the
 * contacts scope yet; the user approves it at Google.
 */
export function useGoogleContactsSwitch() {
  const refresh = useRefresh();
  return useMutation({
    mutationFn: ({ id, enabled, keep }: { id: number; enabled: boolean; keep?: boolean }) =>
      apiPut<{ contacts: GoogleContactsView; needs_scope: boolean }>(`/contacts/google/${id}`, keep === undefined ? { enabled } : { enabled, keep }),
    onSettled: refresh,
  });
}

/** The first sync's summary seen: not shown again. */
export function useDismissGoogleContactsSummary() {
  const refresh = useRefresh();
  return useMutation({ mutationFn: (id: number) => apiDelete(`/contacts/google/${id}/summary`), onSettled: refresh });
}

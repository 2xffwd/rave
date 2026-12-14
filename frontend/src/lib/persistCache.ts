"use client";

import { dehydrate, hydrate, type DehydratedState, type QueryClient } from "@tanstack/react-query";

/**
 * The query cache kept in IndexedDB per account, so a cold start (the installed
 * app above all) shows folders, the open list and recently read mail at once and
 * refreshes them in the background, instead of a spinner until three requests
 * have returned.
 *
 * Kept: the folder list, the first page of each message list, the 40 most recently
 * fetched messages (not huge ones), searches, a few small settings, and the chat
 * list with each chat's last message (so it shows at once too; not the chats'
 * messages, which the server keeps a page of). Dropped on sign-out and on every
 * new sign-in (folder ids are tied to the session).
 */

const DB_NAME = "rave-cache";
const STORE = "queries";
const MAX_AGE_MS = 7 * 24 * 3600 * 1000;
const MAX_MESSAGES = 40;
const MAX_MESSAGE_CHARS = 300_000;
const WRITE_EVERY_MS = 3000;
/** Bump when the shape of cached data changes. */
const VERSION = 2;

const KEEP = new Set([
  "folders",
  "messages",
  "message",
  "saved-searches",
  "recent-searches",
  "identities",
  // Not "display-preferences": an older saved copy would be applied before the
  // fresh one (a palette or date format just changed would flip back for a
  // moment, or reload the page). Theme and palette start from localStorage.
  "tags",
  "health",
  "quota",
]);

/** Of the chat queries, the ones kept: whether chat is on, and the chat list. */
const KEEP_CHAT = new Set(["state", "rooms"]);

function kept(key: readonly unknown[]): boolean {
  if (key[0] === "chat") return key.length === 2 && KEEP_CHAT.has(String(key[1]));
  return KEEP.has(String(key[0]));
}

interface Stored {
  version: number;
  savedAt: number;
  state: DehydratedState;
}

function openDb(): Promise<IDBDatabase> {
  return new Promise((resolve, reject) => {
    const req = indexedDB.open(DB_NAME, 1);
    req.onupgradeneeded = () => req.result.createObjectStore(STORE);
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => reject(req.error);
  });
}

async function withStore<T>(mode: IDBTransactionMode, fn: (s: IDBObjectStore) => IDBRequest<T>): Promise<T> {
  const db = await openDb();
  try {
    return await new Promise<T>((resolve, reject) => {
      const req = fn(db.transaction(STORE, mode).objectStore(STORE));
      req.onsuccess = () => resolve(req.result);
      req.onerror = () => reject(req.error);
    });
  } finally {
    db.close();
  }
}

const available = () => typeof indexedDB !== "undefined";

/** Load the account's saved cache into the query client (if recent enough). */
export async function restoreCache(queryClient: QueryClient, accountId: string): Promise<void> {
  if (!available()) return;
  try {
    const stored = await withStore<Stored | undefined>("readonly", (s) => s.get(accountId));
    if (!stored || stored.version !== VERSION || Date.now() - stored.savedAt > MAX_AGE_MS) return;
    hydrate(queryClient, stored.state);
  } catch {
    // A broken or blocked store only costs the head start.
  }
}

/** The part of the cache worth keeping, trimmed. */
export function snapshot(queryClient: QueryClient): DehydratedState {
  const state = dehydrate(queryClient, {
    shouldDehydrateQuery: (q) => q.state.status === "success" && kept(q.queryKey),
  });
  const messages = state.queries
    .filter((q) => q.queryKey[0] === "message")
    .filter((q) => JSON.stringify(q.state.data ?? "").length <= MAX_MESSAGE_CHARS)
    .sort((a, b) => b.state.dataUpdatedAt - a.state.dataUpdatedAt)
    .slice(0, MAX_MESSAGES);
  const queries = state.queries
    .filter((q) => q.queryKey[0] !== "message")
    .map((q) => {
      // Message lists are infinite queries: keep the first page only.
      const data = q.state.data as { pages?: unknown[]; pageParams?: unknown[] } | undefined;
      if (q.queryKey[0] === "messages" && data?.pages && data.pages.length > 1) {
        return { ...q, state: { ...q.state, data: { pages: data.pages.slice(0, 1), pageParams: (data.pageParams ?? []).slice(0, 1) } } };
      }
      return q;
    });
  return { mutations: [], queries: [...queries, ...messages] };
}

async function save(queryClient: QueryClient, accountId: string): Promise<void> {
  if (!available()) return;
  const stored: Stored = { version: VERSION, savedAt: Date.now(), state: snapshot(queryClient) };
  try {
    await withStore("readwrite", (s) => s.put(stored, accountId));
  } catch {
    // Quota exceeded or private mode: nothing is kept.
  }
}

/** Write the cache a few seconds after it changes, and when the page is hidden. */
export function startPersisting(queryClient: QueryClient, accountId: string): () => void {
  let timer: ReturnType<typeof setTimeout> | null = null;
  const schedule = () => {
    if (timer) return;
    timer = setTimeout(() => {
      timer = null;
      void save(queryClient, accountId);
    }, WRITE_EVERY_MS);
  };
  const unsubscribe = queryClient.getQueryCache().subscribe((event) => {
    if (event.type === "updated" && event.action.type === "success" && kept(event.query.queryKey)) {
      schedule();
    }
  });
  const onHide = () => {
    if (document.visibilityState === "hidden") void save(queryClient, accountId);
  };
  document.addEventListener("visibilitychange", onHide);
  return () => {
    unsubscribe();
    document.removeEventListener("visibilitychange", onHide);
    if (timer) clearTimeout(timer);
  };
}

/** Forget one account's cache, or every account's. */
export async function dropCache(accountId?: string): Promise<void> {
  if (!available()) return;
  try {
    await withStore("readwrite", (s) => (accountId ? s.delete(accountId) : s.clear()));
  } catch {
    // nothing to drop
  }
}

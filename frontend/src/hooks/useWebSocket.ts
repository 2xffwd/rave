"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useAuthStore } from "@/stores/useAuthStore";
import type { ChatWsEvent } from "@/types/chat";
import { isOwnFlagEcho } from "@/lib/ownFlagChanges";
import { RESUME_EVENT } from "@/lib/mailResume";
import { applyChatEvent, isChatEvent } from "@/hooks/useChat";
import { applyBoardUpdate, showTaskNotify, type BoardUpdateEvent, type TaskNotifyEvent } from "@/hooks/useBoards";
import { applyJobProgress } from "@/hooks/useTagJobs";
import { applyFilesChanged, type FilesChangedEvent } from "@/hooks/useFiles";
import { applyNotebookChanged, type NotebookChangedEvent } from "@/hooks/useNotebook";
import { sentFolderName } from "@/lib/folders";
import type { TagJob } from "@/types/generated/TagJob";
import { INITIAL_LIVE_PROBE, LIVE_OPEN_TIMEOUT_MS, nextLiveProbe, type LiveEvent } from "@/lib/liveUpdates";

export type WsStatus = "connected" | "connecting" | "disconnected";

export interface MailEvent {
  type: "FolderStateChanged" | "NewMail" | "FlagsChanged" | "FolderUpdated" | "OutboxStateChanged" | "JobProgress";
  data?: {
    /** JobProgress: the job as `GET /api/tag-jobs` lists it. */
    job?: TagJob;
    folder?: string;
    count?: number;
    latest_sender?: string;
    latest_from_name?: string;
    latest_uid?: number;
    latest_subject?: string;
    id?: string;
    state?: string;
    fail_reason?: string;
  };
}

interface WebSocketMessage {
  accountId: string;
  event: MailEvent | ChatWsEvent | BoardUpdateEvent | TaskNotifyEvent | FilesChangedEvent | NotebookChangedEvent;
}

/** Hidden for at least this long, the page may have missed pushed events. */
const RESUME_REFRESH_AFTER_MS = 30_000;
/** How often the wake check runs; a much later tick means the device slept. */
const WAKE_CHECK_MS = 10_000;
/** Resume signals this close together (visible + online + app resume) count once. */
const RESUME_DEBOUNCE_MS = 2_000;
/** A resumed socket not open by then: refetch over HTTP anyway. */
const RESUME_FALLBACK_MS = 4_000;

/**
 * Connects to the backend WebSocket endpoint for real-time mail events.
 * Automatically reconnects with exponential backoff on disconnect.
 * Invalidates React Query caches when events arrive.
 *
 * Events sent while the socket was down are lost, so mail data is refetched
 * after a reconnect. After the page was away for a while (hidden 30 s or
 * more, back from the back/forward cache, the network back, the device
 * asleep, or the Android app's `resume`) the old socket may be dead without
 * having said so (no close event after sleep or a network change), so it is
 * replaced by a fresh one and the mail is refetched once that is open (over
 * HTTP after a few seconds if it does not open). Only active queries refetch
 * right away; the others are marked stale.
 *
 * `liveUpdatesFailing`: the socket never opened since the page loaded and
 * keeps failing (see lib/liveUpdates.ts), e.g. a reverse proxy that does not
 * pass WebSockets. The lists then poll (FALLBACK_POLL_MS) and the page says so.
 */
export function useWebSocket(onEvent?: (event: MailEvent) => void) {
  const queryClient = useQueryClient();
  const [status, setStatus] = useState<WsStatus>("disconnected");
  const [failCount, setFailCount] = useState(0);
  const [liveUpdatesFailing, setLiveUpdatesFailing] = useState(false);
  const onEventRef = useRef(onEvent);
  // Sync ref on every render so the WebSocket handler always calls the latest
  // callback without restarting the connection (intentionally no dep array).
  useEffect(() => {
    onEventRef.current = onEvent;
  });
  const wsRef = useRef<WebSocket | null>(null);
  const backoffRef = useRef(1000);
  const reconnectTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const mountedRef = useRef(true);
  const connectRef = useRef<(() => void) | null>(null);

  // Debounce WebSocket-driven cache invalidations (300ms quiet period).
  const pendingInvalidationsRef = useRef<Set<string>>(new Set());
  const flushTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);

  const scheduleInvalidation = useCallback(
    (key: string) => {
      pendingInvalidationsRef.current.add(key);
      if (flushTimerRef.current) clearTimeout(flushTimerRef.current);
      flushTimerRef.current = setTimeout(() => {
        for (const k of pendingInvalidationsRef.current) {
          // "*" = a folder changed but the event did not say which: every message list
          // is stale (only the visible one refetches right away).
          const queryKey = k === "folders" ? ["folders"] : k === "*" ? ["messages"] : ["messages", k];
          queryClient.invalidateQueries({ queryKey });
        }
        pendingInvalidationsRef.current.clear();
        flushTimerRef.current = null;
      }, 300);
    },
    [queryClient],
  );

  useEffect(() => {
    mountedRef.current = true;
    // Set once a connection is lost; the next successful open refetches.
    let missedEvents = false;
    let hiddenSince: number | null = null;
    let probe = INITIAL_LIVE_PROBE;
    let openTimer: ReturnType<typeof setTimeout> | null = null;
    // Offline or hidden (throttled, maybe asleep): a failure says nothing about the server.
    const counts = () => navigator.onLine && document.visibilityState === "visible";
    const observe = (event: LiveEvent) => {
      probe = nextLiveProbe(probe, event);
      setLiveUpdatesFailing(probe.failing);
    };
    const clearOpenTimer = () => {
      if (openTimer) clearTimeout(openTimer);
      openTimer = null;
    };

    const refreshMail = () => {
      queryClient.invalidateQueries({ queryKey: ["messages"] });
      queryClient.invalidateQueries({ queryKey: ["folders"] });
      queryClient.invalidateQueries({ queryKey: ["outbox"] });
      queryClient.invalidateQueries({ queryKey: ["chat", "rooms"] });
      queryClient.invalidateQueries({ queryKey: ["chat", "timeline"] });
    };

    const connect = () => {
      if (!mountedRef.current) return;

      setStatus("connecting");

      const protocol = window.location.protocol === "https:" ? "wss:" : "ws:";
      const basePath = process.env.NEXT_PUBLIC_BASE_PATH || "";
      const ws = new WebSocket(`${protocol}//${window.location.host}${basePath}/api/ws`);
      wsRef.current = ws;
      let opened = false;
      clearOpenTimer();
      if (!probe.everOpened) {
        openTimer = setTimeout(() => {
          openTimer = null;
          if (wsRef.current === ws && !opened) observe({ type: "openTimeout", counts: counts() });
        }, LIVE_OPEN_TIMEOUT_MS);
      }

      ws.onopen = () => {
        if (!mountedRef.current) return;
        setStatus("connected");
        setFailCount(0);
        opened = true;
        clearOpenTimer();
        observe({ type: "open" });
        backoffRef.current = 1000; // Reset backoff on successful connect
        if (missedEvents) {
          missedEvents = false;
          refreshMail();
        }
      };

      ws.onmessage = (event) => {
        try {
          const message: WebSocketMessage = JSON.parse(event.data);
          const mailEvent = message.event;
          const accountId = message.accountId;

          const activeAccountId = useAuthStore.getState().activeAccountId;
          if (accountId !== activeAccountId) {
            return;
          }

          // Chat (rooms, messages, bridge logins) only updates the chat caches.
          if (isChatEvent(mailEvent)) {
            applyChatEvent(queryClient, mailEvent);
            return;
          }
          // A shared board changed: only the task caches.
          if (mailEvent.type === "BoardUpdate") {
            applyBoardUpdate(queryClient, mailEvent);
            return;
          }
          if (mailEvent.type === "TaskNotify") {
            showTaskNotify(mailEvent);
            return;
          }
          // Files changed (here or on another device): their lists load again.
          if (mailEvent.type === "FilesChanged") {
            applyFilesChanged(queryClient);
            return;
          }
          // Notes changed (here, on another device, by an agent or an import): what is shown loads again.
          if (mailEvent.type === "NotebookChanged") {
            applyNotebookChanged(queryClient);
            return;
          }

          onEventRef.current?.(mailEvent);

          switch (mailEvent.type) {
            case "FolderStateChanged":
            case "NewMail":
              if (mailEvent.data?.folder) {
                scheduleInvalidation(mailEvent.data.folder);
              }
              scheduleInvalidation("folders");
              break;
            case "FlagsChanged":
              // Our own read/unread or star change coming back: the caches
              // already show it.
              if (mailEvent.data?.folder && isOwnFlagEcho(mailEvent.data.folder)) break;
              if (mailEvent.data?.folder) {
                scheduleInvalidation(mailEvent.data.folder);
              }
              scheduleInvalidation("folders");
              // Read/unread elsewhere changes the tags' unread counts.
              queryClient.invalidateQueries({ queryKey: ["tags"] });
              break;
            case "FolderUpdated":
              // The background sync sends this without a folder when any folder changed.
              scheduleInvalidation(mailEvent.data?.folder ?? "*");
              scheduleInvalidation("folders");
              // Snoozed mail may have come back (or been snoozed in another window).
              queryClient.invalidateQueries({ queryKey: ["snoozes"] });
              // Tags are IMAP keywords: other mail programs may have added or
              // removed some (counts, new tags, the tag view).
              queryClient.invalidateQueries({ queryKey: ["tags"] });
              queryClient.invalidateQueries({ queryKey: ["tag-messages"] });
              break;
            case "OutboxStateChanged":
              queryClient.invalidateQueries({ queryKey: ["outbox"] });
              // Out (not when queued): Sent's list and count, also when it is
              // open. The sync announces the copy itself once it is cached.
              if (mailEvent.data?.state === "sent") {
                scheduleInvalidation(sentFolderName(queryClient));
                scheduleInvalidation("folders");
              }
              break;
            case "JobProgress":
              // A job over many messages moved on or ended (its folders
              // announce their own changes).
              if (mailEvent.data?.job) applyJobProgress(queryClient, mailEvent.data.job);
              break;
          }
        } catch {
          // Ignore malformed messages
        }
      };

      ws.onclose = () => {
        if (!mountedRef.current || wsRef.current !== ws) return;
        missedEvents = true;
        setStatus("disconnected");
        setFailCount((c) => c + 1);
        clearOpenTimer();
        observe({ type: "close", counts: counts() });
        wsRef.current = null;

        // Reconnect with exponential backoff
        const delay = backoffRef.current;
        backoffRef.current = Math.min(delay * 2, 30000);
        reconnectTimerRef.current = setTimeout(() => connectRef.current?.(), delay);
      };

      ws.onerror = () => {
        // onclose will fire after onerror, which handles reconnection
      };
    };

    connectRef.current = connect;
    connect();

    // Skip the backoff wait when the page is usable again (a short absence).
    const reconnectNow = () => {
      if (wsRef.current || !navigator.onLine) return;
      if (reconnectTimerRef.current) {
        clearTimeout(reconnectTimerRef.current);
        reconnectTimerRef.current = null;
      }
      backoffRef.current = 1000;
      connect();
    };

    let lastResume = -Infinity;
    let fallbackTimer: ReturnType<typeof setTimeout> | null = null;

    // Back after a while away: replace the socket (it may be dead without a
    // close event) and refetch once the new one is open.
    const resume = () => {
      const now = Date.now();
      if (!mountedRef.current || now - lastResume < RESUME_DEBOUNCE_MS) return;
      lastResume = now;
      missedEvents = true;
      const old = wsRef.current;
      if (old) {
        wsRef.current = null; // its onclose is ignored from now on
        old.onopen = old.onmessage = old.onclose = old.onerror = null;
        try {
          old.close();
        } catch {
          // already closed
        }
      }
      if (reconnectTimerRef.current) {
        clearTimeout(reconnectTimerRef.current);
        reconnectTimerRef.current = null;
      }
      backoffRef.current = 1000;
      if (fallbackTimer) clearTimeout(fallbackTimer);
      fallbackTimer = setTimeout(() => {
        fallbackTimer = null;
        if (missedEvents) refreshMail();
      }, RESUME_FALLBACK_MS);
      if (navigator.onLine) connect();
      else setStatus("disconnected"); // the online event resumes again
    };

    const onVisibilityChange = () => {
      if (document.visibilityState === "hidden") {
        hiddenSince = Date.now();
        return;
      }
      const longAway = hiddenSince !== null && Date.now() - hiddenSince >= RESUME_REFRESH_AFTER_MS;
      hiddenSince = null;
      if (longAway) resume();
      else reconnectNow();
    };

    // The network came back (or changed): the socket is likely dead.
    const onOnline = () => resume();

    // Restored from the back/forward cache: the socket was closed meanwhile.
    const onPageShow = (e: PageTransitionEvent) => {
      if (e.persisted) resume();
    };

    // Timers stop while the device sleeps (or the app's WebView is frozen),
    // and the page may come back without a visibilitychange: a tick far later
    // than planned means it was away.
    let lastTick = Date.now();
    const wakeCheck = setInterval(() => {
      const now = Date.now();
      const away = now - lastTick > WAKE_CHECK_MS + RESUME_REFRESH_AFTER_MS;
      lastTick = now;
      // Hidden pages get throttled timers; visibilitychange handles them.
      if (away && document.visibilityState === "visible") resume();
    }, WAKE_CHECK_MS);

    window.addEventListener("online", onOnline);
    window.addEventListener("pageshow", onPageShow);
    window.addEventListener(RESUME_EVENT, resume);
    document.addEventListener("visibilitychange", onVisibilityChange);

    return () => {
      window.removeEventListener("online", onOnline);
      window.removeEventListener("pageshow", onPageShow);
      window.removeEventListener(RESUME_EVENT, resume);
      document.removeEventListener("visibilitychange", onVisibilityChange);
      clearInterval(wakeCheck);
      clearOpenTimer();
      if (fallbackTimer) clearTimeout(fallbackTimer);
      mountedRef.current = false;
      if (reconnectTimerRef.current) {
        clearTimeout(reconnectTimerRef.current);
      }
      if (flushTimerRef.current) {
        clearTimeout(flushTimerRef.current);
      }
      if (wsRef.current) {
        wsRef.current.close();
        wsRef.current = null;
      }
    };
  }, [queryClient, scheduleInvalidation]);

  return { status, failCount, liveUpdatesFailing };
}

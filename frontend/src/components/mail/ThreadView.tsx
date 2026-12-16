"use client";

import { appLocale } from "@/lib/dateLocale";
import { useShortcutHandlers } from "@/lib/shortcuts/handlers";
import { useTranslations } from "@/lib/i18n";
import { useState, useRef, useEffect, useMemo } from "react";
import { ChevronDown, ChevronRight, Paperclip } from "lucide-react";
import { cn } from "@/lib/utils";
import { useUiStore } from "@/stores/useUiStore";
import type { ThreadMessage } from "@/types/message";
import { useMyAddresses } from "@/hooks/useMyAddresses";
import { formatFolderName } from "./FolderTree";
import { SenderAvatar } from "./SenderAvatar";

interface ThreadViewProps {
  thread: ThreadMessage[];
  currentUid: number;
  /** Folder of the open message (thread members can live in other folders, e.g. Sent). */
  currentFolder?: string;
}

const EXPANDED_KEY = "rav-thread-expanded";
/** Deeper replies are not indented further, so narrow panes keep room for text. */
const MAX_DEPTH = 4;

/**
 * Order a thread as a reply tree: each message follows the one it answers
 * (In-Reply-To), siblings by date. Returns each message with its depth.
 */
function replyTree(thread: ThreadMessage[]): { msg: ThreadMessage; depth: number }[] {
  const byId = new Map<string, ThreadMessage>();
  for (const m of thread) if (m.message_id) byId.set(m.message_id, m);
  const children = new Map<ThreadMessage | null, ThreadMessage[]>();
  for (const m of thread) {
    const parent = m.in_reply_to && m.in_reply_to !== m.message_id ? byId.get(m.in_reply_to) ?? null : null;
    const list = children.get(parent) ?? [];
    list.push(m);
    children.set(parent, list);
  }
  const byDate = (a: ThreadMessage, b: ThreadMessage) => new Date(a.date).getTime() - new Date(b.date).getTime();
  const out: { msg: ThreadMessage; depth: number }[] = [];
  const seen = new Set<ThreadMessage>();
  const walk = (parent: ThreadMessage | null, depth: number) => {
    for (const m of (children.get(parent) ?? []).sort(byDate)) {
      if (seen.has(m)) continue;
      seen.add(m);
      out.push({ msg: m, depth });
      walk(m, depth + 1);
    }
  };
  walk(null, 0);
  // Anything left (a reply cycle) goes at the end, unindented.
  for (const m of thread) if (!seen.has(m)) out.push({ msg: m, depth: 0 });
  return out;
}

/** Deterministic color palette for initials avatars. */
const AVATAR_COLORS = [
  "bg-blue-600",
  "bg-emerald-600",
  "bg-violet-600",
  "bg-amber-600",
  "bg-rose-600",
  "bg-cyan-600",
  "bg-fuchsia-600",
  "bg-teal-600",
  "bg-orange-600",
  "bg-indigo-600",
] as const;

/** Derive up to two initials from a display name or email address. */
function getInitials(name: string, email: string): string {
  const source = name || email;
  if (!source) return "?";

  // If it looks like an email, use the first letter of the local part.
  if (!name && source.includes("@")) {
    return source.charAt(0).toUpperCase();
  }

  const parts = source.trim().split(/\s+/);
  if (parts.length === 1) return parts[0].charAt(0).toUpperCase();
  return (parts[0].charAt(0) + parts[parts.length - 1].charAt(0)).toUpperCase();
}

/** Pick a consistent color based on the sender identifier. */
function avatarColor(identifier: string): string {
  let hash = 0;
  for (let i = 0; i < identifier.length; i++) {
    hash = (hash * 31 + identifier.charCodeAt(i)) | 0;
  }
  return AVATAR_COLORS[Math.abs(hash) % AVATAR_COLORS.length];
}

function formatThreadDate(dateStr: string): string {
  const date = new Date(dateStr);
  if (isNaN(date.getTime())) return dateStr;

  return date.toLocaleString(appLocale(), {
    month: "short",
    day: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
}

export function ThreadView({ thread, currentUid, currentFolder }: ThreadViewProps) {
  const t = useTranslations("reader.thread");
  const selectMessage = useUiStore((s) => s.selectMessage);
  const setActiveFolder = useUiStore((s) => s.setActiveFolder);
  const myAddresses = useMyAddresses();
  const tree = useMemo(() => replyTree(thread), [thread]);
  const isCurrentMsg = (m: ThreadMessage) =>
    m.uid === currentUid && (!currentFolder || m.folder_name === currentFolder);

  /** Open a thread message, switching folder when it lives elsewhere (e.g. a reply in Sent). */
  const openMessage = (m: ThreadMessage) => {
    if (currentFolder && m.folder_name !== currentFolder) setActiveFolder(m.folder_name);
    selectMessage(m.uid);
  };
  const scrollRef = useRef<HTMLDivElement>(null);
  const currentRef = useRef<HTMLButtonElement>(null);

  // n / p (Gmail): the next or previous message of the conversation, in the order shown.
  const stepInThread = (step: 1 | -1) => {
    const i = tree.findIndex(({ msg }) => isCurrentMsg(msg));
    const target = i >= 0 ? tree[i + step]?.msg : undefined;
    if (target) openMessage(target);
  };
  useShortcutHandlers("thread", {
    nextInThread: () => stepInThread(1),
    prevInThread: () => stepInThread(-1),
  });



  // Remembered: the pane is rebuilt for each message, and jumping between the
  // messages of a thread should not fold the list away each time.
  const [threadExpanded, setThreadExpandedState] = useState(() => {
    try {
      return localStorage.getItem(EXPANDED_KEY) === "1";
    } catch {
      return false;
    }
  });

  // Scroll the list to the current message when the thread loads, when its
  // messages arrive and when the list is expanded (it was only done for a new
  // message, so expanding the list, or a thread that loaded after the pane,
  // left the open message cut off at the bottom). Only the
  // list itself: scrollIntoView also scrolls every ancestor (the page's panes),
  // which jolted the window when the list had nothing to scroll.
  useEffect(() => {
    requestAnimationFrame(() => {
      const list = scrollRef.current;
      const item = currentRef.current;
      if (!list || !item || list.scrollHeight <= list.clientHeight) return;
      const top = item.getBoundingClientRect().top - list.getBoundingClientRect().top + list.scrollTop;
      const bottom = top + item.offsetHeight;
      if (top < list.scrollTop) list.scrollTop = top;
      else if (bottom > list.scrollTop + list.clientHeight) list.scrollTop = bottom - list.clientHeight;
    });
  }, [currentUid, threadExpanded, tree.length]);
  const setThreadExpanded = (update: (v: boolean) => boolean) =>
    setThreadExpandedState((v) => {
      const next = update(v);
      try {
        localStorage.setItem(EXPANDED_KEY, next ? "1" : "0");
      } catch {
        // Storage unavailable: still toggles for this message.
      }
      return next;
    });

  // Determine the "main" subject so we can hide it on cards that share it.
  const mainSubject = thread[0]?.subject ?? "";

  return (
    <div className="shrink-0 border-b border-border">
      {/* Conversation header: the whole bar folds the list in and out */}
      <button
        type="button"
        onClick={() => setThreadExpanded((v) => !v)}
        aria-expanded={threadExpanded}
        className="flex w-full items-center gap-2 border-b border-border px-4 py-2 text-left hover:bg-accent/50 active:bg-accent/70"
      >
        <span className="text-xs font-medium text-muted-foreground">
          {t("conversation")}
        </span>
        <span className="inline-flex h-5 min-w-5 items-center justify-center rounded-full bg-muted px-1.5 text-[11px] font-semibold text-muted-foreground">
          {thread.length}
        </span>
        <span className="ml-auto text-muted-foreground">
          {threadExpanded ? <ChevronDown className="size-4" /> : <ChevronRight className="size-4" />}
        </span>
      </button>

      {/* Message cards: scroll within 15rem, or a quarter of a short screen
          (a phone) so the message body keeps most of it */}
      {threadExpanded && <div ref={scrollRef} className="flex max-h-[min(15rem,25dvh)] flex-col gap-px overflow-y-auto bg-border">
        {tree.map(({ msg, depth }) => {
          const isCurrent = isCurrentMsg(msg);
          // The open message shows its card in full; the others are one line.
          const isExpanded = isCurrent;
          const isMine = myAddresses.has(msg.from_address.toLowerCase());
          const sender = isMine ? t("you") : msg.from_name || msg.from_address;
          const otherFolder = currentFolder && msg.folder_name !== currentFolder ? formatFolderName(msg.folder_name) : null;
          const initials = getInitials(msg.from_name, msg.from_address);
          const color = avatarColor(msg.from_address);

          // Show subject line only when it differs from the thread subject.
          const normalise = (s: string) =>
            s.replace(/^(?:re|fwd?):\s*/i, "").trim().toLowerCase();
          const showSubject = normalise(msg.subject) !== normalise(mainSubject);

          return (
            <button
              key={`${msg.folder_name}-${msg.uid}`}
              ref={isCurrent ? currentRef : undefined}
              type="button"
              onClick={() => {
                // Any other message: open it (the list stays expanded).
                if (!isCurrent) openMessage(msg);
              }}
              style={{ paddingLeft: `${16 + Math.min(depth, MAX_DEPTH) * 16}px` }}
              className={cn(
                "relative flex w-full gap-3 bg-background pr-4 text-left transition-colors",
                isExpanded ? "py-3" : "py-2",
                // Mixed with the page colour, not see-through: the rows sit on the border colour (their gaps are the lines).
                isCurrent && "bg-[color-mix(in_oklab,var(--primary)_10%,var(--background))] dark:bg-[color-mix(in_oklab,var(--primary)_20%,var(--background))]",
                !isExpanded && "cursor-pointer hover:bg-accent/50 active:bg-accent/70",
              )}
            >
              {depth > 0 && (
                <span
                  aria-hidden
                  className="absolute inset-y-0 w-px bg-border"
                  style={{ left: `${8 + Math.min(depth, MAX_DEPTH) * 16}px` }}
                />
              )}
              {/* Avatar (your own messages: your colour, no image) */}
              {isMine ? (
                <div
                  className={cn(
                    "flex shrink-0 items-center justify-center rounded-full bg-primary text-[11px] font-semibold text-white",
                    isExpanded ? "size-8" : "size-6",
                  )}
                >
                  {initials}
                </div>
              ) : (
                <SenderAvatar
                  name={msg.from_name}
                  address={msg.from_address}
                  initials={initials}
                  colorClassName={color}
                  className={cn("text-[11px] font-semibold", isExpanded ? "size-8" : "size-6")}
                />
              )}

              {/* Content */}
              <div className="min-w-0 flex-1">
                {isExpanded ? (
                  /* ── Expanded card ── */
                  <div className="space-y-0.5">
                    <div className="flex items-start justify-between gap-2">
                      <div className="min-w-0">
                        <span className="text-sm font-semibold text-foreground">
                          {sender}
                        </span>
                        {otherFolder && (
                          <span className="ml-1.5 rounded bg-muted px-1 text-[10px] text-muted-foreground">{otherFolder}</span>
                        )}
                        {msg.from_name && (
                          <span className="ml-1.5 hidden text-xs text-muted-foreground sm:inline">
                            &lt;{msg.from_address}&gt;
                          </span>
                        )}
                      </div>
                      <div className="flex shrink-0 items-center gap-1.5">
                        <span className="text-xs text-muted-foreground">
                          {formatThreadDate(msg.date)}
                        </span>
                      </div>
                    </div>

                    {showSubject && (
                      <div className="text-xs text-muted-foreground">
                        {msg.subject}
                      </div>
                    )}

                    {/* Snippet preview (not on a phone: the body is right below) */}
                    {msg.snippet && (
                      <div className="hidden sm:block">
                        <p className="line-clamp-2 text-sm leading-relaxed text-muted-foreground">
                          {msg.snippet}
                        </p>
                      </div>
                    )}

                    {msg.has_attachments && (
                      <div className="flex items-center gap-1 pt-0.5 text-xs text-muted-foreground">
                        <Paperclip className="size-3" />
                        <span>{t("attachment")}</span>
                      </div>
                    )}

                    {isCurrent && (
                      <div className="hidden pt-0.5 text-[11px] font-medium text-primary sm:block">
                        {t("currentlyViewing")}
                      </div>
                    )}
                  </div>
                ) : (
                  /* ── Collapsed card ── */
                  <div className="flex items-center gap-2">
                    <span className="min-w-0 flex-1 truncate text-sm">
                      <span className="font-medium text-foreground">
                        {sender}
                      </span>
                      {otherFolder && (
                        <span className="ml-1.5 rounded bg-muted px-1 text-[10px] text-muted-foreground">{otherFolder}</span>
                      )}
                      {msg.snippet && (
                        <span className="text-muted-foreground">
                          {" "}&mdash; {msg.snippet}
                        </span>
                      )}
                    </span>
                    <div className="flex shrink-0 items-center gap-1.5">
                      {msg.has_attachments && (
                        <Paperclip className="size-3 text-muted-foreground" />
                      )}
                      <span className="text-xs text-muted-foreground">
                        {formatThreadDate(msg.date)}
                      </span>
                    </div>
                  </div>
                )}
              </div>
            </button>
          );
        })}
      </div>}
    </div>
  );
}

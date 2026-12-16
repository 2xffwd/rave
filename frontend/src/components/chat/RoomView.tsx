"use client";

import { Fragment, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type RefObject } from "react";
import { AtSign, Bell, BellOff, ChevronLeft, Copy, File, Film, Image as ImageIcon, Loader2, MessageSquare, MessageSquareText, Music, UserRound, X } from "lucide-react";
import { MessageStatus } from "./MessageStatus";
import { ChatAvatar } from "./ChatAvatar";
import { ChatMediaView, LinkPreviewCard } from "./ChatMedia";
import { DeletedLabel, DisappearingMark, ForwardedLabel, SpecialContent, SystemLine } from "./ChatSpecial";
import { isSpecial, sameRun } from "@/lib/chatSpecial";
import { withoutUnfurlFallback } from "@/lib/chatMedia";
import { chatDraftKey } from "@/lib/chatDrafts";
import { dropHandlers, useChatFiles, type PendingFile } from "./ChatFiles";
import { TypingLine } from "@/components/chat/TypingIndicator";
import { Composer, type ComposerHandle, type ComposerSend } from "./Composer";
import { ChatProfilePanel, SenderContext, copyMatrixId, type ProfileTarget, type SenderActions } from "./ChatProfilePanel";
import { toast } from "sonner";
import { AlertDialog, alertButtonClass } from "@/components/ui/AlertDialog";
import { Button } from "@/components/ui/button";
import {
  TIMELINE_PAGE,
  useChatTimeline,
  useChatViewing,
  useMarkChatRead,
  useOpenDirectChat,
  useSendChatMessage,
  type ChatSendText,
} from "@/hooks/useChat";
import { ApiRequestError } from "@/lib/apiErrors";
import { useIsMobile } from "@/hooks/useIsMobile";
import type { VoiceClip } from "@/hooks/useVoiceRecorder";
import { quoteLine, roomSupports } from "@/lib/chatFormat";
import { useChatShareStore } from "@/stores/useChatShareStore";
import { useDisplayPreferences } from "@/hooks/useDisplayPreferences";
import { chatLayoutFor, roomTitle, type ChatLayout } from "@/lib/chat";
import { formatDayLabel, formatTime } from "@/lib/i18n/format";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { ChatMessage, ChatRoom } from "@/types/chat";
import { MentionContext, MessageBody } from "./MessageBody";
import { NetworkBadge, RoomAvatar } from "./RoomList";
import { useShownLabel } from "./useShownLabel";
import { useRoomNotifyMenu } from "./RoomNotifyMenu";
import { useNavItemMenu, type NavMenuItem } from "@/components/shared/NavBadge";
import { ResizeHandle } from "@/components/shared/ResizeHandle";
import { usePersonLinkItems } from "./ContactLink";
import { isSnoozed, notifyMark } from "@/lib/chatNotify";
import { MessageReactions } from "./MessageReactions";
import { MessageActionSheet, MessageToolbar, type MenuRequest } from "./MessageToolbar";
import { useMessageActions } from "./useMessageActions";
import { useQuoteSelection, type QuoteSelection } from "./useQuoteSelection";
import { allowedReactions, lastEditable } from "@/lib/chatActions";
import { fromMatrix } from "@/lib/chatFormat";
import { useUiStore } from "@/stores/useUiStore";
import type { RoomFeatures } from "@/types/chat";

/** Closer to the top than this (px) loads older messages. */
const LOAD_OLDER_AT = 48;
/** Closer to the bottom than this (px) follows new messages. */
const STICK_TO_BOTTOM = 80;
/** Looking for a linked message: how many more messages each step loads, and how far back at most. */
const FOCUS_STEP = 100;
const FOCUS_MAX_BACK = 1000;

interface Pending {
  key: number;
  body: string;
  failed: boolean;
  /** Sent in this thread (null: the room). */
  thread: string | null;
}

const dayKey = (ts: number) => new Date(ts).toDateString();
/** In the compact layout a pause this long (ms) starts a new run with a header. */
const RUN_GAP = 10 * 60 * 1000;

const MEDIA_ICONS: Record<string, typeof File> = { "m.image": ImageIcon, "m.video": Film, "m.audio": Music };

/** The answered message above a reply: who and what (a click goes to it when it is loaded). */
function ReplyQuote({ m }: { m: ChatMessage }) {
  const t = useTranslations("chat");
  const labelOf = useShownLabel();
  const r = m.in_reply_to;
  if (!r) return null;
  const loaded = r.sender !== null;
  const who = r.own ? t("you") : r.sender_name || r.sender;
  const what = loaded ? (labelOf({ kind: r.kind, body: r.body, msgtype: r.msgtype, filename: r.filename }) ?? quoteLine(r.body ?? "")) : t("originalNotLoaded");
  const go = () => {
    const el = document.querySelector(`[data-event-id="${CSS.escape(r.event_id)}"]`);
    if (!el) return;
    el.scrollIntoView({ block: "center", behavior: "smooth" });
    el.classList.add("ring-2", "ring-primary/50");
    setTimeout(() => el.classList.remove("ring-2", "ring-primary/50"), 1200);
  };
  return (
    <button
      type="button"
      onClick={go}
      data-testid="chat-reply-quote"
      className="mb-1 block w-full min-w-0 rounded border-l-2 border-primary/60 bg-black/5 px-2 py-0.5 text-left text-xs dark:bg-white/10"
    >
      {loaded && <span className="block truncate font-medium">{who}</span>}
      <span className="block truncate opacity-80">{what}</span>
    </button>
  );
}

/** A message's content: its text, the file (picture, player or file card, then the caption), or a label. */
function MessageContent({ m, room }: { m: ChatMessage; room: string }) {
  const t = useTranslations("chat");
  if (m.deleted) {
    // Kept after someone else deleted it: greyed, marked, as it was.
    return (
      <div className="opacity-60" data-testid="chat-kept">
        <DeletedLabel deleted={m.deleted} />
        <MessageInner m={m} room={room} />
      </div>
    );
  }
  return (
    <>
      <ReplyQuote m={m} />
      {m.forwarded && <ForwardedLabel />}
      <MessageInner m={m} room={room} />
      {m.edited && m.kind !== "redacted" && (
        <span className="text-[11px] text-muted-foreground" data-testid="chat-edited">
          {t("edited")}
        </span>
      )}
      {m.disappearing && <DisappearingMark />}
    </>
  );
}

/** A text message, without the bridge's text for a picture-only unfurl, and its link previews. */
function MessageText({ m, room }: { m: ChatMessage; room: string }) {
  const { body, formatted } = withoutUnfurlFallback(m.body ?? "", m.formatted);
  const previews = m.link_previews ?? [];
  const previewsEvent = m.previews_event || m.event_id;
  return (
    <>
      <div data-chat-quotable="">
        <MessageBody body={body} formatted={formatted} />
      </div>
      {previewsEvent &&
        previews.map((p) => <LinkPreviewCard key={`${p.index}-${p.url}`} room={room} eventId={previewsEvent} preview={p} />)}
    </>
  );
}

function MessageInner({ m, room }: { m: ChatMessage; room: string }) {
  const labelOf = useShownLabel();
  const label = labelOf(m);
  if (isSpecial(m)) return <SpecialContent m={m} room={room} label={label} />;
  if (label === null) return <MessageText m={m} room={room} />;
  if ((m.kind === "media" || m.kind === "sticker") && m.media && m.event_id) {
    return (
      <div data-testid="chat-media" data-msgtype={m.media.msgtype}>
        <ChatMediaView room={room} m={m} />
        {m.kind === "media" && m.body && (
          <div className="mt-1" data-chat-quotable="">
            <MessageBody body={m.body} formatted={m.formatted} />
          </div>
        )}
      </div>
    );
  }
  if (m.kind === "media") {
    const Icon = MEDIA_ICONS[m.msgtype ?? ""] ?? File;
    const named = m.msgtype !== "m.file" && m.filename;
    return (
      <div data-testid="chat-media" data-msgtype={m.msgtype ?? ""}>
        <div className="flex min-w-0 items-center gap-2 rounded-md bg-black/5 px-2 py-1.5 dark:bg-white/10">
          <Icon className="size-4 shrink-0 opacity-70" aria-hidden />
          <span className="min-w-0 truncate">
            <span className="font-medium">{label}</span>
            {named && <span className="opacity-70"> · {m.filename}</span>}
          </span>
        </div>
        {m.body && (
          <div className="mt-1" data-chat-quotable="">
            <MessageBody body={m.body} formatted={m.formatted} />
          </div>
        )}
      </div>
    );
  }
  return <span className="italic opacity-80">{label}</span>;
}

/**
 * The sender's picture or name as a button: the picture opens their profile
 * panel, the name mentions them in the composer; plain for the user's own
 * messages.
 */
function SenderLink({ m, part, children, className }: { m: ChatMessage; part: "avatar" | "name"; children: ReactNode; className?: string }) {
  if (m.own) return <>{children}</>;
  return (
    <SenderButton m={m} part={part} className={className}>
      {children}
    </SenderButton>
  );
}

/**
 * SenderLink for someone else. Right-click or a long press: View profile,
 * Open chat with…, Copy Matrix ID and Link to contact… (with its own items
 * once linked).
 */
function SenderButton({ m, part, children, className }: { m: ChatMessage; part: "avatar" | "name"; children: ReactNode; className?: string }) {
  const t = useTranslations("chat");
  const onOpen = useContext(MentionContext);
  const sender = useContext(SenderContext);
  const name = m.sender_name || m.sender;
  const person = usePersonLinkItems(m.sender, name);
  const profile = useCallback(() => sender?.openProfile({ userId: m.sender, name, avatar: m.sender_avatar }), [sender, m.sender, m.sender_avatar, name]);
  const items = useMemo<NavMenuItem[]>(() => {
    const own: NavMenuItem[] = [];
    if (sender) own.push({ key: "profile", label: t("viewProfile"), icon: <UserRound className="size-4 shrink-0" aria-hidden />, onSelect: profile });
    if (onOpen) {
      own.push({ key: "open-chat", label: t("openChatWith", { name }), icon: <MessageSquare className="size-4 shrink-0" aria-hidden />, onSelect: () => onOpen(m.sender, name) });
    }
    own.push({
      key: "copy-id",
      label: t("copyMatrixId"),
      icon: <Copy className="size-4 shrink-0" aria-hidden />,
      onSelect: () => void copyMatrixId(m.sender, t("matrixIdCopied"), t("copyFailed")),
    });
    return [...own, ...person.items];
  }, [sender, onOpen, profile, person.items, m.sender, name, t]);
  const menu = useNavItemMenu(items);
  const label = part === "avatar" ? t("viewProfileOf", { name }) : t("mentionPerson", { name });
  return (
    <>
      <button
        type="button"
        className={cn("shrink-0 cursor-pointer rounded-full text-left hover:underline focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring", className)}
        aria-label={label}
        title={label}
        data-testid={part === "avatar" ? "chat-sender-avatar-button" : "chat-sender"}
        {...menu.triggerProps}
        onClick={() => {
          if (menu.consumeLongPress()) return;
          if (part === "avatar") profile();
          else sender?.mention(m.sender, name);
        }}
      >
        {children}
      </button>
      {menu.menu}
      {person.dialog}
    </>
  );
}

/**
 * Bubbles: own messages on the right with an accent tint, the others on the left; in groups with
 * the sender's name and picture at the first message of a run (the rest of the run keeps the space).
 */
function Bubble({ m, room, group, showSender, below }: { m: ChatMessage; room: string; group: boolean; showSender: boolean; below?: ReactNode }) {
  const withAvatar = group && !m.own;
  const name = m.sender_name || m.sender;
  const bubble = (
    // Full width, so the bubble's max-width is a share of the row: a wrapper
    // as wide as its content made the percentage circular and wrapped short
    // messages ("He he") onto two lines.
    <div className={cn("flex w-full min-w-0 flex-col", m.own ? "items-end" : "items-start", withAvatar && "flex-1")}>
      {withAvatar && showSender && (
        <SenderLink m={m} part="name" className="rounded-sm">
          <span className="mb-0.5 block px-1 text-xs font-medium text-muted-foreground">{name}</span>
        </SenderLink>
      )}
      <div
        className={cn(
          "max-w-[85%] rounded-2xl px-3 py-1.5 text-sm text-foreground md:max-w-[70%]",
          m.own ? "rounded-br-sm bg-primary/15" : "rounded-bl-sm bg-muted",
        )}
      >
        <MessageContent m={m} room={room} />
        <div className="mt-0.5 text-right text-[10px] text-muted-foreground">{formatTime(new Date(m.ts))}{m.own && m.delivery_status && <MessageStatus status={m.delivery_status} />}</div>
      </div>
      {below}
    </div>
  );
  if (!withAvatar) {
    return (
      <div className={cn("flex w-full flex-col", m.own ? "items-end" : "items-start")} data-testid="chat-message" data-own={m.own}>
        {bubble}
      </div>
    );
  }
  return (
    <div className="flex items-start gap-2" data-testid="chat-message" data-own={m.own}>
      {showSender ? (
        <SenderLink m={m} part="avatar">
          <ChatAvatar avatar={m.sender_avatar} name={name} seed={m.sender} className="mt-0.5 size-7 text-xs" testId="chat-sender-avatar" />
        </SenderLink>
      ) : (
        <span className="w-7 shrink-0" aria-hidden />
      )}
      {bubble}
    </div>
  );
}

/** Compact: every message on the left; the first of a run gets the sender's circle, name and time. */
function CompactRow({ m, room, header, below }: { m: ChatMessage; room: string; header: boolean; below?: ReactNode }) {
  const name = m.sender_name || m.sender;
  return (
    <div className={cn("flex gap-2.5", header && "mt-2")} data-testid="chat-message" data-own={m.own}>
      {header ? (
        <SenderLink m={m} part="avatar" className="self-start">
          <ChatAvatar avatar={m.sender_avatar} name={name} seed={m.sender} className="mt-0.5 size-8 text-xs" testId="chat-sender-avatar" />
        </SenderLink>
      ) : (
        <span className="w-8 shrink-0" aria-hidden />
      )}
      <div className="min-w-0 flex-1 text-sm">
        {header && (
          <div className="mb-0.5 flex items-baseline gap-2" data-testid="chat-run-header">
            <SenderLink m={m} part="name" className="min-w-0 truncate rounded-sm">
              <span className="font-bold">{name}</span>
            </SenderLink>
            <span className="shrink-0 text-xs text-muted-foreground">{formatTime(new Date(m.ts))}{m.own && m.delivery_status && <MessageStatus status={m.delivery_status} />}</span>
          </div>
        )}
        {/* The text a little softer than the name (as Slack), so the name stands out. */}
        <div className="text-foreground/85" title={header ? undefined : formatTime(new Date(m.ts))}>
          <MessageContent m={m} room={room} />
          {!header && m.own && m.delivery_status && <MessageStatus status={m.delivery_status} />}
        </div>
        {below}
      </div>
    </div>
  );
}

type Actions = ReturnType<typeof useMessageActions>;

/** A message being edited in its place: the composer with its text, Cancel and Save. */
function InlineEditor({ m, room, actions }: { m: ChatMessage; room: ChatRoom; actions: Actions }) {
  const t = useTranslations("chat");
  const [initial] = useState(() => fromMatrix(m.body ?? "", m.formatted));
  return (
    <div className="-mx-1 rounded-lg bg-primary/5 p-1.5 ring-1 ring-primary/20" data-testid="chat-inline-editor">
      <Composer
        room={room}
        placeholder={t("editPlaceholder")}
        testId="chat-edit-composer"
        autoFocus
        initialText={initial.text}
        initialMentions={initial.mentions}
        staged={[]}
        onStage={() => {}}
        onUnstage={() => {}}
        onVoice={() => {}}
        edit={{ onCancel: actions.cancelEdit }}
        onSend={(out) => {
          if (out.text) actions.saveEdit(m, out.text);
          else actions.cancelEdit();
        }}
      />
      <p className="px-1 pt-1 text-[11px] text-muted-foreground">{t("editHint")}</p>
    </div>
  );
}

/** One message with its reactions, its toolbar (hover, focus) and, on a thread's first message, the answers' count. */
function MessageRow({
  m,
  prev,
  room,
  layout,
  replies,
  actionsOpen,
  onActions,
  actions,
  mobile,
  inThread = false,
}: {
  m: ChatMessage;
  prev: ChatMessage | undefined;
  room: ChatRoom;
  layout: ChatLayout;
  replies: number;
  actionsOpen: boolean;
  onActions: (id: string | null) => void;
  actions: Actions;
  mobile: boolean;
  /** In the thread panel: no "reply" or "reply in thread" (the panel's composer answers). */
  inThread?: boolean;
}) {
  const t = useTranslations("chat");
  const newDay = !prev || dayKey(prev.ts) !== dayKey(m.ts);
  const newRun = newDay || !sameRun(prev, m) || m.ts - prev.ts > RUN_GAP;
  // A kept deleted message: nothing to answer, react to or delete any more.
  const selectable = !!m.event_id && !m.event_id.startsWith("~");
  const canAct = selectable && !m.deleted && !actions.selected;
  const all = actions.handlersFor(m);
  const h = inThread ? { ...all, thread: null, reply: null } : all;
  const [menuRequest, setMenuRequest] = useState<MenuRequest | null>(null);
  const onThread = h.thread;
  if (m.event_id && actions.editing === m.event_id) {
    return (
      <div data-event-id={m.event_id} className="py-0.5">
        <InlineEditor m={m} room={room} actions={actions} />
      </div>
    );
  }
  const reactions = <ReactionsUnder m={m} features={room.features} align={layout === "bubbles" && m.own ? "end" : "start"} onToggle={h.react} />;
  // A right-click, long press or Shift+F10 on a picture: the message's menu
  // (Save to Files, Save as, Copy image and the rest).
  // `at`: where the menu opens (the pointer, or below the picture from the keyboard).
  const pictureMenu = (target: EventTarget, at?: { x: number; y: number }) => {
    const picture = (target as HTMLElement).closest?.('[data-testid="chat-image"]');
    if (!canAct || !picture) return false;
    if (mobile) actions.setSheetFor(m.event_id);
    else {
      onActions(m.event_id);
      const r = picture.getBoundingClientRect();
      setMenuRequest((q) => ({ n: (q?.n ?? 0) + 1, at: at ?? { x: r.left, y: r.bottom } }));
    }
    return true;
  };
  return (
    <div
      className={actions.selected ? "group relative rounded-md pl-9" : "group relative rounded-md"}
      data-event-id={m.event_id}
      onMouseEnter={() => actions.setCurrent(m)}
      onMouseLeave={() => actions.setCurrent(null)}
      onFocus={() => actions.setCurrent(m)}
      onKeyDown={(e) => {
        if ((e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) && pictureMenu(e.target)) e.preventDefault();
      }}
      onContextMenu={(e) => {
        if (pictureMenu(e.target, { x: e.clientX, y: e.clientY })) {
          e.preventDefault();
          return;
        }
        if (!canAct) return;
        // A long press on a phone (or a right click): the actions, not the browser's menu.
        if ((e.target as HTMLElement).closest("a, img, video, audio")) return;
        // Selected text: the browser's menu, to copy it.
        if (!mobile && window.getSelection()?.toString()) return;
        e.preventDefault();
        if (mobile) actions.setSheetFor(m.event_id);
        else onActions(m.event_id);
      }}
    >
      {selectable && actions.selected && (
        <label className="absolute inset-y-0 left-0 flex w-9 cursor-pointer items-center justify-center">
          <input type="checkbox" className="size-5" aria-label={t("selectMessages")} checked={actions.selected.has(m.event_id)}
            disabled={actions.removing} onChange={() => actions.toggleSelection(m.event_id)} />
        </label>
      )}
      {selectable && m.deleted && !actions.selected && (
        <button className="text-xs text-muted-foreground hover:underline" onClick={h.select}>{t("selectMessages")}</button>
      )}
      {m.kind === "system" ? (
        <SystemLine m={m} />
      ) : layout === "bubbles" ? (
        <Bubble m={m} room={room.id} group={room.is_group} showSender={newDay || !sameRun(prev, m)} below={reactions} />
      ) : (
        <CompactRow m={m} room={room.id} header={newRun} below={reactions} />
      )}
      {replies > 0 && onThread && (
        <div className={cn("mt-0.5 flex", layout === "bubbles" ? (m.own ? "justify-end" : "justify-start") : "pl-10")}>
          <button
            type="button"
            onClick={onThread}
            data-testid="chat-thread-summary"
            className="flex items-center gap-1 rounded px-1.5 py-0.5 text-xs font-medium text-primary hover:bg-accent"
          >
            <MessageSquareText className="size-3.5" aria-hidden />
            {t("replies", { count: replies })}
          </button>
        </div>
      )}
      {canAct && !mobile && <MessageToolbar h={h} features={room.features} open={actionsOpen} menuRequest={menuRequest} />}
      {canAct && mobile && actions.sheetFor === m.event_id && (
        <MessageActionSheet h={h} features={room.features} allowed={allowedReactions(room.features)} onClose={() => actions.setSheetFor(null)} />
      )}
    </div>
  );
}

/** The reactions under a message, in the bubble's or the row's column (a click toggles the user's own). */
function ReactionsUnder({
  m,
  features,
  align,
  onToggle,
}: {
  m: ChatMessage;
  features: RoomFeatures | null | undefined;
  align: "start" | "end";
  onToggle: ((key: string) => void) | null;
}) {
  if (!m.reactions?.length) return null;
  return <MessageReactions m={m} features={features} align={align} onToggle={(k) => onToggle?.(k)} />;
}

/** Messages on their way (text and files), until the timeline has them. */
function PendingRows({ pending, files, layout, onDismiss }: { pending: Pending[]; files: PendingFile[]; layout: ChatLayout; onDismiss: (key: number) => void }) {
  const t = useTranslations("chat");
  return (
    <>
      {pending.map((p) =>
        layout === "bubbles" ? (
          <div key={`p${p.key}`} className="flex flex-col items-end" data-testid="chat-pending">
            <div
              className={cn(
                "max-w-[85%] rounded-2xl rounded-br-sm px-3 py-1.5 text-sm md:max-w-[70%]",
                p.failed ? "bg-destructive/15 text-destructive" : "bg-primary/10 text-foreground/80",
              )}
            >
              <div className="whitespace-pre-wrap break-words">{p.body}</div>
              <div className="mt-0.5 text-right text-[10px] opacity-80">{p.failed ? t("notSent") : t("sending")}<MessageStatus status={p.failed ? "failed" : "sending"} /></div>
            </div>
          </div>
        ) : (
          <div key={`p${p.key}`} className="flex gap-2.5 text-sm" data-testid="chat-pending">
            <span className="w-8 shrink-0" aria-hidden />
            <div className={cn("min-w-0 flex-1", p.failed ? "text-destructive" : "text-foreground/70")}>
              <div className="whitespace-pre-wrap break-words">{p.body}</div>
              <div className="text-[10px] opacity-80">{p.failed ? t("notSent") : t("sending")}<MessageStatus status={p.failed ? "failed" : "sending"} /></div>
            </div>
          </div>
        ),
      )}
      {files.map((p) => (
        <div key={`f${p.key}`} className={cn("flex", layout === "bubbles" ? "justify-end" : "pl-10")} data-testid="chat-pending-file">
          <div
            className={cn(
              "flex max-w-[85%] items-center gap-2 rounded-lg px-3 py-1.5 text-sm md:max-w-[70%]",
              p.failed ? "bg-destructive/15 text-destructive" : "bg-primary/10 text-foreground/80",
            )}
          >
            <File className="size-4 shrink-0" aria-hidden />
            <span className="min-w-0 truncate">{p.name}</span>
            <span className="shrink-0 text-[10px] opacity-80">{p.failed ? t("notSent") : t("sending")}<MessageStatus status={p.failed ? "failed" : "sending"} /></span>
            {p.failed && (
              <button type="button" className="shrink-0 text-xs underline" onClick={() => onDismiss(p.key)}>
                {t("dismiss")}
              </button>
            )}
          </div>
        </div>
      ))}
    </>
  );
}

/** Where the composer's message goes: an answer to a message, or into a thread. */
interface SendTarget {
  replyTo: string | null;
  thread: string | null;
  alsoInRoom: boolean;
}

/** The thread panel's width: at least 300 px, at most 60 % of the window. */
function clampThreadWidth(w: number): number {
  const max = typeof window === "undefined" ? 800 : window.innerWidth * 0.6;
  return Math.round(Math.max(300, Math.min(w, max)));
}

/**
 * A thread: its first message, the answers loaded with the room, and a
 * composer that answers in it ("Also send to the room" sends a copy to the
 * room as an answer to the first message). Beside the room on a computer,
 * over it on a phone.
 */
function ThreadPanel({
  room,
  root,
  replies,
  layout,
  pending,
  files,
  onClose,
  onSend,
  onVoice,
  onDismissFile,
  accept,
  actions,
  actionsFor,
  onActions,
  composer,
  hidden = false,
}: {
  room: ChatRoom;
  root: ChatMessage;
  replies: ChatMessage[];
  layout: ChatLayout;
  pending: Pending[];
  files: PendingFile[];
  onClose: () => void;
  onSend: (send: ComposerSend, target: SendTarget) => void;
  onVoice: (clip: VoiceClip, target: SendTarget) => void;
  onDismissFile: (key: number) => void;
  accept: (files: File[]) => File[];
  actions: Actions;
  actionsFor: string | null;
  onActions: (id: string | null) => void;
  /** The thread's composer (a quote of selected text goes there). */
  composer: RefObject<ComposerHandle | null>;
  /** Kept (with what is typed) but not shown: a profile is open in its place. */
  hidden?: boolean;
}) {
  const t = useTranslations("chat");
  const mobile = useIsMobile();
  const [alsoInRoom, setAlsoInRoom] = useState(false);
  // A sender's name clicked in the thread mentions them in the thread's composer.
  const parent = useContext(SenderContext);
  const senders = useMemo<SenderActions | null>(
    () => parent && { ...parent, mention: (userId: string, name: string) => composer.current?.insertMention(userId, name) },
    [parent, composer],
  );
  const [staged, setStaged] = useState<File[]>([]);
  const scroller = useRef<HTMLDivElement>(null);
  const latest = replies.length > 0 ? replies[replies.length - 1].event_id : null;
  const target = (): SendTarget => ({ replyTo: latest, thread: root.event_id, alsoInRoom });
  // The panel's width (wider layouts): dragged or moved with the arrow keys, kept per browser.
  const width = useUiStore((s) => s.chatThreadWidth);
  const setWidth = useUiStore((s) => s.setChatThreadWidth);
  const shownWidth = clampThreadWidth(width);
  const getWidth = useCallback(() => shownWidth, [shownWidth]);
  const resize = useCallback((w: number) => setWidth(clampThreadWidth(w)), [setWidth]);

  useLayoutEffect(() => {
    const el = scroller.current;
    if (el) el.scrollTop = el.scrollHeight;
  }, [replies.length, pending.length, files.length]);

  const list = [root, ...replies];
  return (
    <SenderContext.Provider value={senders}>
      {!mobile && !hidden && <ResizeHandle reverse getSize={getWidth} setSize={resize} />}
      <aside
        aria-label={t("thread")}
        data-testid="chat-thread"
        hidden={hidden}
        className={cn(
          "flex min-h-0 flex-col bg-background",
          mobile ? "absolute inset-0 z-20" : "shrink-0 border-l border-border",
          hidden && "hidden",
        )}
        style={mobile ? undefined : { width: shownWidth }}
      >
        <div className="flex items-center gap-2 border-b border-border px-3 py-2">
          <h3 className="min-w-0 flex-1 truncate text-sm font-semibold">
            {t("thread")} <span className="font-normal text-muted-foreground">· {roomTitle(room)}</span>
          </h3>
          <Button variant="ghost" size="icon" aria-label={t("closeThread")} title={t("closeThread")} onClick={onClose}>
            <X className="size-4" />
          </Button>
        </div>
        <div ref={scroller} className="min-h-0 flex-1 overflow-y-auto px-3 py-3">
          <div className="flex flex-col gap-1.5">
            {list.map((m, i) => (
              <Fragment key={m.event_id}>
                <MessageRow
                  m={m}
                  prev={list[i - 1]}
                  room={room}
                  layout={layout}
                  replies={0}
                  actionsOpen={!!m.event_id && actionsFor === m.event_id}
                  onActions={onActions}
                  actions={actions}
                  mobile={mobile}
                  inThread
                />
                {i === 0 && (
                  <div className="my-1 flex items-center gap-2 text-xs text-muted-foreground" aria-hidden>
                    <span className="h-px flex-1 bg-border" />
                    {t("replies", { count: replies.length })}
                    <span className="h-px flex-1 bg-border" />
                  </div>
                )}
              </Fragment>
            ))}
            <PendingRows pending={pending} files={files} layout={layout} onDismiss={onDismissFile} />
          </div>
        </div>
        <Composer
          ref={composer}
          room={room}
          placeholder={t("threadPlaceholder")}
          testId="chat-thread-composer"
          draftKey={chatDraftKey(room.id, root.event_id)}
          autoFocus={!mobile}
          thread={{ alsoInRoom, setAlsoInRoom }}
          staged={staged}
          onStage={(f) => setStaged((s) => [...s, ...accept(f)])}
          onUnstage={(i) => setStaged((s) => s.filter((_, j) => j !== i))}
          onSend={(send) => {
            onSend(send, target());
            setStaged([]);
          }}
          onVoice={(clip) => onVoice(clip, target())}
        />
      </aside>
    </SenderContext.Provider>
  );
}

/**
 * One chat: the timeline (bubbles, or compact runs per sender: Settings →
 * Chat → Message layout, by default per network; older messages load when
 * scrolled to the top), answers and threads, and the composer (see
 * Composer). What is shown is marked read.
 */
/** The header's bell: how the chat notifies, and its menu (also right-click / long press on the chat's row). */
function RoomNotifyButton({ room }: { room: ChatRoom }) {
  const t = useTranslations("chat");
  const menu = useRoomNotifyMenu(room);
  const mark = notifyMark(room);
  const Icon = mark === "off" ? BellOff : mark === "mentions" ? AtSign : Bell;
  const state = mark === "off" ? (isSnoozed(room) ? t("notifySnoozedLabel") : t("notifyOffLabel")) : mark === "mentions" ? t("notifyMentionsLabel") : t("notifyAll");
  return (
    <>
      <Button
        variant="ghost"
        size="icon"
        className="ml-auto shrink-0"
        aria-label={t("notifyButton", { state })}
        title={state}
        aria-haspopup="menu"
        data-testid="chat-notify-button"
        data-notify={mark ?? "all"}
        onClick={(e) => menu.openAt(e.currentTarget)}
      >
        <Icon className={cn("size-4", mark && "text-muted-foreground")} />
      </Button>
      {menu.menu}
    </>
  );
}

/**
 * A click on a mention in `room`: the chat with that person when there is
 * one, else a question before a new one is started (an invite, or a chat
 * the bridge opens on the network); a toast says why not (nothing for the
 * user themselves).
 */
function useMentionOpener(room: string) {
  const t = useTranslations("chat");
  const { mutate, isPending } = useOpenDirectChat();
  const [ask, setAsk] = useState<{ userId: string; label: string } | null>(null);
  const open = useCallback(
    (userId: string, label: string, create: boolean) => {
      mutate(
        { userId, room, create },
        {
          onSuccess: (found) => {
            if (found === null) setAsk({ userId, label });
          },
          onError: (err) => {
            const code = err instanceof ApiRequestError ? err.code : undefined;
            if (code === "CHAT_DIRECT_OWN") return;
            if (code === "CHAT_DIRECT_UNSUPPORTED") toast.error(t("directUnsupported"));
            else if (code === "CHAT_DIRECT_NOT_IN_ROOM") toast.error(t("directNotInRoom"));
            else toast.error(t("directFailed", { error: err.message }));
          },
        },
      );
    },
    [mutate, room, t],
  );
  const onMention = useCallback(
    (userId: string, label: string) => {
      if (!isPending) open(userId, label, false);
    },
    [isPending, open],
  );
  const dialog = ask && (
    <AlertDialog
      title={t("directConfirmTitle", { name: ask.label.replace(/^@/, "") })}
      description={t("directConfirmDescription")}
      onCancel={() => setAsk(null)}
      testId="chat-direct-confirm"
      actions={
        <button
          type="button"
          data-testid="chat-direct-start"
          className={alertButtonClass("primary")}
          onClick={() => {
            setAsk(null);
            open(ask.userId, ask.label, true);
          }}
        >
          {t("directConfirmStart")}
        </button>
      }
    >
      <p className="break-all rounded-md bg-muted/40 px-2 py-1 font-mono text-xs">{ask.userId}</p>
    </AlertDialog>
  );
  return { onMention, dialog };
}


// Which thread is open in which chat, so it opens again when you come back to the chat.
const OPEN_THREADS_KEY = "rave.chat.openThreads";
const OPEN_THREADS_MAX = 50;
function readOpenThreads(): Record<string, string> {
  try {
    const raw = localStorage.getItem(OPEN_THREADS_KEY);
    const v: unknown = raw ? JSON.parse(raw) : {};
    return v && typeof v === "object" && !Array.isArray(v) ? (v as Record<string, string>) : {};
  } catch {
    return {};
  }
}
export function openThreadOf(roomId: string): string | null {
  const id = readOpenThreads()[roomId];
  return typeof id === "string" ? id : null;
}
export function rememberOpenThread(roomId: string, eventId: string | null) {
  try {
    const all = readOpenThreads();
    delete all[roomId];
    if (eventId) all[roomId] = eventId;
    const entries = Object.entries(all).slice(-OPEN_THREADS_MAX);
    localStorage.setItem(OPEN_THREADS_KEY, JSON.stringify(Object.fromEntries(entries)));
  } catch {
    // Storage full or off: the thread just isn't remembered.
  }
}

export function RoomView({ room, onBack }: { room: ChatRoom; onBack?: () => void }) {
  const t = useTranslations("chat");
  const mobile = useIsMobile();
  const { data: prefs } = useDisplayPreferences();
  const layout: ChatLayout = chatLayoutFor(prefs?.chat_layout, room.network);
  const [back, setBack] = useState(TIMELINE_PAGE);
  const timeline = useChatTimeline(room.id, back);
  const all = useMemo(() => timeline.data?.messages ?? [], [timeline.data]);
  const send = useSendChatMessage(room.id);
  const markRead = useMarkChatRead();
  useChatViewing(room.id);
  const { onMention, dialog: directDialog } = useMentionOpener(room.id);
  const [pending, setPending] = useState<Pending[]>([]);
  const [staged, setStaged] = useState<File[]>([]);
  const [replyTo, setReplyTo] = useState<ChatMessage | null>(null);
  // The thread open in this chat comes back when you return to it (kept per chat in this browser).
  const [threadRoot, setThreadRootState] = useState<string | null>(() => openThreadOf(room.id));
  const roomId = room.id;
  const setThreadRoot = useCallback(
    (id: string | null) => {
      setThreadRootState(id);
      rememberOpenThread(roomId, id);
    },
    [roomId],
  );
  const [actionsFor, setActionsFor] = useState<string | null>(null);
  const [shareText, setShareText] = useState<string | null>(null);
  // The person whose profile is open beside the room (in place of the thread, which stays as it was).
  const [profile, setProfile] = useState<ProfileTarget | null>(null);
  const composer = useRef<ComposerHandle>(null);
  const threadComposer = useRef<ComposerHandle>(null);
  const senders = useMemo<SenderActions>(
    () => ({
      openProfile: (p) => {
        setActionsFor(null);
        setProfile(p);
      },
      mention: (userId, name) => composer.current?.insertMention(userId, name),
    }),
    [],
  );
  const nextKey = useRef(0);
  const scroller = useRef<HTMLDivElement>(null);
  const edges = useRef<{ first: string | null; last: string | null; height: number; top: number } | null>(null);
  const atBottom = useRef(true);
  const files = useChatFiles(room, () => {
    atBottom.current = true;
  });
  const canReply = roomSupports(room.features, "reply");
  const canThread = roomSupports(room.features, "thread");

  // Messages in a thread show in its panel; the room shows each thread's first message with a count.
  const messages = useMemo(() => all.filter((m) => !m.thread_root), [all]);
  const threadReplies = useMemo(() => {
    const map = new Map<string, ChatMessage[]>();
    for (const m of all) {
      if (!m.thread_root) continue;
      const list = map.get(m.thread_root) ?? [];
      list.push(m);
      map.set(m.thread_root, list);
    }
    return map;
  }, [all]);
  const root = threadRoot ? (all.find((m) => m.event_id === threadRoot) ?? null) : null;

  // Something shared to this chat: its text and files wait in the composer.
  const share = useChatShareStore((s) => (s.pending?.roomId === room.id ? s.pending : null));
  const shareTaken = useChatShareStore((s) => s.taken);
  const [adopted, setAdopted] = useState<object | null>(null);
  if (share && adopted !== share) {
    setAdopted(share);
    setShareText(share.text);
    // Checked against this room's network when the chat was picked.
    setStaged((s) => [...s, ...share.files]);
  }
  useEffect(() => {
    if (share) shareTaken();
  }, [share, shareTaken]);

  const firstId = messages[0]?.event_id ?? null;
  const lastId = messages[messages.length - 1]?.event_id ?? null;
  const newestId = all[all.length - 1]?.event_id ?? null;
  const mainPending = pending.filter((p) => !p.thread);

  // Keep the view still when older messages come in above; follow new ones at the bottom.
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el) return;
    const prev = edges.current;
    if (prev && prev.first !== firstId && prev.last === lastId) {
      el.scrollTop = el.scrollHeight - prev.height + prev.top;
    } else if (!prev || atBottom.current) {
      el.scrollTop = el.scrollHeight;
    }
    edges.current = { first: firstId, last: lastId, height: el.scrollHeight, top: el.scrollTop };
  }, [firstId, lastId, mainPending.length, files.pending.length]);

  // Read up to the newest message shown (in the room or a thread).
  const marked = useRef<string | null>(null);
  const markReadMutate = markRead.mutate;
  useEffect(() => {
    if (!newestId || marked.current === newestId) return;
    if (typeof document !== "undefined" && document.visibilityState === "hidden") return;
    marked.current = newestId;
    markReadMutate({ room: room.id, eventId: newestId });
  }, [newestId, room.id, markReadMutate]);

  // A long-pressed message's actions close with the next tap elsewhere.
  useEffect(() => {
    if (!actionsFor) return;
    const close = (e: PointerEvent) => {
      if (!(e.target as HTMLElement).closest?.(`[role="toolbar"]`)) setActionsFor(null);
    };
    document.addEventListener("pointerdown", close);
    return () => document.removeEventListener("pointerdown", close);
  }, [actionsFor]);

  const canLoadOlder = !!timeline.data?.prev_available;
  const loadingOlder = timeline.isFetching && timeline.isPlaceholderData;
  const loadOlder = () => {
    if (canLoadOlder && !timeline.isFetching) setBack((b) => b + TIMELINE_PAGE);
  };

  const onScroll = () => {
    const el = scroller.current;
    if (!el) return;
    atBottom.current = el.scrollHeight - el.scrollTop - el.clientHeight < STICK_TO_BOTTOM;
    if (edges.current) edges.current = { ...edges.current, height: el.scrollHeight, top: el.scrollTop };
    if (el.scrollTop < LOAD_OLDER_AT) loadOlder();
  };

  // A sent message shows as pending until the timeline has it.
  const ownBodies = all.filter((m) => m.own).map((m) => m.body);
  const shownPending = pending.filter((p) => p.failed || !ownBodies.includes(p.body));
  // Once the timeline has it, it is gone for good: an edit changes the body,
  // and matching on the text alone would bring the old copy back.
  const arrived = pending.length - shownPending.length;
  useEffect(() => {
    // eslint-disable-next-line react-hooks/set-state-in-effect -- drop what the timeline now has
    if (arrived > 0) setPending((p) => p.filter((x) => x.failed || !ownBodies.includes(x.body)));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [arrived]);

  const sendText = (msg: ChatSendText, thread: string | null) => {
    const key = nextKey.current++;
    setPending((p) => [...p, { key, body: msg.body, failed: false, thread }]);
    if (!thread) atBottom.current = true;
    send.mutate(msg, {
      onError: (err) => {
        setPending((p) => p.map((x) => (x.key === key ? { ...x, failed: true } : x)));
        toast.error(t("sendFailed", { error: err.message }));
      },
    });
  };

  /** The composer's message: the files first, then the text (which carries the answer, else the first file does). */
  const submit = (out: ComposerSend, target: SendTarget) => {
    const textReply = out.text ? target.replyTo : null;
    out.files.forEach((f, i) => {
      files.addFiles([f], { replyTo: !out.text && i === 0 ? target.replyTo : null, thread: target.thread });
    });
    if (out.text) {
      sendText({ ...out.text, reply_to: textReply, thread: target.thread, also_in_room: target.thread ? target.alsoInRoom : undefined }, target.thread);
    }
  };

  const sendVoice = (clip: VoiceClip, target: SendTarget) => {
    files.addFiles([clip.file], { replyTo: target.replyTo, thread: target.thread, voice: { waveform: clip.waveform, duration: clip.duration } });
  };

  const openThread = (m: ChatMessage) => {
    setActionsFor(null);
    setReplyTo(null);
    setProfile(null);
    setThreadRoot(m.event_id);
  };
  const startReply = (m: ChatMessage) => {
    setActionsFor(null);
    setReplyTo(m);
  };
  const actions = useMessageActions({ room, onReply: canReply ? startReply : null, onThread: canThread ? openThread : null });

  // Text selected in one message: quoted in the composer, as an answer to it where the chat has answers
  // (in the thread panel: in the thread's composer, which answers in the thread).
  const viewRef = useRef<HTMLDivElement>(null);
  const quoteSelection = (q: QuoteSelection) => {
    if (q.inThread) {
      threadComposer.current?.insertQuote(q.text);
      return;
    }
    const m = messages.find((x) => x.event_id === q.eventId);
    if (m && canReply) startReply(m);
    composer.current?.insertQuote(q.text);
  };
  const quoteButton = useQuoteSelection(viewRef, quoteSelection, { below: mobile });

  // A link to a message (or a saved one): load back until it is there, then show it.
  const focusId = useUiStore((s) => s.chatFocusEventId);
  const setFocus = useUiStore((s) => s.setChatFocus);
  const focusFound = !!focusId && all.some((m) => m.event_id === focusId);
  useEffect(() => {
    if (!focusId || timeline.isFetching) return;
    if (focusFound) {
      const target = all.find((m) => m.event_id === focusId);
      // A message in a thread shows in the thread's panel.
      // eslint-disable-next-line react-hooks/set-state-in-effect
      if (target?.thread_root) setThreadRoot(target.thread_root);
      requestAnimationFrame(() => {
        const el = document.querySelector(`[data-event-id="${CSS.escape(focusId)}"]`);
        if (el) {
          atBottom.current = false;
          el.scrollIntoView({ block: "center" });
          el.classList.add("ring-2", "ring-primary/50", "bg-primary/5");
          setTimeout(() => el.classList.remove("ring-2", "ring-primary/50", "bg-primary/5"), 2500);
        }
      });
      setFocus(null);
    } else if (timeline.data?.prev_available && back < FOCUS_MAX_BACK) {
      setBack((b) => b + FOCUS_STEP);
    } else if (timeline.data) {
      setFocus(null);
      toast(t("messageNotFound"));
    }
  }, [focusId, focusFound, all, timeline.isFetching, timeline.data, back, setFocus, setThreadRoot, t]);

  const dropProps = dropHandlers(files.setDragging, (f) => setStaged((s) => [...s, ...files.accept(f)]));

  const view = (
    <div ref={viewRef} className="relative flex min-h-0 min-w-0 flex-1">
      <section
        className="relative flex min-h-0 min-w-0 flex-1 flex-col"
        aria-label={roomTitle(room)}
        data-testid="chat-room-view"
        {...dropProps}
      >
        {files.dragging && (
          <div
            className="pointer-events-none absolute inset-2 z-10 flex items-center justify-center rounded-xl border-2 border-dashed border-primary bg-background/80 text-sm font-medium"
            data-testid="chat-drop-hint"
          >
            {t("dropFiles")}
          </div>
        )}
        <div className="flex items-center gap-2 border-b border-border px-3 py-2">
          {onBack && (
            <Button variant="ghost" size="icon" aria-label={t("back")} onClick={onBack}>
              <ChevronLeft className="size-5" />
            </Button>
          )}
          <RoomAvatar room={room} className="size-8" />
          <h2 className="min-w-0 truncate text-sm font-semibold">{roomTitle(room)}</h2>
          <NetworkBadge network={room.network} server={room.homeserver} />
          {timeline.data?.stale && (
            // The cached page is shown while the room loads from its homeserver.
            <span
              className="flex shrink-0 items-center gap-1 text-xs text-muted-foreground"
              role="status"
              data-testid="chat-updating"
              title={timeline.data.as_of ? t("updatingSince", { time: new Date(timeline.data.as_of).toLocaleString() }) : undefined}
            >
              <Loader2 className="size-3 animate-spin" aria-hidden />
              {t("updating")}
            </span>
          )}
          <RoomNotifyButton room={room} />
        </div>
        {room.account === "external" && (timeline.data?.utd ?? 0) > 0 && (
          <p className="border-b border-border bg-muted/40 px-3 py-1.5 text-xs text-muted-foreground" data-testid="chat-utd-hint">
            {t("utdHint")}
          </p>
        )}

        <div
          ref={scroller}
          onScroll={onScroll}
          // Room at the bottom for the typing line (TypingLine), which lies over it.
          className="min-h-0 flex-1 overflow-y-auto px-3 pb-6 pt-3"
          data-testid="chat-timeline"
          data-layout={layout}
        >
          {timeline.isLoading ? (
            <div className="flex justify-center p-6">
              <Loader2 className="size-5 animate-spin text-muted-foreground" />
            </div>
          ) : timeline.isError && !timeline.data ? (
            <p className="p-6 text-center text-sm text-destructive">{t("loadFailed")}</p>
          ) : (
            <div className="flex flex-col gap-1.5">
              {canLoadOlder ? (
                <div className="flex justify-center pb-2">
                  <Button variant="ghost" size="sm" onClick={loadOlder} disabled={timeline.isFetching}>
                    {loadingOlder && <Loader2 className="size-3.5 animate-spin" />}
                    {loadingOlder ? t("loadingOlder") : t("loadOlder")}
                  </Button>
                </div>
              ) : (
                messages.length > 0 && <p className="pb-2 text-center text-xs text-muted-foreground">{t("beginning")}</p>
              )}
              {messages.map((m, i) => {
                const prev = messages[i - 1];
                const newDay = !prev || dayKey(prev.ts) !== dayKey(m.ts);
                return (
                  <Fragment key={m.event_id}>
                    {newDay && (
                      <div className="py-1 text-center text-xs font-medium text-muted-foreground">{formatDayLabel(new Date(m.ts))}</div>
                    )}
                    <MessageRow
                      m={m}
                      prev={prev}
                      room={room}
                      layout={layout}
                      replies={Math.max(m.thread_replies ?? 0, threadReplies.get(m.event_id)?.length ?? 0)}
                      actionsOpen={!!m.event_id && actionsFor === m.event_id}
                      onActions={setActionsFor}
                      actions={actions}
                      mobile={mobile}
                    />
                  </Fragment>
                );
              })}
              <PendingRows
                pending={shownPending.filter((p) => !p.thread)}
                files={files.pending.filter((p) => !p.thread)}
                layout={layout}
                onDismiss={files.dismiss}
              />
            </div>
          )}
        </div>

        <TypingLine room={room.id} />
        <Composer
          ref={composer}
          room={room}
          placeholder={t("composerPlaceholder")}
          staged={staged}
          onStage={(f) => setStaged((s) => [...s, ...files.accept(f)])}
          onUnstage={(i) => setStaged((s) => s.filter((_, j) => j !== i))}
          replyTo={replyTo}
          onCancelReply={() => setReplyTo(null)}
          initialText={shareText}
          draftKey={chatDraftKey(room.id)}
          onEditLast={() => {
            const last = lastEditable(messages, room.features);
            if (last) actions.startEdit(last.event_id);
            return !!last;
          }}
          onSend={(out) => {
            submit(out, { replyTo: replyTo?.event_id ?? null, thread: null, alsoInRoom: false });
            setStaged([]);
            setReplyTo(null);
            setShareText(null);
          }}
          onVoice={(clip) => {
            sendVoice(clip, { replyTo: replyTo?.event_id ?? null, thread: null, alsoInRoom: false });
            setReplyTo(null);
          }}
        />
      </section>
      {root && (
        <ThreadPanel
          key={root.event_id}
          room={room}
          root={root}
          replies={threadReplies.get(root.event_id) ?? []}
          layout={layout}
          pending={shownPending.filter((p) => p.thread === root.event_id)}
          files={files.pending.filter((p) => p.thread === root.event_id)}
          onClose={() => setThreadRoot(null)}
          onSend={submit}
          onVoice={sendVoice}
          onDismissFile={files.dismiss}
          accept={files.accept}
          actions={actions}
          actionsFor={actionsFor}
          onActions={setActionsFor}
          composer={threadComposer}
          hidden={!!profile}
        />
      )}
      {profile && (
        <ChatProfilePanel
          key={profile.userId}
          room={room.id}
          target={profile}
          onClose={() => setProfile(null)}
          onOpenChat={onMention}
          onMention={senders.mention}
        />
      )}
      {actions.dialogs}
      {quoteButton}
    </div>
  );
  return (
    <MentionContext.Provider value={onMention}>
      <SenderContext.Provider value={senders}>
        <div className="flex min-h-0 min-w-0 flex-1 flex-col">
          {view}
          {actions.selectionBar}
        </div>
        {directDialog}
      </SenderContext.Provider>
    </MentionContext.Provider>
  );
}

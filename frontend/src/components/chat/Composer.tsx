"use client";

import { useEffect, useImperativeHandle, useMemo, useRef, useState, type KeyboardEvent, type ReactNode, type Ref } from "react";
import dynamic from "next/dynamic";
import {
  AtSign,
  Bold,
  Camera,
  Code,
  File as FileIcon,
  FolderOpen,
  Image as ImageIcon,
  Images,
  Italic,
  Link as LinkIcon,
  List,
  Loader2,
  ListOrdered,
  Mic,
  Paperclip,
  Plus,
  Quote,
  SendHorizontal,
  Smile,
  SquareCode,
  Strikethrough,
  Trash2,
  Type,
  Video,
  X,
} from "lucide-react";
import { toast } from "sonner";
import { useChatMemberSearch, useChatMembers, useResolveMentions, type ChatSendText } from "@/hooks/useChat";
import { Sheet } from "@/components/ui/Sheet";
import { DemoLocked, LOCKED_CLASS, useDemo } from "@/components/shared/DemoLocked";
import { useIsMobile } from "@/hooks/useIsMobile";
import { useFilesEnabled } from "@/hooks/useFiles";
import { immichImageForInserting, useImmichAccount } from "@/hooks/useImmich";
import { AttachFromFilesDialog, fileForChat } from "@/components/files/AttachFromFilesDialog";
import { isNativeApp } from "@/lib/nativeBridge";
import { useVoiceRecorder, voiceRecordingSupported, type VoiceClip } from "@/hooks/useVoiceRecorder";
import {
  allowedFormats,
  codeBlock,
  insertLink,
  mentionAt,
  prefixLines,
  quoteBlock,
  toMatrix,
  wrapSelection,
  type FormatKind,
  type Mention,
  type TextEdit,
} from "@/lib/chatFormat";
import { foldName, mentionMatches, roomTitle } from "@/lib/chat";
import { mentionTokens } from "@/lib/autoMention";
import { chatDraft, setChatDraft } from "@/lib/chatDrafts";
import { formatFileSize } from "@/lib/i18n/format";
import { useTranslations } from "@/lib/i18n";
import { useTypingNotice } from "@/hooks/useChatTyping";
import { cn } from "@/lib/utils";
import type { ChatMember, ChatMessage, ChatRoom } from "@/types/chat";
import { ChatAvatar } from "./ChatAvatar";
import { pastedFiles } from "./ChatFiles";
import { useShownLabel } from "./useShownLabel";
import { createPortal } from "react-dom";
import { caretRect, placeAboveSelection } from "@/lib/textareaCaret";

const EmojiPicker = dynamic(() => import("@/components/mail/EmojiPicker").then((m) => m.EmojiPicker), { ssr: false });

/** What the composer hands over: the text as a Matrix message, the staged files, a voice clip. */
export interface ComposerSend {
  text: ChatSendText | null;
  files: File[];
}

/** What a room can ask of its composer. */
export interface ComposerHandle {
  /** Put a mention of the person at the cursor (as one picked from the @ list) and focus the field. */
  insertMention: (userId: string, name: string) => void;
  /** Put `text` at the cursor as a quote (`> ` lines, then an empty line) on lines of its own and focus the field below it. */
  insertQuote: (text: string) => void;
}

const clock = (ms: number) => {
  const s = Math.floor(ms / 1000);
  return `${Math.floor(s / 60)}:${String(s % 60).padStart(2, "0")}`;
};

/** A round icon button of the composer. */
function ToolButton({
  label,
  onClick,
  disabled,
  active,
  children,
  className,
  testId,
  keepFocus = true,
}: {
  label: string;
  onClick: () => void;
  disabled?: boolean;
  active?: boolean;
  children: ReactNode;
  className?: string;
  testId?: string;
  /** Keep the text field's cursor (mousedown does not take the focus). */
  keepFocus?: boolean;
}) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      disabled={disabled}
      aria-pressed={active}
      data-testid={testId}
      onMouseDown={keepFocus ? (e) => e.preventDefault() : undefined}
      onClick={onClick}
      className={cn(
        "flex size-8 shrink-0 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground disabled:pointer-events-none disabled:opacity-40",
        active && "bg-accent text-foreground",
        className,
      )}
    >
      {children}
    </button>
  );
}

/** Whether the formatting bar is open ("Aa"), kept between visits. */
const FORMAT_BAR_KEY = "rave.chat.formatBar";
function readFormatBar(): boolean {
  try {
    return localStorage.getItem(FORMAT_BAR_KEY) === "1";
  } catch {
    return false;
  }
}

const FORMAT_BUTTONS: { kind: FormatKind; icon: typeof Bold }[] = [
  { kind: "bold", icon: Bold },
  { kind: "italic", icon: Italic },
  { kind: "strike", icon: Strikethrough },
  { kind: "code", icon: Code },
  { kind: "codeBlock", icon: SquareCode },
  { kind: "link", icon: LinkIcon },
  { kind: "bulletList", icon: List },
  { kind: "numberedList", icon: ListOrdered },
  { kind: "quote", icon: Quote },
];

function applyFormat(kind: FormatKind, text: string, start: number, end: number): TextEdit {
  switch (kind) {
    case "bold":
      return wrapSelection(text, start, end, "*");
    case "italic":
      return wrapSelection(text, start, end, "_");
    case "strike":
      return wrapSelection(text, start, end, "~");
    case "code":
      return wrapSelection(text, start, end, "`");
    case "codeBlock":
      return codeBlock(text, start, end);
    case "link":
      return insertLink(text, start, end);
    case "bulletList":
      return prefixLines(text, start, end, () => "- ");
    case "numberedList":
      return prefixLines(text, start, end, (n) => `${n}. `);
    case "quote":
      return prefixLines(text, start, end, () => "> ");
    default:
      return { text, start, end };
  }
}

/** The floating bar's size, for placing it before it is drawn. */
const FLOAT_BUTTON = 32;
const FLOAT_HEIGHT = 40;

/**
 * The formatting buttons over selected text (as Element and Slack show them): only what the room
 * takes; mousedown does not take the focus, so the selection stays and the button applies to it.
 */
function SelectionFormatBar({
  pos,
  kinds,
  onFormat,
}: {
  pos: { left: number; top: number };
  kinds: FormatKind[];
  onFormat: (kind: FormatKind) => void;
}) {
  const t = useTranslations("chat");
  if (typeof document === "undefined") return null;
  return createPortal(
    <div
      role="toolbar"
      aria-label={t("formatting")}
      data-testid="chat-selection-format-bar"
      style={{ left: pos.left, top: pos.top }}
      className="fixed z-[70] flex items-center gap-0.5 rounded-lg border border-border bg-popover p-1 shadow-lg"
    >
      {FORMAT_BUTTONS.filter((b) => kinds.includes(b.kind)).map(({ kind, icon: Icon }) => (
        <ToolButton key={kind} label={t(`format.${kind}`)} onClick={() => onFormat(kind)} testId={`chat-selection-format-${kind}`}>
          <Icon className="size-4" />
        </ToolButton>
      ))}
    </div>,
    document.body,
  );
}

/** The members matching a typed @-query. */
function MentionList({
  members,
  loading,
  active,
  onPick,
  onHover,
}: {
  members: ChatMember[];
  loading: boolean;
  active: number;
  onPick: (m: ChatMember) => void;
  onHover: (i: number) => void;
}) {
  const t = useTranslations("chat");
  return (
    <div
      role="listbox"
      aria-label={t("mention")}
      data-testid="chat-mention-list"
      className="absolute bottom-full left-2 z-30 mb-1 max-h-64 w-72 max-w-[calc(100%-1rem)] overflow-y-auto rounded-lg border border-border bg-popover p-1 shadow-lg"
    >
      {members.length === 0 ? (
        <p className="px-2 py-1.5 text-xs text-muted-foreground">{loading ? t("membersLoading") : t("noMembers")}</p>
      ) : (
        members.map((m, i) => (
          <button
            key={m.user_id}
            type="button"
            role="option"
            aria-selected={i === active}
            onMouseDown={(e) => e.preventDefault()}
            onMouseEnter={() => onHover(i)}
            onClick={() => onPick(m)}
            className={cn("flex w-full min-w-0 items-center gap-2 rounded px-2 py-1 text-left", i === active && "bg-accent")}
          >
            <ChatAvatar avatar={m.avatar} name={m.name} seed={m.user_id} thumb={48} className="size-6 text-[11px]" />
            <span className="flex min-w-0 flex-1 flex-col">
              <span className="w-full truncate text-sm">{m.name}</span>
              <span className="w-full truncate text-[11px] text-muted-foreground">{m.user_id}</span>
            </span>
          </button>
        ))
      )}
    </div>
  );
}

/**
 * "+": the camera, a picture or video, a recording, a file. A sheet from the
 * bottom on a phone, a menu on a computer. With Files on (and an Immich
 * account connected whose key may download), a file can come from there
 * too (`onPickFrom`).
 */
function AddSheet({
  mobile,
  onClose,
  onFiles,
  onRecordAudio,
  canRecord,
  sources,
  onPickFrom,
}: {
  mobile: boolean;
  onClose: () => void;
  onFiles: (files: File[]) => void;
  onRecordAudio: () => void;
  canRecord: boolean;
  sources: { files: boolean; immich: boolean };
  onPickFrom: (source: "files" | "immich") => void;
}) {
  const t = useTranslations("chat");
  const camera = useRef<HTMLInputElement>(null);
  const videoCam = useRef<HTMLInputElement>(null);
  const gallery = useRef<HTMLInputElement>(null);
  const any = useRef<HTMLInputElement>(null);
  const recorderApp = useRef<HTMLInputElement>(null);
  const root = useRef<HTMLDivElement>(null);

  // The desktop popover closes on Escape and a click elsewhere (the phone's
  // sheet does that itself).
  useEffect(() => {
    if (mobile) return;
    const onKey = (e: globalThis.KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    const onDown = (e: MouseEvent) => {
      if (root.current && !root.current.contains(e.target as Node)) onClose();
    };
    document.addEventListener("keydown", onKey);
    document.addEventListener("mousedown", onDown);
    return () => {
      document.removeEventListener("keydown", onKey);
      document.removeEventListener("mousedown", onDown);
    };
  }, [mobile, onClose]);

  const input = (ref: React.RefObject<HTMLInputElement | null>, testId: string, props: React.InputHTMLAttributes<HTMLInputElement>) => (
    <input
      ref={ref}
      type="file"
      hidden
      data-testid={testId}
      {...props}
      onChange={(e) => {
        const files = Array.from(e.target.files ?? []);
        e.target.value = "";
        if (files.length) onFiles(files);
        onClose();
      }}
    />
  );

  const row = (icon: ReactNode, label: string, onClick: () => void, testId: string, disabled = false) => (
    <button
      type="button"
      data-testid={testId}
      disabled={disabled}
      onClick={onClick}
      className="flex w-full items-center gap-3 rounded-md px-3 py-2.5 text-left text-sm hover:bg-accent disabled:opacity-40"
    >
      <span className="flex size-8 items-center justify-center rounded-full bg-muted text-foreground">{icon}</span>
      {label}
    </button>
  );

  const content = (
    <>
      <p className="px-3 pb-1 pt-1 text-xs font-semibold text-muted-foreground">{t("photosVideos")}</p>
      <div className="grid grid-cols-3 gap-2 px-2 pb-2">
        <button
          type="button"
          data-testid="chat-add-camera"
          onClick={() => camera.current?.click()}
          className="flex aspect-square flex-col items-center justify-center gap-1 rounded-lg bg-muted text-xs hover:bg-accent"
        >
          <Camera className="size-6" aria-hidden />
          {t("camera")}
        </button>
        <button
          type="button"
          data-testid="chat-add-gallery"
          onClick={() => gallery.current?.click()}
          className="col-span-2 flex flex-col items-center justify-center gap-1 rounded-lg bg-muted text-xs hover:bg-accent"
        >
          <ImageIcon className="size-6" aria-hidden />
          {t("choosePhoto")}
        </button>
      </div>
      <div className="border-t border-border pt-1">
        {row(<Mic className="size-4" />, t("recordAudio"), () => {
          // Without recording here (the Android app), the phone's sound recorder.
          if (!canRecord) {
            recorderApp.current?.click();
            return;
          }
          onClose();
          onRecordAudio();
        }, "chat-add-audio")}
        {row(<Video className="size-4" />, t("recordVideo"), () => videoCam.current?.click(), "chat-add-video")}
        {row(<Paperclip className="size-4" />, t("uploadFile"), () => any.current?.click(), "chat-add-file")}
        {sources.files && row(<FolderOpen className="size-4" />, t("fromFiles"), () => onPickFrom("files"), "chat-add-from-files")}
        {sources.immich && row(<Images className="size-4" />, t("fromImmich"), () => onPickFrom("immich"), "chat-add-from-immich")}
      </div>
      {input(camera, "chat-camera-input", { accept: "image/*", capture: "environment" })}
      {input(videoCam, "chat-video-input", { accept: "video/*", capture: "user" })}
      {input(gallery, "chat-gallery-input", { accept: "image/*,video/*", multiple: true })}
      {input(any, "chat-file-input", { multiple: true })}
      {input(recorderApp, "chat-audio-input", { accept: "audio/*", capture: "user" })}
    </>
  );

  // Phones: a modal sheet from the bottom (focus kept in it, Escape, tap outside).
  if (mobile) {
    return (
      <Sheet title={t("addMenu")} onClose={onClose} testId="chat-add-sheet" className="p-2 pt-0">
        {content}
      </Sheet>
    );
  }
  return (
    <div
      ref={root}
      role="dialog"
      aria-label={t("addMenu")}
      data-testid="chat-add-sheet"
      className="absolute bottom-full left-2 z-50 mb-2 w-80 rounded-xl border border-border bg-popover p-2 shadow-xl"
    >
      {content}
    </div>
  );
}

/** Recording a voice message: time, live levels, throw away or send. */
function RecordingBar({ elapsed, levels, onCancel, onSend }: { elapsed: number; levels: number[]; onCancel: () => void; onSend: () => void }) {
  const t = useTranslations("chat");
  return (
    <div className="flex items-center gap-2 px-2 py-1.5" data-testid="chat-recording">
      <ToolButton label={t("cancelRecording")} onClick={onCancel} keepFocus={false}>
        <Trash2 className="size-4" />
      </ToolButton>
      <span className="size-2.5 shrink-0 animate-pulse rounded-full bg-red-500" aria-hidden />
      <span className="w-12 shrink-0 text-sm tabular-nums" aria-live="off">
        {clock(elapsed)}
      </span>
      <span className="sr-only">{t("recording")}</span>
      <div className="flex h-6 min-w-0 flex-1 items-center gap-[2px] overflow-hidden" aria-hidden>
        {levels.map((l, i) => (
          <span key={i} className="w-[3px] shrink-0 rounded-full bg-primary/70" style={{ height: `${Math.max(8, Math.min(100, l * 300))}%` }} />
        ))}
      </div>
      <button
        type="button"
        aria-label={t("sendRecording")}
        title={t("sendRecording")}
        onClick={onSend}
        className="flex size-9 shrink-0 items-center justify-center rounded-full bg-primary text-primary-foreground"
      >
        <SendHorizontal className="size-4" />
      </button>
    </div>
  );
}

/**
 * The chat composer, Slack-style: on a phone a "+" and one line until it is
 * used; then a growing text field with a toolbar ("+" for the camera,
 * pictures, recordings and files; Aa for formatting; emoji; @ to mention;
 * send). On a computer it is always open; Enter sends, Shift+Enter is a new
 * line (on a phone Enter is a new line). Formatting a network does not take
 * is greyed out (its room features).
 */
export function Composer({
  room,
  placeholder,
  onSend,
  onVoice,
  staged,
  onStage,
  onUnstage,
  replyTo,
  onCancelReply,
  thread,
  initialText,
  initialMentions,
  draftKey,
  autoFocus,
  edit: editMode,
  onEditLast,
  testId = "chat-composer",
  ref,
}: {
  room: ChatRoom;
  placeholder: string;
  onSend: (send: ComposerSend) => void;
  onVoice: (clip: VoiceClip) => void;
  staged: File[];
  onStage: (files: File[]) => void;
  onUnstage: (index: number) => void;
  replyTo?: ChatMessage | null;
  onCancelReply?: () => void;
  /** A thread's composer: offers "Also send to the room". */
  thread?: { alsoInRoom: boolean; setAlsoInRoom: (on: boolean) => void } | null;
  /** Text to start with (a share); taken when it changes. */
  initialText?: string | null;
  /** The people the initial text mentions (an edited message's). */
  initialMentions?: Mention[];
  /** Keeps what is being written under this key (lib/chatDrafts), so it is back after switching away. */
  draftKey?: string;
  autoFocus?: boolean;
  /** Editing a message in its place: Cancel and Save instead of files and send; Esc cancels. */
  edit?: { onCancel: () => void } | null;
  /** Up arrow in the empty field: edit the user's last message (true: it will be). */
  onEditLast?: () => boolean;
  testId?: string;
  ref?: Ref<ComposerHandle>;
}) {
  const t = useTranslations("chat");
  // The public demo refuses uploads (pictures, files, voice): the buttons stay, locked.
  const demo = useDemo();
  const tDemo = useTranslations("demo");
  const labelOf = useShownLabel();
  const mobile = useIsMobile();
  const allowed = useMemo(() => allowedFormats(room.features), [room.features]);
  const [text, setText] = useState(() => initialText ?? (draftKey ? chatDraft(draftKey)?.text : undefined) ?? "");
  const [mentions, setMentions] = useState<Mention[]>(
    () => initialMentions ?? (draftKey && !initialText ? chatDraft(draftKey)?.mentions : undefined) ?? [],
  );
  useEffect(() => {
    if (draftKey) setChatDraft(draftKey, { text, mentions });
  }, [draftKey, text, mentions]);
  // "Typing…" for the others in the room (not while editing a message).
  const typingNotice = useTypingNotice(room.id, text, !editMode);
  const [focused, setFocused] = useState(false);
  const [formatBar, setFormatBarState] = useState(readFormatBar);
  const setFormatBar = (f: (open: boolean) => boolean) =>
    setFormatBarState((open) => {
      const next = f(open);
      try {
        localStorage.setItem(FORMAT_BAR_KEY, next ? "1" : "0");
      } catch {
        // Storage off (private mode): the choice lasts this page only.
      }
      return next;
    });
  const [emojiOpen, setEmojiOpen] = useState(false);
  const [addOpen, setAddOpen] = useState(false);
  // "+" → From Files / From Immich: picked there, fetched, then staged as a file from the computer.
  const filesOn = useFilesEnabled();
  const immichAccount = useImmichAccount();
  const sources = useMemo(
    () => ({ files: filesOn, immich: immichAccount.available && !!immichAccount.data?.account?.can_download }),
    [filesOn, immichAccount.available, immichAccount.data],
  );
  const [pickingFrom, setPickingFrom] = useState<"files" | "immich" | null>(null);
  const [fetching, setFetching] = useState(false);
  const [cursor, setCursor] = useState(0);
  const [mentionIdx, setMentionIdx] = useState(0);
  const [mentionDismissed, setMentionDismissed] = useState<number | null>(null);
  // The floating bar over selected text: where it goes, and a selection Esc closed it for.
  const [selBar, setSelBar] = useState<{ left: number; top: number } | null>(null);
  const [selDismissed, setSelDismissed] = useState<string | null>(null);
  const area = useRef<HTMLTextAreaElement>(null);
  const emojiAnchor = useRef<HTMLSpanElement>(null);
  const recorder = useVoiceRecorder();
  // The Android app's WebView gets no microphone: its "Record an audio clip" opens a recorder app.
  const canRecord = voiceRecordingSupported() && !isNativeApp();

  // A share brings its text.
  const [lastInitial, setLastInitial] = useState(initialText);
  if (initialText !== lastInitial) {
    setLastInitial(initialText);
    if (initialText) setText(initialText);
  }

  useEffect(() => {
    if (autoFocus || replyTo) area.current?.focus();
  }, [autoFocus, replyTo]);

  const expanded = !mobile || focused || text !== "" || staged.length > 0 || formatBar || emojiOpen || !!replyTo || !!thread || !!editMode;
  // As in Slack: "Aa" opens the formatting bar (remembered between visits);
  // while it is closed, selected text gets the floating bar instead.
  const showFormatBar = formatBar;

  const typing = mentionAt(text, cursor);
  const mentionOpen = !!typing && focused && mentionDismissed !== typing.start;
  // Members load as soon as an @ is typed or pasted: a typed name becomes a mention on send.
  const members = useChatMembers(room.id, mentionOpen || /(^|\s)@[^\s@]/u.test(text));
  const resolveMentions = useResolveMentions(room.id);
  const query = typing ? foldName(typing.query) : "";
  // A room with more members than the server lists at once: it searches them too.
  const searched = useChatMemberSearch(room.id, query, mentionOpen && members.data?.truncated === true);
  const matches = useMemo(
    () => (typing ? mentionMatches(members.data?.members ?? [], searched.data ?? [], query) : []),
    [members.data, searched.data, typing, query],
  );

  /** Change the text and put the selection where the edit says (after React has rendered it). */
  const edit = (e: TextEdit) => {
    setText(e.text);
    setCursor(e.end);
    requestAnimationFrame(() => {
      const el = area.current;
      if (!el) return;
      el.focus();
      el.setSelectionRange(e.start, e.end);
    });
  };

  const insert = (s: string) => {
    const el = area.current;
    const start = el?.selectionStart ?? text.length;
    const end = el?.selectionEnd ?? text.length;
    const at = start + s.length;
    edit({ text: text.slice(0, start) + s + text.slice(end), start: at, end: at });
  };

  const pickMention = (m: ChatMember) => {
    if (!typing) return;
    const name = m.name || m.user_id;
    const token = `@${name} `;
    const next = text.slice(0, typing.start) + token + text.slice(cursor);
    setMentions((list) => (list.some((x) => x.userId === m.user_id) ? list : [...list, { userId: m.user_id, name }]));
    setMentionIdx(0);
    const at = typing.start + token.length;
    edit({ text: next, start: at, end: at });
  };

  // A click on a sender's name: their mention where the cursor was, with a space before it when needed.
  useImperativeHandle(ref, () => ({
    insertMention: (userId: string, name: string) => {
      const el = area.current;
      const start = el?.selectionStart ?? text.length;
      const end = el?.selectionEnd ?? text.length;
      const before = text.slice(0, start);
      const label = name || userId;
      const after = text.slice(end);
      const token = `${before !== "" && !/\s$/.test(before) ? " " : ""}@${label}${/^\s/.test(after) ? "" : " "}`;
      setMentions((list) => (list.some((x) => x.userId === userId) ? list : [...list, { userId, name: label }]));
      // After the space that follows it (the one typed, or the one already there).
      const at = start + token.length + (/^\s/.test(after) ? 1 : 0);
      edit({ text: before + token + after, start: at, end: at });
    },
    insertQuote: (quoted: string) => {
      const block = quoteBlock(quoted);
      if (!block) return;
      const el = area.current;
      const start = el?.selectionStart ?? text.length;
      const end = el?.selectionEnd ?? text.length;
      const before = text.slice(0, start);
      const inserted = `${before === "" || before.endsWith("\n") ? "" : "\n"}${block}\n\n`;
      const at = start + inserted.length;
      edit({ text: before + inserted + text.slice(end).replace(/^\n+/, ""), start: at, end: at });
    },
  }));

  const format = (kind: FormatKind) => {
    const el = area.current;
    edit(applyFormat(kind, text, el?.selectionStart ?? text.length, el?.selectionEnd ?? text.length));
  };

  const reset = () => {
    setText("");
    setMentions([]);
    setCursor(0);
  };

  const canSend = text.trim() !== "" || (!editMode && staged.length > 0);

  const submit = () => {
    if (!canSend) return;
    const files = staged;
    const send = (typed: string, picked: Mention[]) => {
      const out = typed.trim() ? toMatrix(typed, { allowed, mentions: picked }) : null;
      onSend({
        text: out ? { body: out.body, formatted: out.formatted, plain: out.formatted === null, mentions: out.mentions } : null,
        files,
      });
    };
    // Names typed or pasted as "@Name" (not picked from the list) that name one member: mentions too.
    if (text.trim() && mentionTokens(text, mentions).length > 0) {
      void resolveMentions(text, mentions).then((r) => send(r.text, r.mentions));
    } else {
      send(text, mentions);
    }
    reset();
  };

  /** Show, move or hide the floating bar for the field's selection. */
  const trackSelection = (dismissed: string | null = selDismissed) => {
    const el = area.current;
    const kinds = FORMAT_BUTTONS.filter((b) => allowed.has(b.kind));
    if (!el || formatBar || kinds.length === 0 || document.activeElement !== el || el.selectionStart === el.selectionEnd) {
      setSelBar(null);
      return;
    }
    if (dismissed === `${el.selectionStart}-${el.selectionEnd}`) {
      setSelBar(null);
      return;
    }
    const anchor = caretRect(el, el.selectionStart);
    const size = { width: kinds.length * (FLOAT_BUTTON + 2) + 10, height: FLOAT_HEIGHT };
    setSelBar(placeAboveSelection(anchor, size, { width: window.innerWidth, height: window.innerHeight }));
  };

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    if (mentionOpen && matches.length > 0) {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        setMentionIdx((i) => (i + (e.key === "ArrowDown" ? 1 : matches.length - 1)) % matches.length);
        return;
      }
      if (e.key === "Enter" || e.key === "Tab") {
        e.preventDefault();
        pickMention(matches[Math.min(mentionIdx, matches.length - 1)]);
        return;
      }
    }
    if (e.key === "Escape") {
      if (mentionOpen && typing) {
        e.preventDefault();
        setMentionDismissed(typing.start);
        return;
      }
      if (selBar) {
        e.preventDefault();
        const el = e.currentTarget;
        setSelDismissed(`${el.selectionStart}-${el.selectionEnd}`);
        setSelBar(null);
        return;
      }
      if (replyTo && onCancelReply) {
        e.preventDefault();
        onCancelReply();
        return;
      }
      if (editMode) {
        e.preventDefault();
        editMode.onCancel();
        return;
      }
    }
    if (e.key === "ArrowUp" && onEditLast && text === "" && !e.shiftKey && !e.altKey && !e.ctrlKey && !e.metaKey && onEditLast()) {
      e.preventDefault();
      return;
    }
    if (e.key === "Enter" && !e.shiftKey && !e.nativeEvent.isComposing && (!mobile || !!editMode)) {
      e.preventDefault();
      submit();
      return;
    }
    // Shortcuts for the marks (Ctrl/Cmd + B, I, Shift+X, E).
    if ((e.ctrlKey || e.metaKey) && !e.altKey) {
      const k = e.key.toLowerCase();
      const kind: FormatKind | null = k === "b" ? "bold" : k === "i" ? "italic" : k === "e" ? "code" : k === "x" && e.shiftKey ? "strike" : null;
      if (kind && allowed.has(kind)) {
        e.preventDefault();
        format(kind);
      }
    }
  };

  const startRecording = () => {
    recorder.start().catch((err: unknown) => {
      toast.error(t("micUnavailable", { error: err instanceof Error ? err.message : String(err) }));
    });
  };

  /** What was picked in Files or Immich: fetched one by one, then staged together (a failure names the file). */
  const stageFetched = async (loads: { name: string; load: () => Promise<File> }[]) => {
    setPickingFrom(null);
    setFetching(true);
    const got: File[] = [];
    try {
      for (const { name, load } of loads) {
        try {
          got.push(await load());
        } catch (err) {
          toast.error(t("addFromFailed", { name, error: err instanceof Error ? err.message : String(err) }));
        }
      }
    } finally {
      setFetching(false);
    }
    if (got.length) onStage(got);
  };

  const sendRecording = async () => {
    const clip = await recorder.stop();
    if (clip) onVoice(clip);
  };

  const anyFormat = FORMAT_BUTTONS.some((b) => allowed.has(b.kind));
  const floatKinds = FORMAT_BUTTONS.filter((b) => allowed.has(b.kind)).map((b) => b.kind);
  const replyName = replyTo ? (replyTo.own ? t("you") : replyTo.sender_name || replyTo.sender) : "";
  const replyText = replyTo ? (labelOf(replyTo) ?? replyTo.body ?? "") : "";

  if (recorder.state === "recording") {
    return (
      <div className="relative border-t border-border" data-testid={testId}>
        <RecordingBar elapsed={recorder.elapsed} levels={recorder.levels} onCancel={recorder.cancel} onSend={() => void sendRecording()} />
      </div>
    );
  }

  // In the demo: drawn as the tool buttons, but a click only says why not.
  const lockedTool = (label: string, testId: string, icon: ReactNode, className?: string) => (
    <DemoLocked reason="lockedUploads" note="popover" side="top" align="start">
      {(locked) => (
        <button
          type="button"
          aria-label={label}
          title={label}
          data-testid={testId}
          {...locked}
          className={cn("flex size-8 shrink-0 items-center justify-center rounded-md text-muted-foreground", LOCKED_CLASS, className)}
        >
          {icon}
        </button>
      )}
    </DemoLocked>
  );
  const plusButton = demo ? lockedTool(t("addMenu"), "chat-add", <Plus className="size-4" />, cn(!expanded && "rounded-full bg-muted")) : (
    <ToolButton label={t("addMenu")} onClick={() => setAddOpen((o) => !o)} active={addOpen} disabled={fetching} testId="chat-add" keepFocus={false}
      className={cn(!expanded && "rounded-full bg-muted")}>
      {fetching ? <Loader2 className="size-4 animate-spin" /> : <Plus className="size-4" />}
    </ToolButton>
  );
  const micButton = demo ? lockedTool(t("recordVoice"), "chat-mic", <Mic className="size-4" />) : (
    <ToolButton label={t("recordVoice")} onClick={startRecording} disabled={recorder.state === "starting"} testId="chat-mic" keepFocus={false}>
      <Mic className="size-4" />
    </ToolButton>
  );

  return (
    <div
      className={cn("relative bg-background", editMode ? "rounded-lg border border-border shadow-sm" : "border-t border-border")}
      data-testid={testId}
      data-expanded={expanded}
    >
      {addOpen && !editMode && (
        <AddSheet
          mobile={mobile}
          onClose={() => setAddOpen(false)}
          onFiles={onStage}
          onRecordAudio={startRecording}
          canRecord={canRecord}
          sources={sources}
          onPickFrom={(source) => {
            setAddOpen(false);
            setPickingFrom(source);
          }}
        />
      )}
      {pickingFrom && (
        <AttachFromFilesDialog
          mode="chat"
          tab={pickingFrom}
          filesTab={sources.files}
          onAttach={(entries) => void stageFetched(entries.map((e) => ({ name: e.name, load: () => fileForChat(e) })))}
          onAttachImmich={
            sources.immich ? (assets) => void stageFetched(assets.map((a) => ({ name: a.filename, load: () => immichImageForInserting(a) }))) : undefined
          }
          onClose={() => setPickingFrom(null)}
        />
      )}
      {selBar && !formatBar && !mentionOpen && <SelectionFormatBar pos={selBar} kinds={floatKinds} onFormat={format} />}
      {mentionOpen && <MentionList members={matches} loading={members.isLoading || searched.isFetching} active={Math.min(mentionIdx, Math.max(0, matches.length - 1))} onPick={pickMention} onHover={setMentionIdx} />}

      {replyTo && (
        <div className="mx-2 mt-2 flex items-start gap-2 rounded-md border-l-2 border-primary bg-muted/60 px-2 py-1 text-xs" data-testid="chat-reply-preview">
          <div className="min-w-0 flex-1">
            <div className="font-medium">{t("replyingTo", { name: replyName })}</div>
            <div className="truncate text-muted-foreground">{replyText}</div>
          </div>
          <button type="button" aria-label={t("cancelReply")} title={t("cancelReply")} onClick={onCancelReply} className="rounded p-0.5 hover:bg-accent">
            <X className="size-3.5" />
          </button>
        </div>
      )}

      {staged.length > 0 && (
        <div className="flex flex-wrap gap-1.5 px-2 pt-2" data-testid="chat-staged">
          {staged.map((f, i) => (
            <span key={`${f.name}-${i}`} className="flex max-w-full items-center gap-1.5 rounded-md border border-border bg-muted/50 py-1 pl-2 pr-1 text-xs">
              <FileIcon className="size-3.5 shrink-0 opacity-70" aria-hidden />
              <span className="min-w-0 truncate">{f.name}</span>
              <span className="shrink-0 text-muted-foreground">{formatFileSize(f.size)}</span>
              <button type="button" aria-label={t("removeFile", { name: f.name })} onClick={() => onUnstage(i)} className="rounded p-0.5 hover:bg-accent">
                <X className="size-3" />
              </button>
            </span>
          ))}
        </div>
      )}

      {expanded && showFormatBar && anyFormat && (
        <div className="flex items-center gap-0.5 overflow-x-auto px-2 pt-1.5" role="toolbar" aria-label={t("formatting")} data-testid="chat-format-bar">
          {FORMAT_BUTTONS.map(({ kind, icon: Icon }) => (
            <ToolButton
              key={kind}
              label={allowed.has(kind) ? t(`format.${kind}`) : t("formatUnsupported", { format: t(`format.${kind}`) })}
              onClick={() => format(kind)}
              disabled={!allowed.has(kind)}
              testId={`chat-format-${kind}`}
            >
              <Icon className="size-4" />
            </ToolButton>
          ))}
        </div>
      )}

      <div className={cn("flex gap-1.5 px-2", expanded ? "items-end pt-2" : "items-center py-2")}>
        {!expanded && plusButton}
        <textarea
          ref={area}
          value={text}
          onChange={(e) => {
            setText(e.target.value);
            setCursor(e.target.selectionStart ?? e.target.value.length);
            setMentionIdx(0);
          }}
          onSelect={(e) => {
            setCursor(e.currentTarget.selectionStart ?? 0);
            trackSelection();
          }}
          onMouseUp={() => trackSelection()}
          onKeyUp={(e) => {
            if (e.key !== "Escape") trackSelection();
          }}
          onKeyDown={onKeyDown}
          onPaste={(e) => {
            const files = pastedFiles(e);
            if (files && demo) toast.error(tDemo("lockedUploads"));
            else if (files) onStage(files);
          }}
          onFocus={() => setFocused(true)}
          onBlur={() => {
            setFocused(false);
            setSelBar(null);
            typingNotice.stop();
          }}
          rows={1}
          placeholder={placeholder}
          aria-label={placeholder}
          className={cn(
            "min-w-0 flex-1 resize-none bg-background text-sm [field-sizing:content] focus:outline-none",
            expanded
              ? "max-h-48 min-h-9 rounded-md border border-border px-3 py-2 focus:ring-2 focus:ring-primary/50"
              : "max-h-9 min-h-9 rounded-full border border-border px-4 py-2",
          )}
        />
        {!expanded && canRecord && micButton}
      </div>

      {expanded && (
        <div className="flex items-center gap-0.5 px-2 pb-2 pt-1" data-testid="chat-toolbar">
          {!editMode && plusButton}
          <ToolButton
            label={t("formatting")}
            onClick={() => {
              setSelBar(null);
              setFormatBar((o) => !o);
            }}
            active={formatBar}
            disabled={!anyFormat}
            testId="chat-format-toggle"
          >
            <Type className="size-4" />
          </ToolButton>
          <span ref={emojiAnchor} className="inline-flex">
            <ToolButton label={t("emoji")} onClick={() => setEmojiOpen((o) => !o)} active={emojiOpen} testId="chat-emoji">
              <Smile className="size-4" />
            </ToolButton>
          </span>
          {emojiOpen && <EmojiPicker anchor={emojiAnchor} prefer="above" onPick={(emoji) => insert(emoji)} onClose={() => setEmojiOpen(false)} />}
          <ToolButton
            label={t("mention")}
            testId="chat-mention"
            onClick={() => {
              const el = area.current;
              const at = el?.selectionStart ?? text.length;
              insert(at > 0 && !/\s/.test(text[at - 1]) ? " @" : "@");
              setMentionDismissed(null);
            }}
          >
            <AtSign className="size-4" />
          </ToolButton>
          {thread && (
            <label className="ml-2 flex min-w-0 cursor-pointer items-center gap-1.5 text-xs text-muted-foreground" data-testid="chat-also-in-room">
              <input type="checkbox" checked={thread.alsoInRoom} onChange={(e) => thread.setAlsoInRoom(e.target.checked)} className="size-3.5" />
              <span className="truncate">{t("alsoSendToRoom", { room: roomTitle(room) })}</span>
            </label>
          )}
          <span className="flex-1" />
          {editMode && (
            <>
              <button
                type="button"
                onMouseDown={(e) => e.preventDefault()}
                onClick={editMode.onCancel}
                data-testid="chat-edit-cancel"
                className="h-8 rounded-md border border-border px-3 text-sm font-medium hover:bg-accent"
              >
                {t("cancel")}
              </button>
              <button
                type="button"
                disabled={!canSend}
                onMouseDown={(e) => e.preventDefault()}
                onClick={submit}
                data-testid="chat-edit-save"
                className="ml-1.5 h-8 rounded-md bg-primary px-3 text-sm font-medium text-primary-foreground disabled:bg-muted disabled:text-muted-foreground"
              >
                {t("save")}
              </button>
            </>
          )}
          {!editMode && canRecord && micButton}
          {!editMode && (
          <button
            type="button"
            aria-label={t("send")}
            title={t("send")}
            disabled={!canSend}
            onMouseDown={(e) => e.preventDefault()}
            onClick={submit}
            data-testid="chat-send"
            className="flex size-8 shrink-0 items-center justify-center rounded-md bg-primary text-primary-foreground transition-opacity disabled:bg-muted disabled:text-muted-foreground"
          >
            <SendHorizontal className="size-4" />
          </button>
          )}
        </div>
      )}
    </div>
  );
}

"use client";

import { type ReactNode, useCallback, useMemo, useState } from "react";
import { Bot, File as FileIcon, History, Lock, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { cn } from "@/lib/utils";
import { ChatAvatar } from "@/components/chat/ChatAvatar";
import { ChatMediaView } from "@/components/chat/ChatMedia";
import { Composer, type ComposerSend } from "@/components/chat/Composer";
import { useChatFiles } from "@/components/chat/ChatFiles";
import { MessageBody } from "@/components/chat/MessageBody";
import { useBoard } from "@/hooks/useTasks";
import {
  useAddTaskComment,
  useBoardNotify,
  useCardHistory,
  useCardThread,
  useDeleteTaskComment,
  useSetBoardNotify,
  useTaskComments,
  type BoardNotifyLevel,
  type CardHistoryEntry,
  type TaskComment,
} from "@/hooks/useTaskComments";
import { errorMessage } from "@/lib/apiErrors";
import { chatMediaUrl } from "@/lib/chatMedia";
import { formatDateTime, formatFileSize } from "@/lib/i18n/format";
import { useTranslations } from "@/lib/i18n";
import type { VoiceClip } from "@/hooks/useVoiceRecorder";
import type { ChatRoom } from "@/types/chat";
import { CardRefText } from "./CardMarks";
import type { Task, TaskList } from "@/types/task";
import { useAssignable } from "./Assignees";
import { useColumnName } from "./BoardView";

type Item = { kind: "comment"; ts: number; c: TaskComment } | { kind: "history"; ts: number; h: CardHistoryEntry };

/** The board's room as the chat composer and its file sending need it. */
function boardRoom(room: string, list: TaskList | undefined): ChatRoom {
  return {
    id: room,
    name: list?.name ?? null,
    network: null,
    is_group: true,
    direct: false,
    unread: 0,
    notifications: 0,
    ts: null,
    last: null,
    avatar: null,
    features: null,
    account: list?.shared?.account,
  };
}

/**
 * The sentence for a card's history entry ("Anna moved it to Review"), as
 * the card's *All* and the board's activity log show it.
 */
export function useHistoryText(list: TaskList | undefined): (h: CardHistoryEntry) => string {
  const t = useTranslations("tasks.comments");
  const assignable = useAssignable(list);
  const { data: board } = useBoard(list?.id ?? null);
  const columnName = useColumnName();
  return useCallback(
    (h: CardHistoryEntry) => {
      const who = h.sender_name || assignable.names.get(h.sender) || h.sender;
      const column = (id: string | undefined, name: string | null | undefined) => {
        const c = board?.columns.find((x) => x.id === id);
        return c ? columnName(c) : (name ?? id ?? "");
      };
      const people = (ids: string[] | undefined) => (ids ?? []).map((id) => assignable.names.get(id) ?? id).join(", ");
      switch (h.action) {
        case "created":
          return t("history.created", { name: who });
        case "deleted":
          return t("history.deleted", { name: who });
        case "title":
          return t("history.title", { name: who, title: typeof h.to === "string" ? h.to : "" });
        case "notes":
          return t("history.notes", { name: who });
        case "due":
          return h.to ? t("history.due", { name: who }) : t("history.dueRemoved", { name: who });
        case "priority":
          return t("history.priority", { name: who });
        case "labels":
          return t("history.labels", { name: who });
        case "assigned":
          return (h.added ?? []).length > 0 ? t("history.assigned", { name: who, people: people(h.added) }) : t("history.unassigned", { name: who, people: people(h.removed) });
        case "moved":
          return t("history.moved", { name: who, column: column(h.to as string | undefined, h.to_name) });
        case "archived":
          return t("history.archived", { name: who });
        case "restored":
          return t("history.restored", { name: who });
        default:
          return t("history.changed", { name: who });
      }
    },
    [t, assignable.names, board, columnName],
  );
}

/** One line of a card's history ("Anna moved it to Review"). */
function HistoryLine({ h, list }: { h: CardHistoryEntry; list: TaskList | undefined }) {
  const text = useHistoryText(list)(h);
  return (
    <li className="flex items-baseline gap-2 text-xs text-muted-foreground" data-testid="card-history-entry">
      <History className="size-3 shrink-0 self-center" aria-hidden />
      <span className="min-w-0 flex-1">{text}</span>
      <time className="shrink-0" dateTime={new Date(h.ts).toISOString()}>
        {formatDateTime(h.ts)}
      </time>
    </li>
  );
}

function CommentRow({
  c,
  room,
  canDelete,
  onDelete,
  refs,
}: {
  c: TaskComment;
  room: string | null;
  canDelete: boolean;
  onDelete: () => void;
  /** Card references (#12) in a plain comment as links to the card. */
  refs?: (plain: string) => ReactNode;
}) {
  const t = useTranslations("tasks.comments");
  const name = c.own ? t("you") : c.sender_name || c.sender || t("you");
  return (
    <li className="group flex gap-2" data-testid="card-comment">
      <ChatAvatar avatar={c.sender_avatar} name={name} seed={c.sender ?? "me"} className="size-7 text-xs" thumb={48} />
      <div className="min-w-0 flex-1">
        <div className="flex items-baseline gap-2 text-xs">
          <span className="truncate font-semibold">{name}</span>
          {c.via === "agent" && (
            <span className="inline-flex items-center gap-0.5 text-muted-foreground" title={t("byAgent")}>
              <Bot className="size-3" aria-hidden />
              {t("agent")}
            </span>
          )}
          <time className="text-muted-foreground" dateTime={new Date(c.ts).toISOString()}>
            {formatDateTime(c.ts)}
          </time>
          {canDelete && (
            <button
              type="button"
              className="ml-auto text-muted-foreground opacity-0 hover:text-foreground focus:opacity-100 group-hover:opacity-100"
              aria-label={t("delete")}
              title={t("delete")}
              onClick={onDelete}
            >
              <Trash2 className="size-3.5" />
            </button>
          )}
        </div>
        <div className="text-sm break-words">
          {c.kind === "media" && room ? (
            <div className="mt-1 flex flex-col gap-1">
              <ChatMediaView room={room} m={{ ...c, sender: c.sender ?? "" }} />
              {c.body && c.body !== c.filename && <MessageBody body={c.body} text={refs} />}
            </div>
          ) : c.kind === "utd" ? (
            <span className="text-muted-foreground italic">{t("undecryptable")}</span>
          ) : c.kind === "redacted" ? (
            <span className="text-muted-foreground italic">{t("deleted")}</span>
          ) : (
            <MessageBody body={c.body ?? ""} formatted={c.formatted} text={refs} />
          )}
        </div>
      </div>
    </li>
  );
}

/** The files of a card's comments, newest first. */
function Files({ comments, room }: { comments: TaskComment[]; room: string }) {
  const t = useTranslations("tasks.comments");
  const files = comments.filter((c) => c.kind === "media" && c.media).reverse();
  if (files.length === 0) return null;
  return (
    <section className="space-y-1" aria-labelledby="card-files-heading" data-testid="card-files">
      <h3 id="card-files-heading" className="text-sm font-medium">
        {t("files", { count: files.length })}
      </h3>
      <ul className="space-y-0.5">
        {files.map((c) => {
          const name = c.filename || c.body || t("file");
          return (
            <li key={c.event_id} className="flex items-center gap-2 text-sm">
              <FileIcon className="size-4 shrink-0 text-muted-foreground" aria-hidden />
              <a className="min-w-0 flex-1 truncate underline-offset-2 hover:underline" href={chatMediaUrl(room, c.event_id, { download: true, name })} download={name}>
                {name}
              </a>
              {typeof c.media?.size === "number" && <span className="shrink-0 text-xs text-muted-foreground">{formatFileSize(c.media.size)}</span>}
            </li>
          );
        })}
      </ul>
    </section>
  );
}

/** The text field for comments on a list that is not shared (kept in Rave). */
function LocalComposer({ onSend, busy }: { onSend: (body: string) => void; busy: boolean }) {
  const t = useTranslations("tasks.comments");
  const [text, setText] = useState("");
  const send = () => {
    if (!text.trim()) return;
    onSend(text);
    setText("");
  };
  return (
    <div className="flex flex-col gap-2">
      <textarea
        aria-label={t("placeholder")}
        placeholder={t("placeholder")}
        value={text}
        rows={2}
        maxLength={4000}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter" && (e.ctrlKey || e.metaKey)) {
            e.preventDefault();
            send();
          }
        }}
        className="w-full resize-y rounded-md border border-input bg-background px-2 py-1.5 text-sm outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 dark:bg-input/30"
        data-testid="card-comment-input"
      />
      <Button type="button" size="sm" className="self-end" disabled={!text.trim() || busy} onClick={send}>
        {t("send")}
      </Button>
    </div>
  );
}

/** The chat composer in a board's room: text into the card's thread, files and voice clips through the chat's upload. */
function BoardComposer({ task, list, room, inset }: { task: Task; list: TaskList | undefined; room: string; inset: boolean }) {
  const t = useTranslations("tasks.comments");
  const chatRoom = useMemo(() => boardRoom(room, list), [room, list]);
  const files = useChatFiles(chatRoom);
  const add = useAddTaskComment(task.id);
  const thread = useCardThread(task.id);
  const [staged, setStaged] = useState<File[]>([]);

  const withThread = async (go: (root: string) => void) => {
    try {
      const r = await thread.mutateAsync();
      go(r.thread);
    } catch (err) {
      toast.error(t("sendFailed", { error: errorMessage(err) }));
    }
  };

  const onSend = (out: ComposerSend) => {
    if (out.files.length > 0) void withThread((root) => out.files.forEach((f) => files.addFiles([f], { thread: root })));
    if (out.text) {
      const { body, formatted, plain, mentions } = out.text;
      add.mutate({ body, formatted, plain, mentions }, { onError: (err) => toast.error(t("sendFailed", { error: errorMessage(err) })) });
    }
    setStaged([]);
  };
  const onVoice = (clip: VoiceClip) => void withThread((root) => files.addFiles([clip.file], { thread: root, voice: { waveform: clip.waveform, duration: clip.duration } }));

  return (
    <div className={inset ? "-mx-4 -mb-4" : undefined} data-testid="card-comment-composer">
      {(add.isPending || files.pending.length > 0) && <p className="px-4 pb-1 text-xs text-muted-foreground">{t("sending")}</p>}
      <Composer
        room={chatRoom}
        placeholder={t("placeholder")}
        testId="card-composer"
        staged={staged}
        onStage={(f) => setStaged((s) => [...s, ...files.accept(f)])}
        onUnstage={(i) => setStaged((s) => s.filter((_, j) => j !== i))}
        onSend={onSend}
        onVoice={onVoice}
      />
    </div>
  );
}

/**
 * A task's comments in its panel, oldest first with the newest at the
 * bottom: on a shared board the card's thread in the board's room (Element
 * and other Matrix apps show it as a thread there), with its files, its
 * history (who changed, moved or assigned it, collapsed at first) and the
 * chat composer; on other lists comments kept in Rave.
 */
export function CardComments({
  task,
  list,
  tasks,
  onOpenTask,
  composer = true,
}: {
  task: Task;
  list: TaskList | undefined;
  /** The list's tasks, for card references (#12) in comments. */
  tasks?: Task[];
  onOpenTask?: (id: string) => void;
  /** The composer after the comments (the task panel keeps its own at the bottom: CommentComposer). */
  composer?: boolean;
}) {
  const t = useTranslations("tasks.comments");
  const { data, isLoading, isError } = useTaskComments(task.id);
  const shared = data?.shared ?? list?.kind === "matrix";
  const [showHistory, setShowHistory] = useState(false);
  const history = useCardHistory(task.id, shared && showHistory);
  const remove = useDeleteTaskComment(task.id);
  const room = data?.room ?? null;

  const items = useMemo(() => {
    const all: Item[] = (data?.comments ?? []).map((c) => ({ kind: "comment", ts: c.ts, c }));
    if (showHistory) for (const h of history.data ?? []) all.push({ kind: "history", ts: h.ts, h });
    return all.sort((a, b) => a.ts - b.ts);
  }, [data, history.data, showHistory]);

  const renderRefs = useCallback(
    (plain: string) => (
      <CardRefText text={plain} resolve={(n) => tasks?.find((x) => x.number === n && x.id !== task.id)} onOpen={(x) => onOpenTask?.(x.id)} />
    ),
    [tasks, onOpenTask, task.id],
  );
  const refs = tasks && onOpenTask ? renderRefs : undefined;

  const count = data?.comments.length ?? 0;
  return (
    <section className="space-y-3 border-t border-border pt-3" aria-labelledby="card-comments-heading" data-testid="card-comments">
      <div className="flex items-center gap-2">
        <h3 id="card-comments-heading" className="flex-1 text-sm font-medium">
          {t("heading", { count })}
        </h3>
        {shared && (
          <div role="group" aria-label={t("show")} className="flex shrink-0 rounded-md border border-border text-xs" data-testid="card-activity-toggle">
            <button
              type="button"
              aria-pressed={!showHistory}
              onClick={() => setShowHistory(false)}
              className={cn("rounded-l-md px-2 py-1", !showHistory ? "bg-accent text-accent-foreground" : "text-muted-foreground hover:text-foreground")}
            >
              {t("onlyComments")}
            </button>
            <button
              type="button"
              aria-pressed={showHistory}
              onClick={() => setShowHistory(true)}
              className={cn("flex items-center gap-1 rounded-r-md px-2 py-1", showHistory ? "bg-accent text-accent-foreground" : "text-muted-foreground hover:text-foreground")}
              title={t("allHint")}
              data-testid="card-history-toggle"
            >
              <History className="size-3" aria-hidden />
              {t("all")}
            </button>
          </div>
        )}
      </div>
      {shared && (
        <p className="flex items-center gap-1 text-xs text-muted-foreground">
          <Lock className="size-3" aria-hidden />
          {t("encrypted")}
        </p>
      )}
      {isLoading && <p className="text-xs text-muted-foreground">{t("loading")}</p>}
      {isError && <p className="text-xs text-destructive">{t("loadFailed")}</p>}
      {!isLoading && items.length === 0 && <p className="text-xs text-muted-foreground">{t("empty")}</p>}
      {showHistory && history.isLoading && <p className="text-xs text-muted-foreground">{t("history.loading")}</p>}
      <ul className="space-y-3" data-testid="card-comment-list">
        {items.map((it) =>
          it.kind === "comment" ? (
            <CommentRow
              key={it.c.event_id}
              c={it.c}
              room={room}
              canDelete={it.c.own && it.c.kind !== "redacted"}
              onDelete={() => remove.mutate({ id: it.c.event_id, room }, { onError: (err) => toast.error(errorMessage(err)) })}
              refs={refs}
            />
          ) : (
            <HistoryLine key={`h-${it.h.event_id}-${it.h.action}`} h={it.h} list={list} />
          ),
        )}
      </ul>
      {room && data && <Files comments={data.comments} room={room} />}
      {composer && <CommentComposer task={task} list={list} inset />}
    </section>
  );
}

/**
 * The box to write a comment: on a shared board the chat's composer in the
 * card's thread, on other lists a text field (comments kept in Rave). The
 * task panel keeps it at its bottom; `inset` is for one at the end of the
 * comments.
 */
export function CommentComposer({ task, list, inset = false }: { task: Task; list: TaskList | undefined; inset?: boolean }) {
  const t = useTranslations("tasks.comments");
  const { data } = useTaskComments(task.id);
  const add = useAddTaskComment(task.id);
  const shared = data?.shared ?? list?.kind === "matrix";
  const room = data?.room ?? null;
  if (shared) return room ? <BoardComposer task={task} list={list} room={room} inset={inset} /> : null;
  return <LocalComposer busy={add.isPending} onSend={(body) => add.mutate({ body }, { onError: (err) => toast.error(t("sendFailed", { error: errorMessage(err) })) })} />;
}

const NOTIFY_LEVELS: { level: BoardNotifyLevel; label: "notifyOff" | "notifyMe" | "notifyAll"; hint: "notifyHintOff" | "notifyHint" | "notifyHintAll" }[] = [
  { level: "off", label: "notifyOff", hint: "notifyHintOff" },
  { level: "me", label: "notifyMe", hint: "notifyHint" },
  { level: "all", label: "notifyAll", hint: "notifyHintAll" },
];

/** A shared board's notification level for the user (off, only me, everything), in the board's people dialog. */
export function BoardNotifyLevelPicker({ listId }: { listId: number }) {
  const t = useTranslations("tasks.comments");
  const { data: level } = useBoardNotify(listId, true);
  const set = useSetBoardNotify(listId);
  const shown = NOTIFY_LEVELS.find((l) => l.level === (level ?? "me")) ?? NOTIFY_LEVELS[1];
  return (
    <div className="flex items-center justify-between gap-3">
      <span className="text-sm">
        <label htmlFor="board-notify-level" className="block">
          {t("notify")}
        </label>
        <span className="block text-xs text-muted-foreground">{t(shown.hint)}</span>
      </span>
      <select
        id="board-notify-level"
        className="h-8 shrink-0 rounded-md border border-input bg-background px-2 text-sm text-foreground outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 disabled:opacity-60 dark:bg-input/30"
        value={shown.level}
        disabled={level === undefined || set.isPending}
        onChange={(e) => set.mutate(e.target.value as BoardNotifyLevel, { onError: (err) => toast.error(errorMessage(err)) })}
      >
        {NOTIFY_LEVELS.map((l) => (
          <option key={l.level} value={l.level}>
            {t(l.label)}
          </option>
        ))}
      </select>
    </div>
  );
}

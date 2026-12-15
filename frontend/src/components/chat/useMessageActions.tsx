"use client";

import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { toast } from "sonner";
import { useChatState, type ChatSendText } from "@/hooks/useChat";
import {
  useChatSavedIds,
  useDeleteChatMessage,
  useEditChatMessage,
  useFollowThread,
  useForwardChatMessage,
  useMarkChatUnread,
  useToggleReaction,
  useToggleSaved,
} from "@/hooks/useChatActions";
import { useQueryClient } from "@tanstack/react-query";
import { defaultTaskList, useCreateTask } from "@/hooks/useTasks";
import { confirmDialog } from "@/components/shared/ConfirmDialog";
import { apiPost, apiGet } from "@/lib/api";
import type { TaskList } from "@/types/task";
import { errorMessage } from "@/lib/apiErrors";
import {
  canDelete,
  canEdit,
  inParts,
  matrixToLink,
  raveMessageLink,
  reactionAllowed,
  reactionLimit,
  removeInParts,
  roomTakes,
  sharesMatrixLinks,
  taskDue,
  taskTitle,
} from "@/lib/chatActions";
import { roomSupports } from "@/lib/chatFormat";
import { textToHtml } from "@/lib/mailto";
import { isTypingTarget } from "@/lib/shortcuts/engine";
import { formatSnoozeTime } from "@/lib/snooze";
import { formatTime } from "@/lib/i18n/format";
import { useTranslations } from "@/lib/i18n";
import { roomTitle } from "@/lib/chat";
import { useComposeStore } from "@/stores/useComposeStore";
import { useUiStore } from "@/stores/useUiStore";
import type { ChatMessage, ChatRoom } from "@/types/chat";
import type { MessageHandlers } from "./MessageToolbar";
import { DeleteMessageDialog, ForwardDialog, TaskDialog, type ChatTaskDraft } from "./MessageDialogs";
import { SaveToFilesDialog, type ChatFileRef } from "@/components/files/SaveToFilesDialog";
import { useFilesEnabled } from "@/hooks/useFiles";
import { canCopyImages, copyImageWithToast, saveUrlAs } from "@/lib/bodyImage";
import { chatDownloadName, chatMediaUrl, isInlineImage } from "@/lib/chatMedia";
import { networkName } from "@/lib/chat";
import { MessageSourceDialog } from "./ChatSpecial";
import { useShownLabel } from "./useShownLabel";

/** The plain text a message stands for (copy, mail, task): its body, or its label (a photo, a file). */
function useMessageText() {
  const labelOf = useShownLabel();
  return useCallback((m: ChatMessage) => {
    const label = labelOf(m);
    if (label === null) return m.body ?? "";
    return m.body ? `${label}: ${m.body}` : label;
  }, [labelOf]);
}

async function copy(text: string, done: string, failed: string) {
  try {
    await navigator.clipboard.writeText(text);
    toast.success(done);
  } catch {
    toast.error(failed);
  }
}

/**
 * Everything the message toolbar, its ⋮ menu and the phone's sheet do in a room: reactions,
 * answers, forwarding, tasks and reminders, editing (in the message's place), deleting, marking
 * the chat unread, saving, links and copies; with the dialogs they open and the keyboard
 * shortcuts for the message under the pointer or focus.
 */
export function useMessageActions({
  room,
  onReply,
  onThread,
}: {
  room: ChatRoom;
  onReply: ((m: ChatMessage) => void) | null;
  onThread: ((m: ChatMessage) => void) | null;
}) {
  const t = useTranslations("chat");
  const ti = useTranslations("imageMenu");
  const filesOn = useFilesEnabled();
  const textOf = useMessageText();
  const { data: state } = useChatState();
  const features = room.features;
  const react = useToggleReaction(room.id, reactionLimit(features));
  const editMutation = useEditChatMessage(room.id);
  const del = useDeleteChatMessage(room.id);
  const forward = useForwardChatMessage(room.id);
  const follow = useFollowThread(room.id);
  const unread = useMarkChatUnread();
  const savedIds = useChatSavedIds();
  const toggleSaved = useToggleSaved();
  const createTask = useCreateTask();
  const qc = useQueryClient();
  const [editing, setEditing] = useState<string | null>(null);
  const [forwardFor, setForwardFor] = useState<ChatMessage | null>(null);
  const [taskFor, setTaskFor] = useState<ChatMessage | null>(null);
  const [deleteFor, setDeleteFor] = useState<ChatMessage | null>(null);
  const [sourceFor, setSourceFor] = useState<string | null>(null);
  const [saveFor, setSaveFor] = useState<ChatFileRef | null>(null);
  const [sheetFor, setSheetFor] = useState<string | null>(null);
  /** The message under the pointer or focus: the shortcuts act on it. */
  const current = useRef<ChatMessage | null>(null);

  const me = {
    user_id: (room.account === "external" ? state?.external?.user_id : state?.user_id) ?? "",
    name: t("you"),
  };
  const link = (m: ChatMessage) => raveMessageLink(room.id, m.event_id);
  const taskNotes = (m: ChatMessage) =>
    `${m.own ? t("you") : m.sender_name || m.sender} · ${roomTitle(room)} · ${formatTime(new Date(m.ts))}\n${textOf(m)}\n\n${link(m)}`;

  const showTask = (listId: number, id: string) => {
    const ui = useUiStore.getState();
    ui.setTaskSelection(listId, id);
    ui.setViewMode("tasks");
  };

  const makeTask = (m: ChatMessage, d: ChatTaskDraft, reminder = false) => {
    createTask.mutate(
      {
        list_id: d.listId,
        ...(reminder ? { chat_reminder: true } : {}),
        title: d.title,
        notes: taskNotes(m),
        ...(d.due ? { due: taskDue(d.due), due_all_day: false, reminder_minutes: 0 } : {}),
      },
      {
        onSuccess: (task) => {
          setTaskFor(null);
          toast.success(d.due ? t("reminderSet", { time: formatSnoozeTime(d.due) }) : t("taskCreated"), {
            action: { label: t("showTask"), onClick: () => showTask(task.list_id, task.id) },
          });
        },
      },
    );
  };

  const remind = (m: ChatMessage, at: Date) => {
    // The list used last, else the first writable one (as "Make task" offers first).
    qc.fetchQuery({ queryKey: ["task-lists"], queryFn: () => apiGet<{ lists: TaskList[] }>("/tasks/lists"), staleTime: 60_000 })
      .then(({ lists }) => {
        const list = defaultTaskList(lists.filter((l) => l.can_write));
        if (!list) {
          toast.error(t("noTaskList"));
          return;
        }
        makeTask(m, { title: taskTitle(textOf(m)) || t("chatMessage"), due: at, listId: list.id }, true);
      })
      .catch((e: unknown) => toast.error(errorMessage(e)));
  };

  const toMail = (m: ChatMessage) => {
    setForwardFor(null);
    useComposeStore.getState().openCompose();
    const { isHtml } = useComposeStore.getState();
    const who = m.own ? t("you") : m.sender_name || m.sender;
    const body = `${t("forwardedHeader", { name: who, room: roomTitle(room), time: formatTime(new Date(m.ts)) })}\n\n${textOf(m)}`;
    useComposeStore.setState({ subject: taskTitle(textOf(m), 78), body: isHtml ? textToHtml(body) : body });
  };

  const [selected, setSelected] = useState<Set<string> | null>(null);
  const [removing, setRemoving] = useState(false);
  const toggleSelection = (id: string) => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const removeSelected = async () => {
    if (!selected?.size || removing) return;
    setRemoving(true);
    try {
      const path = "/chat/messages/remove";
      const ids = Array.from(selected);
      const tasks: { id: string; title: string; reminder: boolean }[] = [];
      for (const part of inParts(ids)) {
        const preview = await apiPost<{ tasks: typeof tasks }>(path, { room: room.id, event_ids: part, preview: true });
        tasks.push(...preview.tasks);
      }
      const review: string[] = [];
      for (const task of tasks) {
        if (!task.reminder && await confirmDialog({
          message: t("removeLinkedTask", { title: task.title }), confirmLabel: t("removeLocal"), destructive: true,
        })) review.push(task.id);
      }
      if (!await confirmDialog({
        message: t("confirmLocal", { count: selected.size }), confirmLabel: t("removeLocal"), destructive: true,
      })) return;
      const { left, error } = await removeInParts(ids, (part) =>
        apiPost<{ failed: string[] }>(path, { room: room.id, event_ids: part, tasks: review }));
      setSelected(left.length ? new Set(left) : null);
      await qc.invalidateQueries({ predicate: ({ queryKey }) => /chat|task|board|search/i.test(String(queryKey[0])) });
      if (error) throw error;
      if (left.length) toast.error(t("removeFailedCount", { count: left.length }));
    } catch (err) {
      toast.error(t("deleteFailed", { error: errorMessage(err) }));
    } finally {
      setRemoving(false);
    }
  };

  /** A file or picture message's: Save to Files, Save as and (a picture) Copy image. */
  const fileHandlers = (m: ChatMessage): Pick<MessageHandlers, "saveToFiles" | "saveAs" | "copyImage"> => {
    const media = (m.kind === "media" || m.kind === "sticker") && m.event_id ? m.media : null;
    if (!media) return { saveToFiles: null, saveAs: null, copyImage: null };
    const name = chatDownloadName(m.filename, media.msgtype, media.mimetype, m.ts, room.network ? networkName(room.network) : null);
    const picture = (media.msgtype === "m.image" || media.msgtype === "m.sticker") && isInlineImage(media.mimetype ?? "image/");
    return {
      saveToFiles: filesOn ? () => setSaveFor({ roomId: room.id, eventId: m.event_id, filename: name }) : null,
      saveAs: () => saveUrlAs(chatMediaUrl(room.id, m.event_id, { download: true, name }), name),
      copyImage: picture && canCopyImages() ? () => void copyImageWithToast(chatMediaUrl(room.id, m.event_id), ti("copied"), ti("copyFailed")) : null,
    };
  };

  const handlersFor = (m: ChatMessage): MessageHandlers => {
    const shown = m.kind !== "redacted" && !m.kind.startsWith("utd");
    const key = `${room.id} ${m.event_id}`;
    const saved = !!savedIds.data?.has(key);
    return {
      ...(shown ? fileHandlers(m) : {}),
      select: () => setSelected(new Set([m.event_id])),
      react: shown && roomTakes(features, "reaction") ? (k) => toggleReaction(m, k) : null,
      thread: shown && onThread ? () => onThread(m) : null,
      reply: shown && onReply ? () => onReply(m) : null,
      forward: shown && (m.kind === "message" || m.kind === "media" || m.kind === "sticker") ? () => setForwardFor(m) : null,
      task: shown ? () => setTaskFor(m) : null,
      remind: shown ? (at) => remind(m, at) : null,
      edit: canEdit(m, features) ? () => setEditing(m.event_id) : null,
      remove: canDelete(m, features) ? () => setDeleteFor(m) : null,
      markUnread: () =>
        unread.mutate(
          { room: room.id, unread: true },
          { onSuccess: () => toast(t("markedUnread")), onError: (e) => toast.error(errorMessage(e)) },
        ),
      toggleSave: () =>
        toggleSaved.mutate(
          { room: room.id, eventId: m.event_id, saved: !saved },
          { onSuccess: () => toast(saved ? t("unsaved") : t("saved")), onError: (e) => toast.error(errorMessage(e)) },
        ),
      saved,
      follow: shown && onThread && roomSupports(features, "thread") && !m.thread_root ? () => followThread(m) : null,
      copyLink: () => void copy(link(m), t("linkCopied"), t("copyFailed")),
      copyMatrixLink: sharesMatrixLinks(room) ? () => void copy(matrixToLink(room.id, m.event_id), t("linkCopied"), t("copyFailed")) : null,
      copyText: shown ? () => void copy(textOf(m), t("textCopied"), t("copyFailed")) : null,
      viewSource: () => setSourceFor(m.event_id),
    };
  };

  const toggleReaction = (m: ChatMessage, key: string) => {
    const own = (m.reactions ?? []).some((r) => r.key === key && r.own);
    if (!own && !reactionAllowed(features, key)) {
      toast.error(t("reactionNotAllowed"));
      return;
    }
    react.mutate({ m, key, me }, { onError: (e) => toast.error(t("reactionFailed", { error: errorMessage(e) })) });
  };

  const followThread = (m: ChatMessage) =>
    follow.mutate(m.event_id, {
      onSuccess: () => toast(t("following")),
      onError: () => toast.error(t("followUnsupported")),
    });

  const saveEdit = (m: ChatMessage, text: ChatSendText) => {
    setEditing(null);
    const unchanged = text.body === (m.body ?? "") && (text.formatted ?? null) === (m.formatted ?? null);
    if (unchanged) return;
    editMutation.mutate({ eventId: m.event_id, text }, { onError: (e) => toast.error(t("editFailed", { error: errorMessage(e) })) });
  };

  // Shortcuts for the message under the pointer or focus (not while typing or a dialog is open).
  const handlersRef = useRef(handlersFor);
  useEffect(() => {
    handlersRef.current = handlersFor;
  });
  const busy = !!selected || !!forwardFor || !!taskFor || !!deleteFor || !!editing || !!sourceFor || !!saveFor;
  useEffect(() => {
    if (busy) return;
    const onKey = (e: KeyboardEvent) => {
      const m = current.current;
      if (!m || e.defaultPrevented || isTypingTarget(document.activeElement) || e.altKey) return;
      if (document.querySelector('[role="dialog"], [role="alertdialog"], [data-testid="chat-message-menu"]')) return;
      const h = handlersRef.current(m);
      const mod = e.ctrlKey || e.metaKey;
      const k = e.key.toLowerCase();
      let run: (() => void) | null = null;
      if (mod && e.shiftKey && k === "s") run = h.toggleSave;
      else if (mod && !e.shiftKey && k === "c") {
        // A selection is copied as usual.
        if (window.getSelection()?.toString()) return;
        run = h.copyText;
      } else if (!mod && !e.shiftKey) {
        if (k === "e") run = h.edit;
        else if (k === "u") run = h.markUnread;
        else if (k === "l") run = h.copyLink;
        else if (e.key === "Delete") run = h.remove;
      }
      if (!run) return;
      e.preventDefault();
      e.stopPropagation();
      run();
    };
    document.addEventListener("keydown", onKey, true);
    return () => document.removeEventListener("keydown", onKey, true);
  }, [busy]);

  const dialogs: ReactNode = (
    <>
      {forwardFor && (
        <ForwardDialog
          from={room}
          onClose={() => setForwardFor(null)}
          onMail={() => toMail(forwardFor)}
          onChat={(to) => {
            const m = forwardFor;
            setForwardFor(null);
            forward.mutate(
              { eventId: m.event_id, to: to.id },
              {
                onSuccess: () =>
                  toast.success(t("forwarded", { room: roomTitle(to) }), {
                    action: {
                      label: t("open"),
                      onClick: () => useUiStore.getState().setChatRoom(to.id),
                    },
                  }),
                onError: (e) => toast.error(t("forwardFailed", { error: errorMessage(e) })),
              },
            );
          }}
        />
      )}
      {taskFor && (
        <TaskDialog
          title={taskTitle(textOf(taskFor)) || t("chatMessage")}
          busy={createTask.isPending}
          onClose={() => setTaskFor(null)}
          onCreate={(d) => makeTask(taskFor, d)}
        />
      )}
      {deleteFor && (
        <DeleteMessageDialog
          m={deleteFor}
          onClose={() => setDeleteFor(null)}
          onDelete={() => {
            const m = deleteFor;
            setDeleteFor(null);
            if (editing === m.event_id) setEditing(null);
            del.mutate(m.event_id, { onError: (e) => toast.error(t("deleteFailed", { error: errorMessage(e) })) });
          }}
        />
      )}
      {sourceFor && <MessageSourceDialog room={room.id} eventId={sourceFor} onClose={() => setSourceFor(null)} />}
      {saveFor && <SaveToFilesDialog chatFile={saveFor} onClose={() => setSaveFor(null)} />}
    </>
  );

  return {
    handlersFor,
    selected,
    toggleSelection,
    selectionBar: selected && (
      <div className="flex flex-wrap items-center justify-center gap-3 border-t bg-background p-2 text-sm">
        <span aria-live="polite">{t("selectionCount", { count: selected.size })}</span>
        <button disabled={removing} onClick={() => setSelected(null)}>{t("cancel")}</button>
        <button className="rounded-md bg-destructive px-3 py-2 text-white disabled:opacity-50" disabled={!selected.size || removing} onClick={() => void removeSelected()}>
          {t("removeLocal")}
        </button>
      </div>
    ),
    removing,
    toggleReaction,
    editing,
    startEdit: setEditing,
    cancelEdit: () => setEditing(null),
    saveEdit,
    sheetFor,
    setSheetFor,
    /** The message under the pointer or focus (for the shortcuts). */
    setCurrent: (m: ChatMessage | null) => {
      current.current = m;
    },
    dialogs,
  };
}

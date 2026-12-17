"use client";

import { cn } from "@/lib/utils";
import { useSwipeActions } from "@/hooks/useSwipeActions";
import { useMemo, useRef, useState } from "react";
import {
  Reply,
  ReplyAll,
  Trash2,
  Archive,
  Star,
  Tag,
  Mail,
  MailOpen,
  ShieldOff,
  ShieldCheck,
  Loader2,
  FolderInput,
} from "lucide-react";
import { AnimatePresence, motion } from "framer-motion";
import { toast } from "sonner";
import { useUiStore } from "@/stores/useUiStore";
import {
  useMessage,
  useUpdateFlags,
  useMoveMessage,
  useDeleteMessage,
  type Removal,
} from "@/hooks/useMessages";
import { MoveToFolderMenu } from "./MoveToFolderMenu";
import { TagPicker } from "./TagPicker";
import { Button } from "@/components/ui/button";
import { ActionTooltip, ActionTooltipProvider } from "./ActionTooltip";
import { useComposeStore } from "@/stores/useComposeStore";
import { useReportSpam, useReportHam } from "@/hooks/useSpamReport";
import { useAuthStore } from "@/stores/useAuthStore";
import {
  extractHeader,
  buildReplySubject,
  buildForwardSubject,
  buildReplyQuoteHtml,
  buildReplyQuoteText,
  buildForwardBody,
  buildForwardBodyHtml,
  buildReferences,
} from "@/lib/email-utils";
import type { EmailAddress, MessageDetail } from "@/types/message";
import { useReplyIdentity } from "@/hooks/useReplyIdentity";
import { useMyAddresses } from "@/hooks/useMyAddresses";
import { formatRecipients, replyRecipients } from "@/lib/replyRecipients";
import { useReplyDraft } from "@/hooks/useCompose";
import { apiGet } from "@/lib/api";
import { createFadeSlideVariants, createScaleFadeVariants } from "@/lib/motion/variants";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import { usePrintMessage } from "@/hooks/usePrintMessage";
import { useDownloadEml } from "@/hooks/useDownloadEml";
import { useExportMbox } from "@/hooks/useExportMbox";
import { useForwardAsAttachment, useForwardAttachments } from "@/hooks/useForwardAsAttachment";
import { ForwardMenu } from "./ForwardMenu";
import { useElementWidth } from "@/hooks/useElementWidth";
import { useJunkSender } from "@/hooks/useFilters";
import { useSnoozedFolder } from "@/hooks/useSnooze";
import { useSnoozeWithUndo, useUnsnoozeNow } from "./SnoozeMenu";
import { mutedKey, useMutedMessages, useMuteWithUndo, useUnmuteNow } from "@/hooks/useMute";
import { useFollowUpFor, useRemoveFollowUp, useSetFollowUp } from "@/hooks/useFollowUps";
import { useIdentities } from "@/hooks/useIdentities";
import { MessageMoreMenu } from "./MessageMoreMenu";
import { useNoteFromMail } from "@/components/notebook/NoteFromMail";
import { CreateFilterDialog } from "./CreateFilterDialog";
import { sourceFromSender, type FilterSource } from "@/lib/filterFromSearch";
import { useTranslations } from "@/lib/i18n";
import { rememberUndo, useShortcutHandlers } from "@/lib/shortcuts/handlers";
import { shortcutHint, useShortcutBindings } from "@/lib/shortcuts/useShortcutBindings";
import type { ShortcutAction } from "@/lib/shortcuts/presets";
import { useDisplayPreferences } from "@/hooks/useDisplayPreferences";

/** Find the identity whose email matches one of the To/CC addresses. */
function formatAddressList(addresses: EmailAddress[]): string {
  return addresses
    .map((a) => (a.name ? `${a.name} <${a.address}>` : a.address))
    .join(", ");
}

/**
 * Below this width (of the bar itself, as the reading pane's width varies)
 * Automatic drops the text of Reply, Reply all and Forward too.
 */
export const NARROW_ACTION_BAR_PX = 620;

/**
 * Below this width (the reading pane beside the list on a foldable or a small
 * tablet) the icon buttons shrink a little, and Star, Unread and Tags move
 * into the ⋯ menu, so the bar stays one row (except with text on all buttons).
 */
export const TIGHT_ACTION_BAR_PX = 400;

export function MessageActionBar() {
  const t = useTranslations("reader.actions");
  const tt = useTranslations("reader.toasts");
  const tc = useTranslations("common");
  const tg = useTranslations("tags");
  const activeFolder = useUiStore((s) => s.activeFolder);
  const selectedMessageUid = useUiStore((s) => s.selectedMessageUid);
  const updateFlags = useUpdateFlags();
  const moveMessage = useMoveMessage();
  const { folders: specialFolders, archiveOpen } = useSwipeActions();
  const archiveFolder = specialFolders.archive;
  const spamFolder = specialFolders.spam;
  const inSpam = spamFolder !== null && activeFolder === spamFolder;
  const deleteMessage = useDeleteMessage();
  const reportSpam = useReportSpam();
  const junkSender = useJunkSender();
  const reportHam = useReportHam();

  const { data } = useMessage(activeFolder, selectedMessageUid ?? 0);
  const replyIdentity = useReplyIdentity();
  const myAddresses = useMyAddresses();
  const messageId = data ? extractHeader(data.raw_headers, "Message-ID") : null;
  const { data: replyDraft } = useReplyDraft(messageId);

  const disabled = !data;
  const effectiveAnimationMode = useUiStore((s) => s.effectiveAnimationMode);
  const shouldAnimate = effectiveAnimationMode !== "off";
  const barMotionProps = useMemo(() => createFadeSlideVariants(effectiveAnimationMode, "y"), [effectiveAnimationMode]);
  const feedbackMotionProps = useMemo(() => createScaleFadeVariants(effectiveAnimationMode), [effectiveAnimationMode]);
  const serializedFeedbackMotionProps = useMemo(() => JSON.stringify(feedbackMotionProps), [feedbackMotionProps]);
  const [actionFeedback, setActionFeedback] = useState<"delete" | "archive" | "move" | null>(null);
  // "Filter messages like this": the filter editor with the sender.
  const [filterSource, setFilterSource] = useState<FilterSource | null>(null);

  const snoozedFolder = useSnoozedFolder();
  const inSnoozed = activeFolder === snoozedFolder;
  const snoozeMenuOpen = useUiStore((s) => s.snoozeMenuOpen);
  const setSnoozeMenuOpen = useUiStore((s) => s.setSnoozeMenuOpen);
  const snoozeWithUndo = useSnoozeWithUndo();
  const unsnoozeNow = useUnsnoozeNow();
  const printMessage = usePrintMessage();
  const downloadEml = useDownloadEml();
  const exportMbox = useExportMbox();
  const forwardAsAttachment = useForwardAsAttachment();
  const forwardAttachments = useForwardAttachments();

  // Settings → Appearance → Reading pane buttons: which buttons show their text.
  const { data: prefs } = useDisplayPreferences();
  const buttonsMode = prefs?.reading_pane_buttons ?? "auto";
  const barRef = useRef<HTMLDivElement>(null);
  const barWidth = useElementWidth(barRef);
  const narrow = barWidth !== null && barWidth < NARROW_ACTION_BAR_PX;
  const tight = barWidth !== null && barWidth < TIGHT_ACTION_BAR_PX;
  const primaryText = buttonsMode === "text" || (buttonsMode === "auto" && !narrow);
  const allText = buttonsMode === "text";
  // Star, Mark read/unread and Tags go into the ⋯ menu.
  const overflow = tight && !allText;
  const bindings = useShortcutBindings();
  /** A tooltip: the label, and the keyboard shortcut when the set has one. */
  const tip = (label: string, action?: ShortcutAction) => {
    const key = action ? shortcutHint(bindings, action) : null;
    return key ? t("withShortcut", { label, key }) : label;
  };
  const buttonSize = (text: boolean) => (text ? "sm" : "icon-sm");

  const deleteLabel = activeFolder === "Trash" ? t("deletePermanently") : t("moveToTrash");
  const isSeen = data?.flags.includes("\\Seen") ?? false;
  const isFlagged = data?.flags.includes("\\Flagged") ?? false;

  // Reply All is redundant when it would address the same people as Reply.
  const isDirectConversation = (() => {
    if (!data) return false;
    const all = replyRecipients(data, myAddresses, { all: true });
    return all.cc.length === 0 && formatRecipients(all.to) === formatRecipients(replyRecipients(data, myAddresses).to);
  })();

  // Open an existing reply draft, reusing the already-loaded original message for the quote.
  // `replyDraft` is pre-fetched by useReplyDraft so this is synchronous in the common case.
  const openExistingReplyDraft = async (
    refs: string | null,
    originalData: MessageDetail,
  ) => {
    const existing = replyDraft ?? null;
    if (!existing || existing.imap_uid == null) return false;

    const hasOrigHtml = !!(originalData.html && originalData.html.trim());
    const [draftDetail, attachmentsRes] = await Promise.all([
      apiGet<MessageDetail>(`/messages/${encodeURIComponent(existing.draft_folder_id)}/${existing.imap_uid}`),
      apiGet<{ attachments: { id: string; filename: string; content_type: string; size: number }[] }>(
        `/drafts/${existing.uuid}/attachments`,
      ).catch(() => ({ attachments: [] })),
    ]);

    useComposeStore.getState().openDraft({
      id: existing.uuid,
      to: draftDetail.to_addresses.map((a) => a.address).join(", "),
      cc: draftDetail.cc_addresses.map((a) => a.address).join(", "),
      bcc: extractHeader(draftDetail.raw_headers, "Bcc") ?? "",
      subject: draftDetail.subject,
      body: draftDetail.html ?? draftDetail.text ?? "",
      inReplyTo: messageId,
      references: buildReferences(refs, messageId),
      attachments: attachmentsRes.attachments.map((a) => ({
        id: a.id,
        filename: a.filename,
        contentType: a.content_type,
        size: a.size,
      })),
      isHtml: !!draftDetail.html,
      quotedHtml: hasOrigHtml
        ? buildReplyQuoteHtml(originalData.html!, originalData.from_address, originalData.date)
        : null,
      quotedText: buildReplyQuoteText(originalData.text, originalData.from_address, originalData.date),
    });
    return true;
  };

  const handleReply = async () => {
    if (!data) return;
    const refs = extractHeader(data.raw_headers, "References");

    if (await openExistingReplyDraft(refs, data)) return;

    const matchedId = replyIdentity(data);
    const hasHtml = !!(data.html && data.html.trim());
    const { to } = replyRecipients(data, myAddresses);
    useComposeStore.getState().openReply({
      to: formatRecipients(to),
      cc: "",
      subject: buildReplySubject(data.subject),
      body: hasHtml ? "<p></p>" : "",
      quotedHtml: hasHtml ? buildReplyQuoteHtml(data.html!, data.from_address, data.date) : null,
      quotedText: buildReplyQuoteText(data.text, data.from_address, data.date),
      inReplyTo: messageId,
      references: buildReferences(refs, messageId),
      fromIdentityId: matchedId,
      isHtml: hasHtml,
    });
  };

  const handleReplyAll = async () => {
    if (!data) return;
    const refs = extractHeader(data.raw_headers, "References");

    if (await openExistingReplyDraft(refs, data)) return;

    const { to, cc } = replyRecipients(data, myAddresses, { all: true });
    const matchedId = replyIdentity(data);
    const hasHtml = !!(data.html && data.html.trim());
    useComposeStore.getState().openReply({
      to: formatRecipients(to),
      cc: formatRecipients(cc),
      subject: buildReplySubject(data.subject),
      body: hasHtml ? "<p></p>" : "",
      quotedHtml: hasHtml ? buildReplyQuoteHtml(data.html!, data.from_address, data.date) : null,
      quotedText: buildReplyQuoteText(data.text, data.from_address, data.date),
      inReplyTo: messageId,
      references: buildReferences(refs, messageId),
      fromIdentityId: matchedId,
      isHtml: hasHtml,
    });
  };

  const handleForward = () => {
    if (!data) return;
    const toList = formatAddressList(data.to_addresses);
    const hasHtml = !!(data.html && data.html.trim());
    useComposeStore.getState().openForward({
      subject: buildForwardSubject(data.subject),
      body: hasHtml
        ? buildForwardBodyHtml(data.html!, data.from_address, data.date, data.subject, toList)
        : buildForwardBody(data.text, data.from_address, data.date, data.subject, toList),
      isHtml: hasHtml,
    });
    forwardAttachments(data);
  };

  /**
   * Move right away (so you can go through mail quickly) and offer Undo, which
   * moves the message back using its new UID in the destination.
   */
  const moveWithUndo = (toFolder: string, label: string, removal?: Removal) => {
    if (!data) return;
    const uid = data.uid;
    const folder = activeFolder;
    moveMessage.mutate(
      { fromFolder: folder, toFolder, uid, removal },
      {
        onSettled: () => setActionFeedback(null),
        onSuccess: (res) => {
          const newUid = res?.new_uid;
          const undo = () =>
            newUid &&
            moveMessage.mutate(
              { fromFolder: toFolder, toFolder: folder, uid: newUid },
              { onError: (e) => toast.error(tt("undoFailed", { error: e.message })) },
            );
          if (newUid) rememberUndo(undo);
          toast(label, {
            duration: 5000,
            action: newUid ? { label: tc("undo"), onClick: undo } : undefined,
          });
        },
        onError: (e) => toast.error(tt("failed", { error: e.message })),
      },
    );
  };

  const handleDelete = () => {
    if (!data) return;
    setActionFeedback("delete");
    if (activeFolder !== "Trash") {
      moveWithUndo("Trash", tt("movedToTrash"), "delete");
      return;
    }
    // Deleting from Trash is permanent, so it still waits a moment for Undo.
    const uid = data.uid;
    const folder = activeFolder;
    // "Return to message list": back at once; Undo leaves the message in the list.
    if (useUiStore.getState().afterDelete === "list") useUiStore.getState().selectMessage(null);
    let cancelled = false;
    const undo = () => { cancelled = true; setActionFeedback(null); };
    rememberUndo(undo);
    toast(tt("permanentlyDeleted"), {
      duration: 5000,
      action: { label: tc("undo"), onClick: undo },
    });
    setTimeout(() => {
      if (cancelled) return;
      deleteMessage.mutate(
        { folder, uid },
        { onSettled: () => setActionFeedback(null) },
      );
    }, 5000);
  };

  // The same as the archive swipe: the whole conversation in this folder, into
  // the server's archive folder (special use or a common name).
  const handleArchive = () => {
    if (!data) return;
    setActionFeedback("archive");
    void archiveOpen(data, activeFolder).finally(() => setActionFeedback(null));
  };

  const handleJunk = async () => {
    if (!data) return;
    if (!spamFolder) {
      toast.error(tt("junkFolderMissing"));
      return;
    }
    const uid = data.uid;
    const folder = activeFolder;
    const sender = data.from_address;
    reportSpam.mutate({ folder, uid });
    try {
      await moveMessage.mutateAsync({ fromFolder: folder, toFolder: spamFolder, uid, removal: "junk" });
    } catch (error) {
      toast.error(tt("failed", { error: error instanceof Error ? error.message : String(error) }));
      return;
    }
    toast(tt("movedToSpam"), {
      duration: 8000,
      description: sender ? tt("fromSender", { sender }) : undefined,
      action: sender
        ? {
            label: tt("alwaysJunkSender"),
            onClick: () =>
              junkSender.mutate(
                { address: sender, blocked: true },
                {
                  onSuccess: () => toast.success(tt("senderJunked", { sender })),
                  onError: (e) => toast.error(tt("couldNotAddSender", { error: e.message })),
                },
              ),
          }
        : undefined,
    });
  };

  const handleNotJunk = async () => {
    if (!data) return;
    if (!spamFolder) {
      toast.error(tt("junkFolderMissing"));
      return;
    }
    const uid = data.uid;
    const sender = data.from_address;
    reportHam.mutate({ folder: spamFolder, uid });
    try {
      await moveMessage.mutateAsync({ fromFolder: spamFolder, toFolder: "INBOX", uid });
    } catch (error) {
      toast.error(tt("failed", { error: error instanceof Error ? error.message : String(error) }));
      return;
    }
    // Stop filing this sender as junk if they were blocked (no-op otherwise).
    if (sender) {
      junkSender.mutate(
        { address: sender, blocked: false },
        { onSuccess: (r) => { if (r.changed) toast(tt("senderUnjunked", { sender })); } },
      );
    }
  };

  const handleToggleStar = () => {
    if (!data) return;
    updateFlags.mutate({
      folder: activeFolder,
      uid: data.uid,
      flags: ["\\Flagged"],
      add: !isFlagged,
    });
  };

  const handleToggleRead = () => {
    if (!data) return;
    updateFlags.mutate({
      folder: activeFolder,
      uid: data.uid,
      flags: ["\\Seen"],
      add: !isSeen,
    });
  };

  // Mute: new replies in the conversation skip the inbox (in the inbox it is archived now).
  const mutedMessages = useMutedMessages();
  const muteWithUndo = useMuteWithUndo();
  const unmuteNow = useUnmuteNow();
  const mutedThread = data ? mutedMessages.get(mutedKey(activeFolder, data.uid)) : undefined;
  const handleToggleMute = () => {
    if (!data) return;
    if (mutedThread) unmuteNow({ threadIds: [mutedThread] });
    else muteWithUndo(activeFolder, [data.uid]);
  };

  // Follow-up reminder on a message of the user's own.
  const followUp = useFollowUpFor(activeFolder, data?.uid ?? null);
  const setFollowUp = useSetFollowUp();
  const removeFollowUp = useRemoveFollowUp();
  const { data: identities } = useIdentities();
  const ownMessage = useMemo(() => {
    if (!data) return false;
    const from = data.from_address.toLowerCase();
    const me = useAuthStore.getState().activeAccount()?.email?.toLowerCase();
    return from === me || (identities ?? []).some((i) => i.email.toLowerCase() === from);
  }, [data, identities]);

  // "Make task": a small form prefilled with the subject and a link back here.
  // Save as note / Add to note… (with Notes on the server).
  const noteFromMail = useNoteFromMail();

  const handleMakeTask = () => {
    if (data) useUiStore.getState().setMakeTaskFor({ folder: activeFolder, uid: data.uid, subject: data.subject ?? "" });
  };

  // The keyboard shortcuts for the open message do what these buttons do.
  const moveMenuOpen = useUiStore((s) => s.moveMenuOpen);
  const setMoveMenuOpen = useUiStore((s) => s.setMoveMenuOpen);
  const tagMenuOpen = useUiStore((s) => s.tagMenuOpen);
  const setTagMenuOpen = useUiStore((s) => s.setTagMenuOpen);
  useShortcutHandlers("reader", {
    reply: () => void handleReply(),
    replyAll: () => void handleReplyAll(),
    forward: handleForward,
    archive: () => {
      if (data && archiveFolder && activeFolder !== archiveFolder) handleArchive();
    },
    delete: handleDelete,
    spam: () => {
      if (!inSpam) void handleJunk();
    },
    star: handleToggleStar,
    makeTask: handleMakeTask,
    mute: handleToggleMute,
  });

  const moveLabel = t("moveTo");
  const moveTip = tip(moveLabel, "moveTo");
  const movePlaceholder = (busy: boolean) => (
    <Button aria-label={moveLabel} variant="ghost" size={buttonSize(allText)} className="shrink-0 gap-1.5" disabled>
      {busy ? <Loader2 className="size-4 animate-spin" /> : <FolderInput className="size-4" />}
      {allText && <span>{moveLabel}</span>}
    </Button>
  );
  const moveMenu = (onMove: (toFolder: string) => void) => (
    <MoveToFolderMenu
      currentFolder={activeFolder}
      open={moveMenuOpen}
      onOpenChange={setMoveMenuOpen}
      showLabel={allText}
      tooltip={moveTip}
      onMove={onMove}
    />
  );
  const readLabel = isSeen ? t("markAsUnread") : t("markAsRead");
  const starLabel = isFlagged ? t("unstar") : t("star");

  return (
    <ActionTooltipProvider>
    <AnimatedDiv
      ref={barRef}
      data-testid="message-action-bar-transition"
      data-buttons={buttonsMode}
      variants={barMotionProps}
      initial="initial"
      animate="animate"
      exit="exit"
      data-tight={tight ? "true" : undefined}
      className={cn(
        "flex shrink-0 items-center gap-0.5 border-b border-border px-2 py-1",
        // One row, except with text on every button.
        allText ? "flex-wrap" : "flex-nowrap",
        tight && "gap-0 [&_[data-slot=button][data-size=icon-sm]]:size-7",
      )}
    >
      {/* Reply */}
      <ActionTooltip label={tip(t("reply"), "reply")}>
        <Button aria-label={t("reply")} variant="ghost" size={buttonSize(primaryText)} className="shrink-0 gap-1.5" disabled={disabled} onClick={handleReply}>
          <Reply className="size-4" />
          {primaryText && <span>{t("reply")}</span>}
        </Button>
      </ActionTooltip>

      {/* Reply All — disabled for 1-to-1 conversations */}
      <ActionTooltip label={tip(t("replyAll"), "replyAll")}>
        <Button aria-label={t("replyAll")} variant="ghost" size={buttonSize(primaryText)} className="shrink-0 gap-1.5" disabled={disabled || isDirectConversation} onClick={handleReplyAll}>
          <ReplyAll className="size-4" />
          {primaryText && <span>{t("replyAll")}</span>}
        </Button>
      </ActionTooltip>

      {/* Forward, with Forward as attachment under its arrow */}
      <ForwardMenu
        disabled={disabled}
        showLabel={primaryText}
        size={buttonSize(primaryText)}
        tooltip={tip(t("forward"), "forward")}
        onForward={handleForward}
        onForwardAsAttachment={() => {
          if (data) void forwardAsAttachment(data);
        }}
      />

      <div className="mx-0.5 h-5 w-px shrink-0 bg-border" />

      {/* Delete */}
      <ActionTooltip label={tip(deleteLabel, "delete")}>
      <Button aria-label={deleteLabel} variant="ghost" size={buttonSize(allText)} className="shrink-0 gap-1.5" disabled={disabled} onClick={handleDelete}>
        {shouldAnimate ? (
          <AnimatePresence mode="wait" initial={false}>
            <motion.span
              key={actionFeedback === "delete" ? "delete-busy" : "delete-idle"}
              data-testid="message-action-delete-feedback-transition"
              data-motion-props={serializedFeedbackMotionProps}
              initial="initial"
              animate="animate"
              exit="exit"
              variants={feedbackMotionProps}
              className="inline-flex"
            >
              {actionFeedback === "delete" ? (
                <Loader2 className="size-4 animate-spin" />
              ) : (
                <Trash2 className="size-4" />
              )}
            </motion.span>
          </AnimatePresence>
        ) : (
          <Trash2 className="size-4" />
        )}
        {allText && <span>{deleteLabel}</span>}
      </Button>
      </ActionTooltip>

      {/* Archive */}
      <ActionTooltip label={tip(t("archive"), "archive")}>
      <Button aria-label={t("archive")} variant="ghost" size={buttonSize(allText)} className="shrink-0 gap-1.5" disabled={disabled || !archiveFolder || activeFolder === archiveFolder} onClick={handleArchive}>
        {shouldAnimate ? (
          <AnimatePresence mode="wait" initial={false}>
            <motion.span
              key={actionFeedback === "archive" ? "archive-busy" : "archive-idle"}
              data-testid="message-action-archive-feedback-transition"
              data-motion-props={serializedFeedbackMotionProps}
              initial="initial"
              animate="animate"
              exit="exit"
              variants={feedbackMotionProps}
              className="inline-flex"
            >
              {actionFeedback === "archive" ? (
                <Loader2 className="size-4 animate-spin" />
              ) : (
                <Archive className="size-4" />
              )}
            </motion.span>
          </AnimatePresence>
        ) : (
          <Archive className="size-4" />
        )}
        {allText && <span>{t("archive")}</span>}
      </Button>
      </ActionTooltip>

      {/* Move to */}
      {shouldAnimate ? (
        <AnimatePresence mode="wait" initial={false}>
          <motion.span
            key={actionFeedback === "move" ? "move-busy" : "move-idle"}
            data-testid="message-action-move-feedback-transition"
            data-motion-props={serializedFeedbackMotionProps}
            initial="initial"
            animate="animate"
            exit="exit"
            variants={feedbackMotionProps}
            className="inline-flex"
          >
            {actionFeedback === "move" ? (
              movePlaceholder(true)
            ) : disabled ? (
              movePlaceholder(false)
            ) : (
              moveMenu((toFolder) => {
                setActionFeedback("move");
                moveMessage.mutate(
                  { fromFolder: activeFolder, toFolder, uid: data.uid },
                  { onSettled: () => setActionFeedback(null) },
                );
              })
            )}
          </motion.span>
        </AnimatePresence>
      ) : disabled ? (
        movePlaceholder(false)
      ) : (
        moveMenu((toFolder) => {
          moveMessage.mutate({ fromFolder: activeFolder, toFolder, uid: data.uid });
        })
      )}

      {/* Junk / Not Junk */}
      {inSpam ? (
        <ActionTooltip label={t("notJunkHint")}>
          <Button aria-label={t("notJunk")} variant="ghost" size={buttonSize(allText)} className="shrink-0 gap-1.5" disabled={disabled} onClick={handleNotJunk}>
            <ShieldCheck className="size-4" />
            {allText && <span>{t("notJunkShort")}</span>}
          </Button>
        </ActionTooltip>
      ) : (
        <ActionTooltip label={tip(t("markAsJunk"), "spam")}>
          <Button aria-label={t("markAsJunk")} variant="ghost" size={buttonSize(allText)} className="shrink-0 gap-1.5" disabled={disabled} onClick={handleJunk}>
            <ShieldOff className="size-4" />
            {allText && <span>{t("junk")}</span>}
          </Button>
        </ActionTooltip>
      )}

      {!overflow && (
        <>
      {/* Star/Unstar */}
      <ActionTooltip label={tip(starLabel, "star")}>
      <Button aria-label={starLabel} variant="ghost" size={buttonSize(allText)} className="shrink-0 gap-1.5" disabled={disabled} onClick={handleToggleStar}>
        {shouldAnimate ? (
          <AnimatePresence mode="wait" initial={false}>
            <motion.span
              key={isFlagged ? "flagged" : "unflagged"}
              data-testid="message-action-star-feedback-transition"
              data-motion-props={serializedFeedbackMotionProps}
              initial="initial"
              animate="animate"
              exit="exit"
              variants={feedbackMotionProps}
              className="inline-flex"
            >
              {isFlagged ? (
                <Star className="size-4 fill-amber-400 text-amber-400" />
              ) : (
                <Star className="size-4" />
              )}
            </motion.span>
          </AnimatePresence>
        ) : isFlagged ? (
          <Star className="size-4 fill-amber-400 text-amber-400" />
        ) : (
          <Star className="size-4" />
        )}
        {allText && <span>{starLabel}</span>}
      </Button>
      </ActionTooltip>

      {/* Mark read/unread */}
      <ActionTooltip label={tip(readLabel, isSeen ? "markUnread" : "markRead")}>
      <Button aria-label={readLabel} variant="ghost" size={buttonSize(allText)} className="shrink-0 gap-1.5" disabled={disabled} onClick={handleToggleRead}>
        {shouldAnimate ? (
          <AnimatePresence mode="wait" initial={false}>
            <motion.span
              key={isSeen ? "seen" : "unseen"}
              data-testid="message-action-read-feedback-transition"
              data-motion-props={serializedFeedbackMotionProps}
              initial="initial"
              animate="animate"
              exit="exit"
              variants={feedbackMotionProps}
              className="inline-flex"
            >
              {/* The icon shows the action: a closed envelope marks unread, an open one read. */}
              {isSeen ? (
                <Mail className="size-4" />
              ) : (
                <MailOpen className="size-4" />
              )}
            </motion.span>
          </AnimatePresence>
        ) : isSeen ? (
          <Mail className="size-4" />
        ) : (
          <MailOpen className="size-4" />
        )}
        {allText && <span>{isSeen ? t("unread") : t("read")}</span>}
      </Button>
      </ActionTooltip>
        </>
      )}

      {/* Tags */}
      {/* (in a narrow bar its list opens from the ⋯ menu's Tags item) */}
      {data && (
        <TagPicker
          folder={activeFolder}
          uid={data.uid}
          open={tagMenuOpen}
          onOpenChange={setTagMenuOpen}
          showLabel={allText}
          tooltip={tip(tg("tags"), "label")}
          hideButton={overflow}
        />
      )}

      {/* More: Snooze (in the Snoozed folder a new time, and Unsnooze), Print, Download (.eml), Export conversation (mbox), Make task */}
      <MessageMoreMenu
        disabled={disabled}
        showLabel={allText}
        snoozeOpen={!!snoozeMenuOpen}
        onSnoozeOpenChange={setSnoozeMenuOpen}
        snoozeDisabled={activeFolder === "Trash"}
        onSnooze={(at) => {
          if (data) snoozeWithUndo(activeFolder, [data.uid], at);
        }}
        onUnsnooze={inSnoozed ? () => data && unsnoozeNow([data.uid]) : undefined}
        onPrint={() => {
          if (data) printMessage(data);
        }}
        onDownloadEml={() => {
          if (data) downloadEml(data);
        }}
        onExportMbox={() => {
          if (data) void exportMbox({ kind: "thread", folder: data.folder_id, uid: data.uid });
        }}
        onMakeTask={handleMakeTask}
        onFilterLike={data?.from_address ? () => setFilterSource(sourceFromSender(data.from_address)) : undefined}
        notes={
          data && noteFromMail.actions
            ? {
                onSave: () => noteFromMail.actions?.save({ folderId: data.folder_id, uid: data.uid }),
                onAdd: () => noteFromMail.actions?.add({ folderId: data.folder_id, uid: data.uid }),
              }
            : undefined
        }
        mute={data ? { muted: !!mutedThread, onToggle: handleToggleMute } : undefined}
        followUp={
          data
            ? {
                current: followUp,
                canSet: ownMessage,
                onSet: (days) => setFollowUp(activeFolder, data.uid, days),
                onRemove: () => followUp && removeFollowUp(followUp),
              }
            : undefined
        }
        extraItems={
          overflow
            ? [
                {
                  key: "star",
                  icon: isFlagged ? <Star className="size-3.5 fill-amber-400 text-amber-400" /> : <Star className="size-3.5" />,
                  label: starLabel,
                  onSelect: handleToggleStar,
                  shortcut: shortcutHint(bindings, "star"),
                },
                {
                  key: "read",
                  icon: isSeen ? <Mail className="size-3.5" /> : <MailOpen className="size-3.5" />,
                  label: readLabel,
                  onSelect: handleToggleRead,
                  shortcut: shortcutHint(bindings, isSeen ? "markUnread" : "markRead"),
                },
                ...(data
                  ? [{ key: "tags", icon: <Tag className="size-3.5" />, label: tg("tags"), onSelect: () => setTagMenuOpen(true), shortcut: shortcutHint(bindings, "label") }]
                  : []),
              ]
            : undefined
        }
      />
      {filterSource && <CreateFilterDialog source={filterSource} onClose={() => setFilterSource(null)} />}
      {noteFromMail.dialog}
    </AnimatedDiv>
    </ActionTooltipProvider>
  );
}

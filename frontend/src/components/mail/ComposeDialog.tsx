"use client";

import { useQueryClient, type InfiniteData } from "@tanstack/react-query";
import type { MessagesResponse } from "@/types/message";
import { forgetDraft, rememberDraft } from "@/lib/recentDrafts";
import { useAuthStore } from "@/stores/useAuthStore";
import { Fragment, useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Dialog } from "radix-ui";
import { AnimatePresence, motion } from "framer-motion";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import {
  Send,
  X,
  AlertTriangle,
  Paperclip,
  FolderOpen,
  Loader2,
  Save,
  Maximize2,
  Minimize2,
  Upload,
  FileText,
  Code,
  PenLine,
  Lock,
  LockOpen,
  ShieldCheck,
} from "lucide-react";
import { toast } from "sonner";
import {
  useComposeStore,
  replaceSignatureInBody,
  removeSignatureFromBody,
  injectSignature,
  bodyHasContent,
} from "@/stores/useComposeStore";
import {
  useEnqueueOutbox,
  useCancelOutbox,
  useSaveDraft,
  useUploadAttachment,
  useDeleteAttachment,
  useDeleteDraft,
  fetchPgpBody,
  type SendParams,
} from "@/hooks/useCompose";
import { useIdentities } from "@/hooks/useIdentities";
import { usePgpKeys, useServerCapability } from "@/hooks/usePgp";
import { signContent, encryptMessage } from "@/lib/pgp/client";
import { lookupWkd } from "@/lib/pgp/wkd";
import type { PgpKeyRecord, PgpSendRequest } from "@/types/pgp";
import { useDisplayPreferences } from "@/hooks/useDisplayPreferences";
import { cn } from "@/lib/utils";
import { useFloatingWindow } from "@/hooks/useFloatingWindow";
import { useUiStore } from "@/stores/useUiStore";
import { eventMatchesAny } from "@/lib/shortcuts/engine";
import { resolveBindings } from "@/lib/shortcuts/presets";
import { useIsMobile } from "@/hooks/useIsMobile";
import { createFadeSlideVariants, createScaleFadeVariants } from "@/lib/motion/variants";
import { getMotionTokens } from "@/lib/motion/config";
import {
  countRecipients,
  formatFileSize,
  stripHtml,
  generateId,
  DiscardAlertDialog,
  AttachmentPreviewDialog,
  AttachmentReminderDialog,
  PgpPassphraseDialog,
  MissingKeysDialog,
  SendLaterMenu,
  FollowUpMenu,
} from "./ComposeDialog/index";
import { needsAttachmentReminder } from "@/lib/attachmentReminder";
import { formatSendTime } from "@/lib/sendLater";
import { RecipientInput } from "./ComposeDialog/RecipientInput";
import { DemoLocked, LOCKED_CLASS } from "@/components/shared/DemoLocked";
import dynamic from "next/dynamic";
import { sanitizeHtml } from "@/lib/sanitize";
import { outgoingHtml } from "@/lib/email-utils";
import { translate, useTranslations } from "@/lib/i18n";
import { useFilesEnabled } from "@/hooks/useFiles";
import { createDefaultLinks, linkUrl, usePublicLinksEnabled } from "@/hooks/useFileSharing";
import { appendLinks, linksBlock } from "@/lib/shareLinks";
import { formatDate } from "@/lib/i18n/format";
import { errorMessage } from "@/lib/apiErrors";
import { AttachFromFilesDialog, fileForAttaching } from "@/components/files/AttachFromFilesDialog";
import { immichFileForAttaching } from "@/hooks/useImmich";
import type { FileEntry, ImmichAsset } from "@/types/files";

const RichTextEditor = dynamic(
  () => import("@/components/mail/RichTextEditor").then((mod) => mod.RichTextEditor),
  { ssr: false }
);

type DraftVars = Parameters<ReturnType<typeof useSaveDraft>["mutateAsync"]>[0];

/** One "could not save" toast per draft: a new failure replaces the old one. */
const saveFailedToastId = (uuid: string) => `draft-save-failed-${uuid}`;

/**
 * A save on close failed. The text is still in the compose store (closing
 * only hides compose) and in rememberDraft: bring compose back if nothing else
 * was opened since, and offer Retry / Discard.
 */
function reportCloseSaveFailed(
  vars: DraftVars,
  reason: string,
  ctx: { reopen: () => void; retryInCompose: () => void; save: (v: DraftVars) => Promise<unknown> },
): void {
  const { uuid } = vars;
  const stillThis = () => useComposeStore.getState().draftId === uuid;
  if (stillThis() && !useComposeStore.getState().isOpen) ctx.reopen();
  const tc = translate("common");
  toast.error(translate("compose.toast")("draftSaveFailed", { error: reason }), {
    id: saveFailedToastId(uuid),
    duration: Infinity,
    action: {
      label: tc("retry"),
      onClick: () => {
        // Compose still holds it: save what is there now and close.
        if (stillThis()) {
          ctx.retryInCompose();
          return;
        }
        // Something else was opened since: save the text as it was.
        ctx
          .save(vars)
          .then(() => toast.success(translate("compose")("draftSaved")))
          .catch((e: unknown) => reportCloseSaveFailed(vars, e instanceof Error ? e.message : String(e), ctx));
      },
    },
    cancel: {
      label: tc("discard"),
      onClick: () => {
        // Close without saving; the draft on the server (if any) stays as it was.
        forgetDraft(uuid);
        if (stillThis()) useComposeStore.getState().reset();
      },
    },
  });
}


/** Plain text as editor HTML: one paragraph per line, the text escaped. */
function plainToHtml(text: string): string {
  const esc = (v: string) => v.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;");
  return text
    .split("\n")
    .map((line) => `<p>${line ? esc(line) : "<br>"}</p>`)
    .join("");
}

/** The pictures on a clipboard or a drop: its files, or its items when those are empty. */
function picturesFrom(data: DataTransfer | null): File[] {
  const fromFiles = Array.from(data?.files ?? []);
  const fromItems = Array.from(data?.items ?? [])
    .filter((i) => i.kind === "file")
    .map((i) => i.getAsFile())
    .filter((f): f is File => !!f);
  return (fromFiles.length > 0 ? fromFiles : fromItems).filter((f) => f.type.startsWith("image/"));
}

export function ComposeDialog() {
  const {
    isOpen,
    mode,
    to,
    cc,
    bcc,
    subject,
    body,
    quotedHtml,
    quotedText,
    inReplyTo,
    references,
    draftId,
    showCc,
    showBcc,
    attachments,
    attachmentsLoading,
    fromIdentityId,
    isHtml,
    signatureHtml,
    signatureEnabled,
    closeCompose,
    setField,
    setShowCc,
    setShowBcc,
    setDraftId,
    setFromIdentityId,
    setIsHtml,
    setSignatureHtml,
    setSignatureEnabled,
    addAttachments,
    removeAttachment,
    reset,
    pgpMode,
    setPgpMode,
    followUpDays,
    setFollowUpDays,
  } = useComposeStore();
  const t = useTranslations("compose");
  const tc = useTranslations("common");

  const enqueueMutation = useEnqueueOutbox();
  const cancelMutation = useCancelOutbox();
  const pgpCapable = useServerCapability("pgp");
  // The public demo refuses uploads: attach and inline images are shown
  // disabled with why (a drop still reaches the server, which says no).
  const demo = useServerCapability("demo", false);
  const { data: pgpKeys } = usePgpKeys();
  const hasPgpKeys = pgpCapable && (pgpKeys?.length ?? 0) > 0;
  const [showPgpPassphraseModal, setShowPgpPassphraseModal] = useState(false);
  const [pgpSending, setPgpSending] = useState(false);
  const saveDraftMutation = useSaveDraft();
  const queryClient = useQueryClient();
  const uploadMutation = useUploadAttachment();
  // Files still going on the message: Send waits, the attach button spins.
  const attachmentsBusy = uploadMutation.isPending || attachmentsLoading > 0;
  const deleteMutation = useDeleteAttachment();
  const deleteDraftMutation = useDeleteDraft();
  const { data: identities } = useIdentities();
  const { data: displayPrefs } = useDisplayPreferences();
  const [draftSaved, setDraftSaved] = useState(false);
  // Why the last draft save failed ("Not saved" in the header); null once a
  // save goes through.
  const [saveError, setSaveError] = useState<string | null>(null);
  // Compose is being opened again after a failed save on close: its text is
  // not saved, so the opening must not mark it as saved.
  const reopenedUnsavedRef = useRef(false);
  // handleSaveAndClose, kept current below (it changes with every edit).
  const saveAndCloseRef = useRef<() => void>(() => {});
  const mutateDraft = saveDraftMutation.mutateAsync;
  // The save on close failed: compose comes back with a Retry / Discard toast.
  // Called from the save's promise, never from an effect.
  const closeSaveFailed = useCallback(
    (vars: DraftVars, reason: string) =>
      reportCloseSaveFailed(vars, reason, {
        reopen: () => {
          reopenedUnsavedRef.current = true;
          useComposeStore.setState({ isOpen: true });
        },
        retryInCompose: () => saveAndCloseRef.current(),
        save: mutateDraft,
      }),
    [mutateDraft],
  );
  const [showDiscardAlert, setShowDiscardAlert] = useState(false);
  // Send / Send later held back by the attachment reminder (sendAt null = now).
  const [attachmentReminder, setAttachmentReminder] = useState<{ sendAt: Date | null } | null>(null);
  // "Send later" time of the send in progress, read by doSend (also after
  // the PGP passphrase prompt in between).
  const sendAtRef = useRef<Date | null>(null);
  const [missingKeysPending, setMissingKeysPending] = useState<{
    recipients: string[];
    pubKeys: string[];
    keyRecord: PgpKeyRecord;
    passphrase: string;
  } | null>(null);
  const [quoteExpanded, setQuoteExpanded] = useState(false);
  const isMobile = useIsMobile();
  const [expanded, setExpanded] = useState(false);
  // Desktop: a movable, resizable window over the app, not a modal dialog, so
  // other mail can be read and copied from while writing.
  const { attachWindow, ...floating } = useFloatingWindow("compose", 640, 620);
  const windowed = !isMobile && !expanded;
  const [previewAttId, setPreviewAttId] = useState<string | null>(null);
  const [isDragging, setIsDragging] = useState(false);
  const dragCounterRef = useRef(0);
  const toInputRef = useRef<HTMLInputElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const lastSavedHashRef = useRef<string>("");
  const [lastSavedHash, setLastSavedHash] = useState("");
  const effectiveAnimationMode = useUiStore((s) => s.effectiveAnimationMode);
  const shouldAnimate = effectiveAnimationMode !== "off";
  const motionTokens = useMemo(() => getMotionTokens(effectiveAnimationMode), [effectiveAnimationMode]);
  // The quoted original is mail HTML shown in the app's own document: sanitize it.
  // One object per quote: React 19 writes the HTML again for a new object, dropping a selection in it.
  const quoteInner = useMemo(() => ({ __html: quotedHtml ? sanitizeHtml(quotedHtml) : "" }), [quotedHtml]);
  const overlayMotionProps = useMemo(() => createFadeSlideVariants(effectiveAnimationMode, "y"), [effectiveAnimationMode]);
  const contentMotionProps = useMemo(() => createScaleFadeVariants(effectiveAnimationMode), [effectiveAnimationMode]);
  const sendFeedbackMotionProps = useMemo(() => createFadeSlideVariants(effectiveAnimationMode, "y"), [effectiveAnimationMode]);
  const serializedSendFeedbackMotionProps = useMemo(() => JSON.stringify(sendFeedbackMotionProps), [sendFeedbackMotionProps]);

  // An untouched automatic signature alone is not worth saving as a draft.
  const hasContent = useCallback(() => {
    return !!(
      to.trim() ||
      cc.trim() ||
      bcc.trim() ||
      subject.trim() ||
      attachments.length > 0 ||
      bodyHasContent(body, signatureHtml, isHtml)
    );
  }, [to, cc, bcc, subject, body, attachments, signatureHtml, isHtml]);

  // Auto-select the default identity when dialog opens and no identity is set,
  // and inject signature into body
  useEffect(() => {
    if (isOpen && fromIdentityId === null && identities && identities.length > 0) {
      // A reopened draft keeps the identity it was written from (its From).
      const draftFrom = useComposeStore.getState().draftFrom?.toLowerCase();
      const defaultIdentity =
        (draftFrom ? identities.find((i) => i.email.toLowerCase() === draftFrom) : undefined) ??
        identities.find((i) => i.is_default) ??
        identities[0];
      setFromIdentityId(defaultIdentity.id);
      // Inject signature from the default identity
      if (defaultIdentity.signature_html && signatureEnabled) {
        setSignatureHtml(defaultIdentity.signature_html);
        setField("body", injectSignature(body, defaultIdentity.signature_html, isHtml));
      }
    }
  }, [isOpen, fromIdentityId, identities, setFromIdentityId]); // eslint-disable-line react-hooks/exhaustive-deps

  // A reply opens with the identity it is answered from (the address the mail
  // came to), so the effect above does not run: that identity's signature goes in once.
  const replySignaturePending = useComposeStore((s) => s.replySignaturePending);
  useEffect(() => {
    if (!isOpen || !replySignaturePending || fromIdentityId === null || !identities) return;
    useComposeStore.setState({ replySignaturePending: false });
    const identity = identities.find((i) => i.id === fromIdentityId);
    if (identity?.signature_html && signatureEnabled) {
      setSignatureHtml(identity.signature_html);
      setField("body", injectSignature(body, identity.signature_html, isHtml));
    }
  }, [isOpen, replySignaturePending, fromIdentityId, identities]); // eslint-disable-line react-hooks/exhaustive-deps

  // Auto-focus: body editor for replies/forwards (To is pre-filled), To field for new messages
  useEffect(() => {
    if (isOpen) {
      const rafId = requestAnimationFrame(() => {
        requestAnimationFrame(() => {
          if (mode === "reply" || mode === "forward") {
            const editor = document.querySelector<HTMLElement>(
              "[data-compose-body] .ProseMirror, [data-compose-body] textarea"
            );
            editor?.focus();
          } else {
            toInputRef.current?.focus();
          }
        });
      });
      return () => cancelAnimationFrame(rafId);
    }
  }, [isOpen, mode]);

  // Compute a simple hash of compose fields for dirty tracking
  const computeHash = useCallback(() => {
    return `${to}|${cc}|${bcc}|${subject}|${body}`;
  }, [to, cc, bcc, subject, body]);

  // Save draft function. When force=true, skip the hash guard (used for explicit save/close).
  // closing: compose is being closed; a failure brings it back (see onCloseSaveFailed).
  const saveDraft = useCallback(
    (force = false, closing = false) => {
      // Skip a redundant autosave tick if one is already in flight - the
      // server serializes saves per UUID anyway, so this just avoids an
      // extra IMAP round trip. Forced saves (close/Cmd+S) always go through,
      // since those are the last chance to persist final edits.
      if (!force && saveDraftMutation.isPending) return;

      const hash = computeHash();
      // Don't save if nothing changed (unless forced) or compose is empty
      if (!force && hash === lastSavedHashRef.current) return;
      if (!hasContent()) return;

      let currentDraftId = draftId;
      if (!currentDraftId) {
        currentDraftId = generateId();
        setDraftId(currentDraftId);
      }

      // Store only the user's typed content - quoted content is reconstructed
      // from the original message (via in_reply_to) when the draft is reopened.
      const draftHtmlBody = isHtml ? body : null;
      const draftTextBody = isHtml ? stripHtml(body) : body;
      // Reopening right after closing shows this, not the version the server
      // is still replacing.
      rememberDraft(currentDraftId, { to, cc, bcc, subject, body, isHtml });
      // Show the new subject and text in the Drafts list at once; the server
      // replaces the draft (under a new UID) a moment later and the list reloads.
      const source = useComposeStore.getState().draftSource;
      if (source) {
        const preview = (isHtml ? stripHtml(body) : body).replace(/\s+/g, " ").trim().slice(0, 200);
        queryClient.setQueryData<InfiniteData<MessagesResponse>>(["messages", source.folder], (old) =>
          old
            ? {
                ...old,
                pages: old.pages.map((page) => ({
                  ...page,
                  messages: page.messages.map((m) => (m.uid === source.uid ? { ...m, subject, snippet: preview } : m)),
                })),
              }
            : old,
        );
      }
      const uuid = currentDraftId;
      const vars = {
        uuid,
        to,
        cc,
        bcc,
        subject,
        textBody: draftTextBody,
        htmlBody: draftHtmlBody,
        inReplyTo: inReplyTo,
        references: references,
        // Kept in the draft (its From), so reopening it keeps the identity.
        fromIdentityId,
      };
      // mutateAsync, not mutate: mutate's callbacks only run for the latest
      // call, and a failed save must never go unnoticed.
      saveDraftMutation
        .mutateAsync(vars)
        .then((res) => {
          // The saved copy has a new UID: later saves update that list row.
          const src = useComposeStore.getState().draftSource;
          if (src && res?.uid) useComposeStore.setState({ draftSource: { folder: src.folder, uid: res.uid } });
          lastSavedHashRef.current = hash;
          setLastSavedHash(hash);
          setSaveError(null);
          toast.dismiss(saveFailedToastId(uuid));
          setDraftSaved(true);
          setTimeout(() => setDraftSaved(false), 3000);
        })
        .catch((error: unknown) => {
          const reason = error instanceof Error ? error.message : String(error);
          setSaveError(reason);
          if (closing) closeSaveFailed(vars, reason);
        });
    },
    [
      computeHash,
      hasContent,
      to,
      cc,
      bcc,
      subject,
      body,
      isHtml,
      draftId,
      setDraftId,
      inReplyTo,
      references,
      fromIdentityId,
      saveDraftMutation,
      queryClient,
      closeSaveFailed,
    ]
  );

  // Auto-save every 15s when dialog is open
  useEffect(() => {
    if (!isOpen) return;
    const interval = setInterval(() => {
      saveDraft();
    }, 15000);
    return () => clearInterval(interval);
  }, [isOpen, saveDraft]);

  // Reset saved hash when dialog opens
  useEffect(() => {
    if (isOpen) {
      // Back after a failed save on close: still unsaved, keep the saved hash.
      if (reopenedUnsavedRef.current) {
        reopenedUnsavedRef.current = false;
        return;
      }
      const h = computeHash();
      lastSavedHashRef.current = h;
      setLastSavedHash(h);
      setSaveError(null);
    }
  }, [isOpen]); // eslint-disable-line react-hooks/exhaustive-deps

  // Enqueues the message on the server-side outbox (POST /api/outbox) and
  // shows the undo toast. The server owns the actual send timing - undo
  // deletes the queued entry - so a closed tab or crashed browser can no
  // longer silently drop a send the way the old client setTimeout did.
  /**
   * Images placed in the text that are no longer in it: delete them from the
   * draft, or they would be sent as attachments. Done on save-and-close and
   * before sending (not while typing, so Undo can still bring an image back).
   */
  const pruneRemovedInlineImages = useCallback(async () => {
    const state = useComposeStore.getState();
    const id = state.draftId;
    if (!id) return;
    const html = state.body;
    const orphans = state.attachments.filter((a) => a.inline && !html.includes(`/attachments/${a.id}/content`));
    await Promise.all(
      orphans.map(
        (a) =>
          new Promise<void>((resolve) =>
            deleteMutation.mutate(
              { draftId: id, attachmentId: a.id },
              { onSuccess: () => { useComposeStore.getState().removeAttachment(a.id); resolve(); }, onError: () => resolve() },
            ),
          ),
      ),
    );
  }, [deleteMutation]);

  // Compose fields aren't cleared until the undo window passes, so
  // clicking Undo reopens the dialog with the original content intact.
  /**
   * Send through the Outbox. `pgp` (OpenPGP) signs or encrypts the message's
   * body once the draft is saved: the server builds it (text, HTML, inline
   * images, attachments) and the browser signs or encrypts exactly that.
   */
  const doSend = useCallback((pgp?: ((params: SendParams) => Promise<PgpSendRequest>) | null) => {
    const sendAt = sendAtRef.current;
    sendAtRef.current = null;
    let plainText: string;
    let sendHtml: string | null;
    if (isHtml) {
      // Only the user's own part as in the editor; the quote keeps its own look.
      const fullHtml = outgoingHtml(body) + (quotedHtml ?? "");
      plainText = stripHtml(body) + (quotedText ? "\n" + quotedText : "");
      // Convert preview URLs back to cid: references for the email MIME body
      sendHtml = fullHtml.replace(
        /(?:https?:\/\/[^/"']+)?(?:\/[^"'\s]*)?\/api\/drafts\/[^/]+\/attachments\/([^/?"']+)\/content(?:\?[^"'\s)]*)?/g,
        (_match, attId) => `cid:${attId}`
      );
    } else {
      plainText = body + (quotedText ? "\n" + quotedText : "");
      sendHtml = null;
    }
    // A message sent later is first saved as a draft, so cancelling it in
    // the Outbox puts it back in Drafts (it stays there until sent, like an
    // undoable send).
    const saveForLater = async (): Promise<string | null> => {
      if (!sendAt) return draftId;
      const id = draftId ?? generateId();
      if (!draftId) setDraftId(id);
      rememberDraft(id, { to, cc, bcc, subject, body, isHtml });
      await saveDraftMutation.mutateAsync({
        uuid: id,
        to,
        cc,
        bcc,
        subject,
        textBody: isHtml ? stripHtml(body) : body,
        htmlBody: isHtml ? body : null,
        inReplyTo,
        references,
        fromIdentityId,
      });
      return id;
    };
    // Removed inline images must not go along as attachments.
    void pruneRemovedInlineImages().then(saveForLater).then(async (sendDraftId) => {
      const params: SendParams = {
        to,
        cc,
        bcc,
        subject,
        body: plainText,
        htmlBody: sendHtml,
        inReplyTo,
        references,
        draftId: sendDraftId,
        fromIdentityId,
        sendAt,
        followUpDays,
      };
      let pgpParams: PgpSendRequest | null = null;
      if (pgp) {
        try {
          pgpParams = await pgp(params);
        } catch (e) {
          // Nothing was queued: back to the message.
          toast.error(e instanceof Error ? e.message : translate("compose.pgp")("failed"));
          useComposeStore.setState({ isOpen: true });
          return;
        }
      }
      enqueueMutation.mutate({ ...params, pgp: pgpParams }, {
        onSuccess: (data) => {
          const tt = translate("compose.toast");
          const undoLabel = translate("common")("undo");
          if (data.replaced_scheduled) {
            toast.info(tt("alsoScheduled"));
          }
          if (sendAt) {
            // Undo for a few seconds reopens the message as it was; after
            // that it is cancelled from the Outbox.
            const clearTimer = setTimeout(() => {
              toast.dismiss(`outbox-${data.id}`);
              reset();
            }, 6000);
            toast.success(tt("scheduledFor", { time: formatSendTime(sendAt) }), {
              id: `outbox-${data.id}`,
              duration: 6500,
              action: {
                label: undoLabel,
                onClick: () => {
                  clearTimeout(clearTimer);
                  cancelMutation.mutate(data.id);
                  useComposeStore.setState({ isOpen: true });
                },
              },
            });
            return;
          }
          const delayMs = (displayPrefs?.undo_send_delay ?? 5) * 1000;
          if (delayMs === 0) {
            toast.success(tt("sent"));
            reset();
            return;
          }
          const label = tt("sendingMessage", { mode: pgpParams?.mode ?? "none" });
          const clearTimer = setTimeout(() => {
            toast.dismiss(`outbox-${data.id}`);
            reset();
          }, delayMs);
          toast(label, {
            id: `outbox-${data.id}`,
            duration: delayMs + 500,
            action: {
              label: undoLabel,
              onClick: () => {
                clearTimeout(clearTimer);
                cancelMutation.mutate(data.id);
                useComposeStore.setState({ isOpen: true });
              },
            },
          });
        },
        onError: (error) => {
          toast.error(translate("compose.toast")("queueFailed", { error: error.message }));
          // Nothing was queued (e.g. an address that is not one): back to the message.
          useComposeStore.setState({ isOpen: true });
        },
      });
    }).catch((error: unknown) => {
      // Saving the draft for a later send failed: nothing was queued.
      toast.error(translate("compose.toast")("saveForLaterFailed", { error: error instanceof Error ? error.message : String(error) }));
      useComposeStore.setState({ isOpen: true });
    });
  }, [
    pruneRemovedInlineImages,
    to,
    cc,
    bcc,
    subject,
    body,
    quotedHtml,
    quotedText,
    isHtml,
    inReplyTo,
    references,
    draftId,
    setDraftId,
    saveDraftMutation,
    fromIdentityId,
    followUpDays,
    displayPrefs,
    enqueueMutation,
    cancelMutation,
    reset,
  ]);

  // Handle PGP signing/encryption before the actual send.
  const doEncryptAndSend = useCallback(async (
    pubKeys: string[],
    keyRecord: PgpKeyRecord,
    passphrase: string,
  ) => {
    closeCompose();
    doSend(async (params) => {
      // The whole body (text, HTML, attachments) encrypted, signed inside.
      const { part } = await fetchPgpBody(params);
      const { ciphertext } = await encryptMessage({
        publicKeyArmoreds: pubKeys,
        content: part,
        privateKeyArmored: keyRecord.private_key_enc,
        passphrase,
      });
      return { mode: "encrypt", signature: null, ciphertext, micalg: "pgp-sha256", signed_part: null };
    });
  }, [closeCompose, doSend]);

  const handleMissingKeysConfirm = useCallback(async () => {
    if (!missingKeysPending) return;
    const { pubKeys, keyRecord, passphrase } = missingKeysPending;
    setMissingKeysPending(null);
    setPgpSending(true);
    try {
      await doEncryptAndSend(pubKeys, keyRecord, passphrase);
    } catch (e) {
      toast.error(e instanceof Error ? e.message : translate("compose.pgp")("failed"));
    } finally {
      setPgpSending(false);
    }
  }, [missingKeysPending, doEncryptAndSend]);

  const handlePgpSend = useCallback(async (passphrase: string) => {
    setShowPgpPassphraseModal(false);
    if (!pgpKeys || pgpKeys.length === 0) return;

    setPgpSending(true);
    try {
      const key = pgpKeys[0];
      const keyRecord = await (await import("@/lib/api")).apiGet<PgpKeyRecord>(`/pgp/keys/${key.id}`);
      if (pgpMode === "sign") {
        closeCompose();
        doSend(async (params) => {
          // RFC 3156: the signature covers the body exactly as it is sent.
          const { part } = await fetchPgpBody(params);
          const { signature, micalg } = await signContent({
            privateKeyArmored: keyRecord.private_key_enc,
            passphrase,
            part,
          });
          return { mode: "sign", signature, ciphertext: null, micalg, signed_part: part };
        });
      } else {
        // Encrypt: look up recipient public keys via WKD.
        const senderEmail = identities?.find((i) => i.id === fromIdentityId)?.email ?? "";
        const recipients = [...new Set(
          [...to.split(","), ...cc.split(","), ...bcc.split(",")]
            .map((r) => r.trim())
            .filter((r) => r && r !== senderEmail)
        )];

        const results = await Promise.all(
          recipients.map((r) => lookupWkd(r).catch(() => null))
        );

        const pubKeys: string[] = [key.public_key];
        const missingRecipients: string[] = [];
        for (let i = 0; i < recipients.length; i++) {
          if (results[i]) {
            pubKeys.push(results[i]!);
          } else {
            missingRecipients.push(recipients[i]);
          }
        }

        if (missingRecipients.length > 0) {
          // Pause and show the missing-keys dialog; resume via handleMissingKeysConfirm.
          setMissingKeysPending({ recipients: missingRecipients, pubKeys, keyRecord, passphrase });
          return;
        }

        await doEncryptAndSend(pubKeys, keyRecord, passphrase);
      }
    } catch (e) {
      toast.error(e instanceof Error ? e.message : translate("compose.pgp")("failed"));
    } finally {
      setPgpSending(false);
    }
  }, [pgpMode, pgpKeys, to, cc, bcc, closeCompose, doSend, doEncryptAndSend, fromIdentityId, identities]);

  // Send now (sendAt null) or later, once the attachment reminder is past.
  const proceedSend = useCallback((sendAt: Date | null) => {
    sendAtRef.current = sendAt;

    // If PGP mode is active and we have keys, prompt for passphrase first.
    if (pgpMode !== "off" && hasPgpKeys) {
      setShowPgpPassphraseModal(true);
      return;
    }

    closeCompose();
    doSend();
  }, [closeCompose, doSend, pgpMode, hasPgpKeys]);

  const handleSend = useCallback((sendAt: Date | null = null) => {
    if (!to.trim() && !cc.trim() && !bcc.trim()) return;
    // Not without the files still going on it (a forward's, or ones picked).
    if (useComposeStore.getState().attachmentsLoading > 0 || uploadMutation.isPending) return;

    if (needsAttachmentReminder(body, isHtml, attachments.length)) {
      setAttachmentReminder({ sendAt });
      return;
    }
    proceedSend(sendAt);
  }, [to, cc, bcc, body, isHtml, attachments.length, proceedSend, uploadMutation.isPending]);

  const handleDiscard = useCallback(() => {
    if (hasContent()) {
      setShowDiscardAlert(true);
    } else {
      reset();
    }
  }, [hasContent, reset]);

  const confirmDiscard = useCallback(() => {
    setShowDiscardAlert(false);
    if (draftId) {
      forgetDraft(draftId);
      deleteDraftMutation.mutate(draftId);
    }
    reset();
  }, [draftId, deleteDraftMutation, reset]);

  // Save draft and close the dialog without discarding.
  const handleSaveAndClose = useCallback(() => {
    // Only save if the user actually changed something - pre-filled reply fields
    // (to/subject) count as content but not as a reason to save a draft.
    if (hasContent() && computeHash() !== lastSavedHashRef.current) {
      saveDraft(true, true);
    }
    void pruneRemovedInlineImages();
    closeCompose();
  }, [hasContent, saveDraft, closeCompose, computeHash, pruneRemovedInlineImages]);

  // Back in the Android app closes compose through this, so the draft is saved
  // exactly as when the window is closed by hand.
  // Registered once with a stable wrapper: handleSaveAndClose changes with every
  // compose edit, and setting the store on each change would re-render in a loop.
  useEffect(() => {
    saveAndCloseRef.current = handleSaveAndClose;
  }, [handleSaveAndClose]);
  useEffect(() => {
    useComposeStore.setState({ saveAndClose: () => saveAndCloseRef.current() });
    return () => useComposeStore.setState({ saveAndClose: null });
  }, []);

  const handleKeyDown = useCallback(
    (e: React.KeyboardEvent) => {
      // Send: the key of the shortcut set (Ctrl/⌘+Enter in all of them; none when shortcuts are off).
      const preset = useUiStore.getState().shortcutPreset;
      if (eventMatchesAny(resolveBindings(preset).send, e.nativeEvent)) {
        e.preventDefault();
        handleSend();
      }
      if ((e.metaKey || e.ctrlKey) && e.key === "s") {
        e.preventDefault();
        saveDraft(true);
      }
    },
    [handleSend, saveDraft]
  );

  const handleAttachFiles = useCallback(() => {
    fileInputRef.current?.click();
  }, []);

  /** Files onto the draft (the file picker, Attach from Files), one request each. */
  const attachFiles = useCallback(
    (files: File[]) => {
      if (files.length === 0) return;

      // Ensure we have a draft ID for uploads
      let currentDraftId = draftId;
      if (!currentDraftId) {
        currentDraftId = generateId();
        setDraftId(currentDraftId);
      }

      uploadMutation.mutate(
        {
          draftId: currentDraftId,
          files,
          // Each file as it is on the server, also when a later one fails.
          onUploaded: (atts) =>
            addAttachments(
              atts.map((a) => ({
                id: a.id,
                filename: a.filename,
                contentType: a.content_type,
                size: a.size,
              }))
            ),
        },
        {
          onError: (error) => {
            toast.error(translate("compose.toast")("uploadFailed", { error: error.message }));
          },
        }
      );

    },
    [draftId, setDraftId, uploadMutation, addAttachments]
  );

  const handleFileSelected = useCallback(
    (e: React.ChangeEvent<HTMLInputElement>) => {
      attachFiles(Array.from(e.target.files ?? []));
      // Reset the input so the same file can be re-selected
      e.target.value = "";
    },
    [attachFiles]
  );

  // Attach from Files (FILES_ENABLED): the chosen files' bytes go on the draft like any other file.
  const filesOn = useFilesEnabled();
  // Insert image may also take a picture from Files or Immich (the menu
  // offers Immich once it knows an account is connected).
  const immichOn = useServerCapability("immich", false);
  const imageSources = useMemo(() => ({ files: filesOn, immich: immichOn }), [filesOn, immichOn]);
  const [pickingFromFiles, setPickingFromFiles] = useState(false);
  const [fetchingFromFiles, setFetchingFromFiles] = useState(false);
  const attachFromFiles = useCallback(
    async (entries: FileEntry[]) => {
      setPickingFromFiles(false);
      setFetchingFromFiles(true);
      try {
        // One at a time, each checked against the attachment limit before its bytes are fetched.
        const files: File[] = [];
        for (const entry of entries) files.push(await fileForAttaching(entry));
        attachFiles(files);
      } catch (error) {
        toast.error(translate("compose.toast")("uploadFailed", { error: errorMessage(error) }));
      } finally {
        setFetchingFromFiles(false);
      }
    },
    [attachFiles]
  );

  /** Photos picked in Immich: their originals fetched through Rave, then attached like uploads. */
  const attachFromImmich = useCallback(
    async (assets: ImmichAsset[]) => {
      setPickingFromFiles(false);
      setFetchingFromFiles(true);
      try {
        const files: File[] = [];
        for (const a of assets) files.push(await immichFileForAttaching(a));
        attachFiles(files);
      } catch (error) {
        toast.error(translate("compose.toast")("uploadFailed", { error: errorMessage(error) }));
      } finally {
        setFetchingFromFiles(false);
      }
    },
    [attachFiles]
  );

  // Insert links (#118): a public link (the server's default expiry) for each file, at the end of the body.
  const linksOn = usePublicLinksEnabled();
  const insertLinks = useCallback(
    async (entries: FileEntry[]) => {
      setPickingFromFiles(false);
      setFetchingFromFiles(true);
      try {
        const made = await createDefaultLinks(entries.map((e) => e.id));
        const links = [];
        let until: number | null = null;
        for (const [i, link] of made.entries()) {
          if (link.expires_at) until = until === null ? link.expires_at : Math.min(until, link.expires_at);
          links.push({ name: entries[i].name, size: formatFileSize(entries[i].size), url: linkUrl(link.token) });
        }
        const state = useComposeStore.getState();
        const note = until ? translate("files.share")("linksUntil", { date: formatDate(until * 1000) }) : undefined;
        setField("body", appendLinks(state.body, linksBlock(links, state.isHtml, note), state.isHtml));
        toast.success(translate("files.share")("linksInserted", { count: links.length }));
      } catch (error) {
        toast.error(errorMessage(error));
      } finally {
        setFetchingFromFiles(false);
      }
    },
    [setField]
  );

  const handleImageUpload = useCallback(
    async (file: File): Promise<string | null> => {
      // Ensure we have a draft ID for the upload
      let currentDraftId = draftId;
      if (!currentDraftId) {
        currentDraftId = generateId();
        setDraftId(currentDraftId);
      }

      return new Promise((resolve) => {
        uploadMutation.mutate(
          { draftId: currentDraftId!, files: [file] },
          {
            onSuccess: (data) => {
              if (data.attachments.length > 0) {
                const att = data.attachments[0];
                addAttachments([
                  {
                    id: att.id,
                    filename: att.filename,
                    contentType: att.content_type,
                    size: att.size,
                    inline: true,
                  },
                ]);
                // Return a preview URL that the browser can render.
                // The send flow converts these back to cid: references.
                // An <img> cannot send the active-account header, so the account
                // goes in the query (as for attachment previews); without it the
                // image request was refused and the picture showed broken.
                const accountId = useAuthStore.getState().activeAccountId;
                resolve(
                  `${process.env.NEXT_PUBLIC_BASE_PATH || ""}/api/drafts/${currentDraftId}/attachments/${att.id}/content` +
                    (accountId ? `?account_id=${encodeURIComponent(accountId)}` : "")
                );
              } else {
                resolve(null);
              }
            },
            onError: (error) => {
              toast.error(translate("compose.toast")("imageUploadFailed", { error: error.message }));
              resolve(null);
            },
          }
        );
      });
    },
    [draftId, setDraftId, uploadMutation, addAttachments]
  );

  const handleRemoveAttachment = useCallback(
    (attachmentId: string) => {
      if (!draftId) return;
      deleteMutation.mutate(
        { draftId, attachmentId },
        {
          onSuccess: () => {
            removeAttachment(attachmentId);
          },
          onError: (error) => {
            toast.error(translate("compose.toast")("removeAttachmentFailed", { error: error.message }));
          },
        }
      );
    },
    [draftId, deleteMutation, removeAttachment]
  );

  const handleDragEnter = useCallback((e: React.DragEvent) => {
    e.preventDefault();
    e.stopPropagation();
    dragCounterRef.current += 1;
    if (e.dataTransfer.types.includes("Files")) {
      setIsDragging(true);
    }
  }, []);

  const handleDragLeave = useCallback((e: React.DragEvent) => {
    e.preventDefault();
    e.stopPropagation();
    dragCounterRef.current -= 1;
    if (dragCounterRef.current === 0) {
      setIsDragging(false);
    }
  }, []);

  const handleDragOver = useCallback((e: React.DragEvent) => {
    e.preventDefault();
    e.stopPropagation();
  }, []);

  const handleDrop = useCallback(
    (e: React.DragEvent) => {
      e.preventDefault();
      e.stopPropagation();
      setIsDragging(false);
      dragCounterRef.current = 0;

      const files = Array.from(e.dataTransfer.files);
      if (files.length === 0) return;

      let currentDraftId = draftId;
      if (!currentDraftId) {
        currentDraftId = generateId();
        setDraftId(currentDraftId);
      }

      uploadMutation.mutate(
        {
          draftId: currentDraftId,
          files,
          // Each file as it is on the server, also when a later one fails.
          onUploaded: (atts) =>
            addAttachments(
              atts.map((a) => ({
                id: a.id,
                filename: a.filename,
                contentType: a.content_type,
                size: a.size,
              }))
            ),
        },
        {
          onSuccess: (data) => {
            toast.success(translate("compose.toast")("filesAttached", { count: data.attachments.length }));
          },
          onError: (error) => {
            toast.error(translate("compose.toast")("uploadFailed", { error: error.message }));
          },
        }
      );
    },
    [draftId, setDraftId, uploadMutation, addAttachments]
  );

  const handleToggleHtml = useCallback(() => {
    // The signature goes along as a signature (a block in HTML, "-- " text in
    // plain text), so switching identity or the signature button still find it.
    const withoutSignature = removeSignatureFromBody(body, isHtml);
    const signature = signatureEnabled && signatureHtml && withoutSignature !== body ? signatureHtml : "";
    if (isHtml) {
      // HTML → plain text: strip tags
      const text = stripHtml(signature ? withoutSignature : body);
      setField("body", signature ? injectSignature(text, signature, false) : text);
    } else {
      // Plain text → HTML: wrap lines in <p> tags
      const html = plainToHtml(signature ? withoutSignature : body);
      setField("body", signature ? injectSignature(html, signature) : html);
    }
    setIsHtml(!isHtml);
  }, [isHtml, body, setField, setIsHtml, signatureEnabled, signatureHtml]);

  const previewAttachment = previewAttId
    ? attachments.find((a) => a.id === previewAttId)
    : null;

  return (
    <>
      <Dialog.Root
        open={isOpen}
        modal={isMobile}
        onOpenChange={(open) => {
          if (!open) {
            handleSaveAndClose();
          }
        }}
      >
        <Dialog.Portal forceMount>
          <AnimatePresence>
            {isOpen ? (
              <Fragment key="compose-dialog-open">
                {/* Only show scrim when expanded - collapsed bottom sheet has no overlay */}
                {isMobile && expanded && (
                  <Dialog.Overlay forceMount asChild>
                    <AnimatedDiv
                      data-testid="compose-dialog-overlay-transition"
                      variants={overlayMotionProps}
                      initial="initial"
                      animate="animate"
                      exit="exit"
                      className="fixed inset-0 z-40 bg-black/40"
                    />
                  </Dialog.Overlay>
                )}
                <Dialog.Content
                  forceMount
                  asChild
                  onOpenAutoFocus={(e) => e.preventDefault()}
                  // On the desktop the rest of the app stays usable: clicks and
                  // focus elsewhere do not close the window.
                  onInteractOutside={(e) => { if (!isMobile) e.preventDefault(); }}
                  // Esc closes the window only while you are in it.
                  onEscapeKeyDown={(e) => {
                    const win = document.querySelector('[data-testid="compose-dialog-content-transition"]');
                    if (!isMobile && !win?.contains(document.activeElement)) e.preventDefault();
                  }}
                >
                  <AnimatedDiv
                    data-testid="compose-dialog-content-transition"
                    ref={attachWindow}
                    variants={contentMotionProps}
                    initial="initial"
                    animate="animate"
                    exit="exit"
                    className={cn(
                      "fixed z-50 flex flex-col overflow-hidden border border-border bg-background shadow-2xl",
                      isMobile
                        ? expanded
                          ? "inset-0 rounded-none"
                          : "inset-x-0 bottom-0 rounded-t-xl max-h-[45dvh]"
                        : expanded
                          ? "inset-4 rounded-xl sm:left-14"
                          : "rounded-xl"
                    )}
                    style={isMobile ? { paddingBottom: "env(safe-area-inset-bottom)" } : windowed ? floating.style : undefined}
                    onKeyDown={handleKeyDown}
                    onDragEnter={handleDragEnter}
                    onDragLeave={handleDragLeave}
                    onDragOver={handleDragOver}
                    onDrop={handleDrop}
                  >
            {/* Drop overlay */}
            {isDragging && (
              <div className="absolute inset-0 z-10 flex flex-col items-center justify-center rounded-xl bg-background/90 backdrop-blur-sm">
                <Upload className="size-10 text-primary" />
                <p className="mt-3 text-sm font-medium text-foreground">
                  {t("dropFiles")}
                </p>
                <p className="mt-1 text-xs text-muted-foreground">
                  {t("dropFilesHint")}
                </p>
              </div>
            )}

            {/* Mobile drag handle */}
            {isMobile && !expanded && (
              <div className="flex justify-center pb-1 pt-2">
                <div className="h-1 w-8 rounded-full bg-border" />
              </div>
            )}

            {windowed && floating.resizeHandle}

            {/* Header (drag it to move the window on the desktop) */}
            <div
              className="flex items-center justify-between border-b border-border px-4 py-3"
              onClick={isMobile && !expanded ? () => setExpanded(true) : undefined}
              onPointerDown={windowed ? floating.dragProps.onPointerDown : undefined}
              onDoubleClick={
                isMobile
                  ? undefined
                  : (e) => {
                      if (!(e.target as HTMLElement).closest("button, input, a")) setExpanded((v) => !v);
                    }
              }
              style={isMobile && !expanded ? { cursor: "pointer" } : windowed ? floating.dragProps.style : undefined}
            >
              <div className="flex items-center gap-2">
                <Dialog.Title className="text-sm font-semibold">
                  {t("title", { mode })}
                </Dialog.Title>
                {saveError ? (
                  <span className="text-xs text-destructive" title={saveError} data-testid="compose-not-saved">
                    {t("notSaved")}
                  </span>
                ) : (
                  hasContent() && computeHash() !== lastSavedHash && !draftSaved && (
                    <span className="size-1.5 rounded-full bg-muted-foreground/50" title={t("unsavedChanges")} />
                  )
                )}
              </div>
              <div className="flex items-center gap-1">
                <button
                  onClick={(e) => { e.stopPropagation(); setExpanded((v) => !v); }}
                  className="hidden md:flex rounded-md p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
                  title={expanded ? t("minimize") : t("maximize")}
                >
                  {expanded ? (
                    <Minimize2 className="size-4" />
                  ) : (
                    <Maximize2 className="size-4" />
                  )}
                </button>
                {isMobile && expanded && (
                  <button
                    onClick={() => setExpanded(false)}
                    className="rounded-md p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
                    title={t("collapse")}
                  >
                    <Minimize2 className="size-4" />
                  </button>
                )}
                <Dialog.Close asChild>
                  <button
                    className="rounded-md p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
                    title={tc("close")}
                  >
                    <X className="size-4" />
                  </button>
                </Dialog.Close>
              </div>
            </div>

            {/* Fields */}
            <div className="flex flex-col border-b border-border">
              {identities && identities.length > 1 && (
                <div className="flex items-center border-b border-border/50 px-4">
                  <label className="min-w-12 shrink-0 whitespace-nowrap pr-2 text-xs text-muted-foreground">
                    {t("from")}
                  </label>
                  <select
                    value={fromIdentityId ?? ""}
                    onChange={(e) => {
                      const newId = e.target.value ? Number(e.target.value) : null;
                      setFromIdentityId(newId);
                      // Swap signature when identity changes
                      if (identities && signatureEnabled) {
                        const newIdentity = identities.find((i) => i.id === newId);
                        const newSig = newIdentity?.signature_html || "";
                        setSignatureHtml(newSig);
                        setField("body", replaceSignatureInBody(body, newSig, isHtml));
                      }
                    }}
                    className="flex-1 bg-transparent py-2 text-sm outline-none"
                  >
                    {identities.map((identity) => (
                      <option key={identity.id} value={identity.id}>
                        {identity.display_name
                          ? `${identity.display_name} <${identity.email}>`
                          : identity.email}
                      </option>
                    ))}
                  </select>
                </div>
              )}
              <div className="flex items-center border-b border-border/50 px-4">
                <label className="min-w-12 shrink-0 whitespace-nowrap pr-2 text-xs text-muted-foreground">
                  {t("to")}
                </label>
                <RecipientInput
                  inputRef={toInputRef}
                  value={to}
                  onChange={(v) => setField("to", v)}
                  placeholder={t("recipients")}
                />
                <div className="ml-2 flex items-center gap-1">
                  {!showCc && (
                    <button
                      className="text-xs text-muted-foreground hover:text-foreground"
                      onClick={() => setShowCc(true)}
                    >
                      {t("cc")}
                    </button>
                  )}
                  {!showBcc && (
                    <button
                      className="text-xs text-muted-foreground hover:text-foreground"
                      onClick={() => setShowBcc(true)}
                    >
                      {t("bcc")}
                    </button>
                  )}
                </div>
              </div>

              {showCc && (
                <div className="flex items-center border-b border-border/50 px-4">
                  <label className="min-w-12 shrink-0 whitespace-nowrap pr-2 text-xs text-muted-foreground">
                    {t("cc")}
                  </label>
                  <RecipientInput
                    value={cc}
                    onChange={(v) => setField("cc", v)}
                  />
                </div>
              )}

              {showBcc && (
                <div className="flex items-center border-b border-border/50 px-4">
                  <label className="min-w-12 shrink-0 whitespace-nowrap pr-2 text-xs text-muted-foreground">
                    {t("bcc")}
                  </label>
                  <RecipientInput
                    value={bcc}
                    onChange={(v) => setField("bcc", v)}
                  />
                </div>
              )}

              <div className="flex items-center px-4">
                <label className="min-w-12 shrink-0 whitespace-nowrap pr-2 text-xs text-muted-foreground">
                  {t("subject")}
                </label>
                <input
                  type="text"
                  value={subject}
                  onChange={(e) => setField("subject", e.target.value)}
                  className="flex-1 bg-transparent py-2 text-sm outline-none placeholder:text-muted-foreground/50"
                />
              </div>
            </div>

            {/* Recipient count warning */}
            {countRecipients(to, cc, bcc) > 10 && (
              <div className="flex items-center gap-2 border-b border-yellow-300/50 bg-yellow-50 px-4 py-2 dark:border-yellow-700/50 dark:bg-yellow-950/30">
                <AlertTriangle className="size-4 shrink-0 text-yellow-600 dark:text-yellow-500" />
                <span className="text-xs text-yellow-700 dark:text-yellow-400">
                  {t("tooManyRecipients", { count: 10 })}
                </span>
              </div>
            )}

            {/* Attachments */}
            {/* Images placed in the text are shown there, not as attachments. */}
            {attachments.some((a) => !a.inline) && (
              <div className="flex max-h-24 flex-wrap gap-2 overflow-y-auto border-b border-border px-4 py-2">
                {attachments.filter((a) => !a.inline).map((att) => (
                  <div
                    key={att.id}
                    className="flex items-center gap-1.5 rounded-md border border-border bg-accent/50 px-2 py-1 text-xs"
                  >
                    <button
                      onClick={() => setPreviewAttId(att.id)}
                      className="flex items-center gap-1.5 hover:text-foreground"
                      title={t("previewAttachment")}
                    >
                      <Paperclip className="size-3 shrink-0 text-muted-foreground" />
                      <span
                        className="max-w-[150px] truncate"
                        title={att.filename}
                      >
                        {att.filename}
                      </span>
                      <span className="text-muted-foreground">
                        ({formatFileSize(att.size)})
                      </span>
                    </button>
                    <button
                      onClick={() => handleRemoveAttachment(att.id)}
                      className="ml-0.5 rounded p-0.5 text-muted-foreground hover:bg-accent hover:text-foreground"
                      title={t("removeAttachment")}
                    >
                      <X className="size-3" />
                    </button>
                  </div>
                ))}
              </div>
            )}

            {/* Body */}
            <div data-compose-body className="flex flex-1 flex-col min-h-0">
              {isHtml ? (
                <RichTextEditor
                  content={body}
                  onChange={(html) => setField("body", html)}
                  onImageUpload={demo ? undefined : handleImageUpload}
                  imageUploadLocked={demo}
                  imageSources={imageSources}
                  placeholder={t("bodyPlaceholder")}
                  className="flex-1 overflow-auto"
                  templates={{ to, subject, onSubject: (s) => setField("subject", s) }}
                />
              ) : (
                <textarea
                  value={body}
                  onChange={(e) => setField("body", e.target.value)}
                  onPaste={(e) => {
                    // A picture pasted into a plain-text mail: the mail becomes rich text with the
                    // picture where the cursor was (plain text cannot hold one).
                    const pictures = demo ? [] : picturesFrom(e.clipboardData);
                    if (pictures.length === 0) return;
                    e.preventDefault();
                    const at = e.currentTarget.selectionStart ?? body.length;
                    const before = body.slice(0, at);
                    const after = body.slice(e.currentTarget.selectionEnd ?? at);
                    void (async () => {
                      const urls = (await Promise.all(pictures.map((f) => handleImageUpload(f)))).filter((u): u is string => !!u);
                      if (urls.length === 0) return;
                      const imgs = urls.map((u) => `<p><img src="${u.replace(/"/g, "&quot;")}" alt=""></p>`).join("");
                      setField("body", plainToHtml(before) + imgs + (after ? plainToHtml(after) : ""));
                      setIsHtml(true);
                      toast.info(t("switchedToRichForPicture"));
                    })();
                  }}
                  placeholder={t("bodyPlaceholder")}
                  className="flex-1 resize-none overflow-auto bg-transparent px-4 py-3 text-sm outline-none placeholder:text-muted-foreground/50"
                />
              )}
            </div>

            {/* Collapsed quoted content for replies - sits inside the body area */}
            {(quotedHtml || quotedText) && (
              <div className="px-4 pb-2">
                <button
                  type="button"
                  onClick={() => setQuoteExpanded((v) => !v)}
                  className="rounded px-1.5 py-0.5 text-xs text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                  aria-expanded={quoteExpanded}
                  aria-label={quoteExpanded ? t("hideQuoted") : t("showQuoted")}
                >
                  <span className="tracking-widest">···</span>
                </button>
                <div
                  className={cn(
                    "overflow-hidden",
                    shouldAnimate && "transition-[max-height]",
                    quoteExpanded ? "max-h-48" : "max-h-0",
                  )}
                  style={shouldAnimate ? { transitionDuration: `${motionTokens.duration.normal * 1000}ms` } : undefined}
                >
                  <div className="mt-2 overflow-y-auto border-l-2 border-border pl-3 text-sm text-muted-foreground" style={{ maxHeight: "11rem" }}>
                    {isHtml && quotedHtml ? (
                      <div
                        className="mail-rich prose prose-sm max-w-none dark:prose-invert"
                        dangerouslySetInnerHTML={quoteInner}
                      />
                    ) : (
                      <pre className="whitespace-pre-wrap font-sans text-xs">{quotedText}</pre>
                    )}
                  </div>
                </div>
              </div>
            )}

            {/* Footer */}
            <div className="flex items-center justify-between border-t border-border px-4 py-3">
              <div className="flex items-center gap-2">
                <div className="inline-flex items-stretch">
                <button
                  onClick={() => handleSend()}
                  disabled={
                    enqueueMutation.isPending ||
                    attachmentsBusy ||
                    (!to.trim() && !cc.trim() && !bcc.trim())
                  }
                  className={cn(
                    "inline-flex items-center gap-2 rounded-l-lg px-4 py-2 text-sm font-medium transition-colors",
                    "bg-primary text-primary-foreground hover:bg-primary/90",
                    "disabled:cursor-not-allowed disabled:opacity-50"
                  )}
                >
                  {shouldAnimate ? (
                    <AnimatePresence mode="wait" initial={false}>
                      <motion.span
                        key={enqueueMutation.isPending ? "pending" : "idle"}
                        data-testid="compose-send-feedback-transition"
                        data-motion-props={serializedSendFeedbackMotionProps}
                        initial="initial"
                        animate="animate"
                        exit="exit"
                        variants={sendFeedbackMotionProps}
                        className="inline-flex items-center gap-2"
                      >
                        {enqueueMutation.isPending ? (
                          <>
                            <Loader2 className="size-4 animate-spin" />
                            {t("sending")}
                          </>
                        ) : (
                          <>
                            <Send className="size-4" />
                            {tc("send")}
                          </>
                        )}
                      </motion.span>
                    </AnimatePresence>
                  ) : enqueueMutation.isPending ? (
                    <>
                      <Loader2 className="size-4 animate-spin" />
                      {t("sending")}
                    </>
                  ) : (
                    <>
                      <Send className="size-4" />
                      {tc("send")}
                    </>
                  )}
                </button>
                <SendLaterMenu
                  disabled={
                    enqueueMutation.isPending ||
                    attachmentsBusy ||
                    (!to.trim() && !cc.trim() && !bcc.trim())
                  }
                  onPick={(at) => handleSend(at)}
                />
                </div>
                <FollowUpMenu days={followUpDays} onChange={setFollowUpDays} />
                {demo ? (
                <DemoLocked reason="lockedUploads" note="popover" side="top" align="start">
                  {(locked) => (
                    <button
                      type="button"
                      aria-label={t("attachFiles")}
                      className={cn("rounded-lg p-2 text-muted-foreground", LOCKED_CLASS)}
                      {...locked}
                    >
                      <Paperclip className="size-4" />
                    </button>
                  )}
                </DemoLocked>
                ) : (
                <>
                <button
                  onClick={handleAttachFiles}
                  disabled={attachmentsBusy}
                  className="rounded-lg p-2 text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-50"
                  title={t("attachFiles")}
                >
                  {attachmentsBusy ? (
                    <Loader2 className="size-4 animate-spin" />
                  ) : (
                    <Paperclip className="size-4" />
                  )}
                </button>
                {filesOn && (
                  <button
                    type="button"
                    onClick={() => setPickingFromFiles(true)}
                    disabled={attachmentsBusy || fetchingFromFiles}
                    className="rounded-lg p-2 text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-50"
                    title={t("attachFromFiles")}
                    aria-label={t("attachFromFiles")}
                    data-testid="compose-attach-from-files"
                  >
                    {fetchingFromFiles ? <Loader2 className="size-4 animate-spin" /> : <FolderOpen className="size-4" />}
                  </button>
                )}
                </>
                )}
                {pickingFromFiles && (
                  <AttachFromFilesDialog
                    onAttach={(f) => void attachFromFiles(f)}
                    onAttachImmich={(a) => void attachFromImmich(a)}
                    onInsertLinks={linksOn && !demo ? (f) => void insertLinks(f) : undefined}
                    onClose={() => setPickingFromFiles(false)}
                  />
                )}
                <button
                  onClick={() => saveDraft(true)}
                  disabled={saveDraftMutation.isPending}
                  className="rounded-lg p-2 text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-50"
                  title={t("saveDraft")}
                >
                  {saveDraftMutation.isPending ? (
                    <Loader2 className="size-4 animate-spin" />
                  ) : (
                    <Save className="size-4" />
                  )}
                </button>
                <button
                  onClick={handleToggleHtml}
                  className={cn(
                    "rounded-lg p-2 hover:bg-accent hover:text-foreground",
                    isHtml ? "text-muted-foreground" : "text-primary"
                  )}
                  title={isHtml ? t("switchToPlain") : t("switchToRich")}
                >
                  {isHtml ? (
                    <FileText className="size-4" />
                  ) : (
                    <Code className="size-4" />
                  )}
                </button>
                <button
                  onClick={() => {
                    const newEnabled = !signatureEnabled;
                    setSignatureEnabled(newEnabled);
                    if (newEnabled) {
                      // Re-inject signature
                      if (signatureHtml) {
                        setField("body", injectSignature(removeSignatureFromBody(body, isHtml), signatureHtml, isHtml));
                      }
                    } else {
                      // Remove signature from body
                      setField("body", removeSignatureFromBody(body, isHtml));
                    }
                  }}
                  className={cn(
                    "rounded-lg p-2 hover:bg-accent hover:text-foreground",
                    signatureEnabled ? "text-primary" : "text-muted-foreground"
                  )}
                  title={signatureEnabled ? t("removeSignature") : t("addSignature")}
                >
                  <PenLine className="size-4" />
                </button>
                {hasPgpKeys && (
                  <button
                    type="button"
                    onClick={() => setPgpMode(pgpMode === "off" ? "sign" : pgpMode === "sign" ? "encrypt" : "off")}
                    className={cn(
                      "rounded-lg p-2 hover:bg-accent hover:text-foreground",
                      pgpMode === "off" ? "text-muted-foreground" : "text-primary"
                    )}
                    title={t("pgpMode", { mode: pgpMode })}
                  >
                    {pgpMode === "encrypt" ? (
                      <Lock className="size-4" />
                    ) : pgpMode === "sign" ? (
                      <ShieldCheck className="size-4" />
                    ) : (
                      <LockOpen className="size-4" />
                    )}
                  </button>
                )}
                <input
                  ref={fileInputRef}
                  type="file"
                  multiple
                  className="hidden"
                  onChange={handleFileSelected}
                />
              </div>
              <div className="flex items-center gap-2">
                {draftSaved && (
                  <span className="text-xs text-muted-foreground">
                    {t("draftSaved")}
                  </span>
                )}
                <button
                  onClick={handleDiscard}
                  className="rounded-lg px-3 py-2 text-sm text-muted-foreground hover:bg-accent hover:text-foreground"
                >
                  {tc("discard")}
                </button>
              </div>
            </div>
                  </AnimatedDiv>
                </Dialog.Content>
              </Fragment>
            ) : null}
          </AnimatePresence>
        </Dialog.Portal>
      </Dialog.Root>

      <DiscardAlertDialog
        open={showDiscardAlert}
        onOpenChange={setShowDiscardAlert}
        onConfirm={confirmDiscard}
      />

      <AttachmentReminderDialog
        open={attachmentReminder !== null}
        onOpenChange={(open) => {
          if (!open) setAttachmentReminder(null);
        }}
        onConfirm={() => {
          const pending = attachmentReminder;
          setAttachmentReminder(null);
          if (pending) proceedSend(pending.sendAt);
        }}
      />


      {/* PGP: over compose, as dialogs of their own (Escape closes only them). */}
      {showPgpPassphraseModal && pgpMode !== "off" && (
        <PgpPassphraseDialog
          mode={pgpMode}
          sending={pgpSending}
          onSend={handlePgpSend}
          onCancel={() => setShowPgpPassphraseModal(false)}
        />
      )}
      {missingKeysPending !== null && (
        <MissingKeysDialog
          recipients={missingKeysPending.recipients}
          onConfirm={handleMissingKeysConfirm}
          onCancel={() => setMissingKeysPending(null)}
        />
      )}

      {/* Attachment preview dialog */}
      {previewAttachment && draftId && (
        <AttachmentPreviewDialog
          attachment={{
            id: previewAttachment.id,
            filename: previewAttachment.filename,
            contentType: previewAttachment.contentType,
            size: previewAttachment.size,
          }}
          previewUrl={`${process.env.NEXT_PUBLIC_BASE_PATH || ""}/api/drafts/${draftId}/attachments/${previewAttachment.id}/content`}
          onClose={() => setPreviewAttId(null)}
        />
      )}

    </>
  );
}

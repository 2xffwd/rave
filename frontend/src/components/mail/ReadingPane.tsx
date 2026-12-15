"use client";

import { isPhoneLayout } from "@/lib/layout";
import { MailSourceLine } from "./MailSource";
import { SenderAvatar } from "./SenderAvatar";
import { LinkifiedText } from "@/components/mail/LinkifiedText";
import { useDisplayPreferences } from "@/hooks/useDisplayPreferences";
import type { LightEmailsDark } from "./EmailRenderer";
import { InviteCard } from "./InviteCard";
import { ConversationNotes } from "./ConversationNotes";
import { cn } from "@/lib/utils";
import { dragOutHandler } from "@/lib/dragOut";
import { useState, useEffect, useLayoutEffect, useRef, useMemo, type ReactNode } from "react";
import { useElementWidth } from "@/hooks/useElementWidth";
import { AnimatePresence } from "framer-motion";
import {
  ChevronDown,
  ChevronUp,
  Type,
  FileCode,
  ShieldAlert,
  Sun,
  Moon,
  Monitor,
  Mail,
  FileText,
  FileImage,
  FileSpreadsheet,
  Presentation,
  FileVideo,
  FileAudio,
  FileArchive,
  File,
  Lock,
  ShieldCheck,
  ShieldOff,
  Loader2,
} from "lucide-react";
import type { LucideIcon } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { useUiStore } from "@/stores/useUiStore";
import { useAuthStore } from "@/stores/useAuthStore";
import { useIsMobile } from "@/hooks/useIsMobile";
import { prefetchNextMessage, useMessage, useUpdateFlags } from "@/hooks/useMessages";
import { createFadeSlideVariants } from "@/lib/motion/variants";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import { markReadDelayMs } from "@/lib/layoutPrefs";
import { EmailRenderer, hasRemoteResources } from "./EmailRenderer";
import { remoteContentKey, useRemoteContentStore } from "@/stores/useRemoteContentStore";
import { remoteImageView } from "@/lib/remoteImages";
import { useAllowImagesFrom, useRemoteImageSettings } from "@/hooks/useRemoteImages";
import { toast } from "sonner";
import { ThreadView } from "./ThreadView";
import { Button } from "@/components/ui/button";
import type { MessageDetail } from "@/types/message";
import { usePgpKeys, useServerCapability } from "@/hooks/usePgp";
import { officeKind } from "@/lib/officeTypes";
import { useTranslations } from "@/lib/i18n";
import { LocalFiles } from "./ReadingPane/LocalFiles";
import { FolderInput } from "lucide-react";
import { useFilesEnabled } from "@/hooks/useFiles";
import { SaveToFilesDialog, editedCopyOf, type AttachmentRef } from "@/components/files/SaveToFilesDialog";
import { isEditableImage } from "@/lib/imageEdit";
import { EditButton } from "@/components/files/EditButton";
import { useEditFile } from "@/hooks/useEditor";
import { decryptMessage, verifySignature } from "@/lib/pgp/client";
import {
  AddressChip,
  AddressList,
  AttachmentPreviewer,
  HeaderSkeleton,
  BodySkeleton,
  formatFileSize,
  humanizeDate,
  UnsubscribeButton,
} from "./ReadingPane/index";
import { SenderTrustBanner, SenderTrustMark } from "./ReadingPane/SenderTrust";

type HeaderMode = "summary" | "details";

function attachmentIcon(contentType: string, filename?: string | null): LucideIcon {
  const office = officeKind(contentType, filename);
  if (office === "spreadsheet") return FileSpreadsheet;
  if (office === "presentation") return Presentation;
  if (office === "document") return FileText;
  if (contentType.startsWith("image/")) return FileImage;
  if (contentType.startsWith("video/")) return FileVideo;
  if (contentType.startsWith("audio/")) return FileAudio;
  if (contentType === "application/pdf") return FileText;
  if (contentType.startsWith("text/")) return FileText;
  if (
    contentType === "application/zip" ||
    contentType === "application/x-zip-compressed" ||
    contentType === "application/x-tar" ||
    contentType === "application/x-gzip" ||
    contentType === "application/x-7z-compressed" ||
    contentType === "application/x-rar-compressed"
  ) return FileArchive;
  return File;
}

type PgpBodyViewProps = {
  message: MessageDetail;
  emailTheme: "light" | "dark" | "auto";
  blockRemoteResources: boolean;
  blockProxiedImages: boolean;
  lightEmailsDark: LightEmailsDark;
};

/** Whether a decrypted message has text or HTML that shows something. */
export function hasDecryptedBody({ text, html }: { text: string; html: string | null }): boolean {
  if (text.trim() !== "") return true;
  if (html === null) return false;
  if (/<(img|video|table|hr|iframe|svg)\b/i.test(html)) return true;
  return html.replace(/<(style|script|head)\b[\s\S]*?<\/\1>/gi, "").replace(/<[^>]*>|&nbsp;/g, "").trim() !== "";
}

/**
 * The files of a decrypted message, to save: decrypted in the browser, so
 * they are links to the bytes here (the server only has them encrypted).
 */
export function DecryptedAttachments({ files }: { files: import("@/lib/pgp/mime").DecryptedAttachment[] }) {
  return <LocalFiles files={files} testId="pgp-attachments" />;
}

function PgpBodyView({ message, emailTheme, blockRemoteResources, blockProxiedImages, lightEmailsDark }: PgpBodyViewProps) {
  const t = useTranslations("reader.pgp");
  const [pgpDecrypted, setPgpDecrypted] = useState<import("@/types/pgp").DecryptResult | null>(null);
  const [pgpDecryptPassphrase, setPgpDecryptPassphrase] = useState("");
  const [pgpDecrypting, setPgpDecrypting] = useState(false);
  const [pgpVerifyStatus, setPgpVerifyStatus] = useState<"idle" | "valid" | "invalid" | "no_key">("idle");
  const { data: pgpKeys } = usePgpKeys();
  const decryptedFiles = pgpDecrypted?.attachments ?? [];

  useEffect(() => {
    if (!message.pgp_status || message.pgp_status.kind !== "signed") return;
    const { signature, signed_content } = message.pgp_status;
    if (!signature || !signed_content) return;

    // Look up the sender's public key via WKD using the From address.
    // We verify against the sender's key, not the recipient's.
    const senderEmail = message.from_address;

    void (async () => {
      if (!senderEmail) {
        setPgpVerifyStatus("no_key");
        return;
      }
      try {
        const { apiGet } = await import("@/lib/api");
        const { found, public_key } = await apiGet<{ found: boolean; public_key: string | null }>(
          `/pgp/wkd?email=${encodeURIComponent(senderEmail)}`
        );
        if (!found || !public_key) {
          setPgpVerifyStatus("no_key");
          return;
        }
        const { verified } = await verifySignature({
          publicKeyArmored: public_key,
          contentB64: signed_content,
          signature,
        });
        setPgpVerifyStatus(verified);
      } catch {
        setPgpVerifyStatus("no_key");
      }
    })();
  }, [message.pgp_status, message.from_address]);

  async function handleDecrypt() {
    if (!message.pgp_status?.ciphertext || !pgpKeys?.length) return;
    const key = pgpKeys[0];
    let keyRecord: import("@/types/pgp").PgpKeyRecord;
    try {
      keyRecord = await (await import("@/lib/api")).apiGet<import("@/types/pgp").PgpKeyRecord>(`/pgp/keys/${key.id}`);
    } catch {
      return;
    }
    // For encrypted+signed messages, look up the sender's public key so the
    // worker can verify the embedded signature against the correct key.
    let senderPublicKeyArmored: string | undefined;
    if (message.from_address) {
      try {
        const { apiGet } = await import("@/lib/api");
        const wkd = await apiGet<{ found: boolean; public_key: string | null }>(
          `/pgp/wkd?email=${encodeURIComponent(message.from_address)}`
        );
        if (wkd.found && wkd.public_key) {
          senderPublicKeyArmored = wkd.public_key;
        }
      } catch {
        // WKD lookup failure is non-fatal; decrypt will surface 'no_key' verified status.
      }
    }
    setPgpDecrypting(true);
    try {
      const result = await decryptMessage({
        privateKeyArmored: keyRecord.private_key_enc,
        passphrase: pgpDecryptPassphrase,
        ciphertext: message.pgp_status.ciphertext,
        senderPublicKeyArmored,
      });
      setPgpDecrypted(result);
      setPgpDecryptPassphrase("");
    } catch (e) {
      console.error("Decrypt failed:", e);
    } finally {
      setPgpDecrypting(false);
    }
  }

  return (
    <>
      {message.pgp_status?.kind === "encrypted" && !pgpDecrypted && (
        <div className="m-4 rounded-lg border border-blue-200 bg-blue-50 dark:border-blue-800 dark:bg-blue-950 p-4">
          <div className="flex items-center gap-2 mb-2">
            <Lock className="size-4 text-blue-600 dark:text-blue-400" />
            <span className="text-sm font-medium text-blue-800 dark:text-blue-200">
              {t("encrypted")}
            </span>
          </div>
          {pgpKeys && pgpKeys.length > 0 ? (
            <div className="flex items-center gap-2 mt-3">
              <input
                type="password"
                placeholder={t("passphrase")}
                value={pgpDecryptPassphrase}
                onChange={(e) => setPgpDecryptPassphrase(e.target.value)}
                onKeyDown={(e) => { if (e.key === "Enter") handleDecrypt(); }}
                className="rounded-md border border-border bg-background px-3 py-1.5 text-sm focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary"
              />
              <button
                type="button"
                onClick={handleDecrypt}
                disabled={!pgpDecryptPassphrase || pgpDecrypting}
                className="inline-flex items-center gap-1.5 rounded-md bg-primary px-3 py-1.5 text-sm font-medium text-primary-foreground hover:bg-primary/90 disabled:opacity-50 transition-colors"
              >
                {pgpDecrypting && <Loader2 className="size-3.5 animate-spin" />}
                {t("decrypt")}
              </button>
            </div>
          ) : (
            <p className="text-xs text-blue-700 dark:text-blue-300 mt-1">
              {t("noKeys")}
            </p>
          )}
        </div>
      )}

      {message.pgp_status?.kind === "signed" && (
        <div className={`mx-4 mt-4 rounded-lg border p-3 flex items-center gap-2 ${
          pgpVerifyStatus === "valid"
            ? "border-green-200 bg-green-50 dark:border-green-800 dark:bg-green-950"
            : pgpVerifyStatus === "invalid"
            ? "border-red-200 bg-red-50 dark:border-red-800 dark:bg-red-950"
            : "border-border bg-muted"
        }`}>
          {pgpVerifyStatus === "valid" ? (
            <ShieldCheck className="size-4 text-green-600 dark:text-green-400 shrink-0" />
          ) : pgpVerifyStatus === "invalid" ? (
            <ShieldOff className="size-4 text-red-600 dark:text-red-400 shrink-0" />
          ) : (
            <ShieldAlert className="size-4 text-muted-foreground shrink-0" />
          )}
          <span className="text-xs font-medium">
            {pgpVerifyStatus === "valid"
              ? t("signedBy", { address: message.from_address ?? t("unknownSigner") })
              : pgpVerifyStatus === "invalid"
              ? t("invalidSignature")
              : pgpVerifyStatus === "no_key"
              ? t("noKey")
              : t("verifying")}
          </span>
        </div>
      )}

      {pgpDecrypted?.verified !== "unsigned" && pgpDecrypted && (
        <div className={`mx-4 mt-4 rounded-lg border p-3 flex items-center gap-2 ${
          pgpDecrypted.verified === "valid"
            ? "border-green-200 bg-green-50 dark:border-green-800 dark:bg-green-950"
            : pgpDecrypted.verified === "invalid"
            ? "border-red-200 bg-red-50 dark:border-red-800 dark:bg-red-950"
            : "border-border bg-muted"
        }`}>
          {pgpDecrypted.verified === "valid" ? (
            <ShieldCheck className="size-4 text-green-600 dark:text-green-400 shrink-0" />
          ) : pgpDecrypted.verified === "invalid" ? (
            <ShieldOff className="size-4 text-red-600 dark:text-red-400 shrink-0" />
          ) : (
            <ShieldAlert className="size-4 text-muted-foreground shrink-0" />
          )}
          <span className="text-xs font-medium">
            {pgpDecrypted.verified === "valid"
              ? t("signedBy", { address: message.from_address ?? t("unknownSigner") })
              : pgpDecrypted.verified === "invalid"
              ? t("invalidSignature")
              : t("noKey")}
          </span>
        </div>
      )}

      {decryptedFiles.length > 0 && <DecryptedAttachments files={decryptedFiles} />}

      {pgpDecrypted ? (
        // Only files (a message forwarded as attachment, its text empty): no
        // "No content" notice under them.
        hasDecryptedBody(pgpDecrypted) || decryptedFiles.length === 0 ? (
          <EmailRenderer
            html={pgpDecrypted.html}
            text={pgpDecrypted.text}
            blockRemoteResources={true}
            theme={emailTheme}
            emailTheme={message.email_theme}
            lightEmailsDark={lightEmailsDark}
          />
        ) : null
      ) : message.pgp_status?.kind === "encrypted" ? null : (
        <EmailRenderer
          html={message.html}
          text={message.text}
          blockRemoteResources={blockRemoteResources}
          blockProxiedImages={blockProxiedImages}
          theme={emailTheme}
          emailTheme={message.email_theme}
          lightEmailsDark={lightEmailsDark}
          imageMessage={{ folder: message.folder_id, uid: message.uid }}
        />
      )}
    </>
  );
}

export function ReadingPane() {
  const lightEmailsDark = useDisplayPreferences().data?.light_emails_dark ?? "dim";
  const t = useTranslations("reader");
  const tc = useTranslations("common");
  const activeFolder = useUiStore((s) => s.activeFolder);
  const selectedMessageUid = useUiStore((s) => s.selectedMessageUid);
  const mobilePanelView = useUiStore((s) => s.mobilePanelView);
  const effectiveAnimationMode = useUiStore((s) => s.effectiveAnimationMode);
  const conversationView = useUiStore((s) => s.conversationView);
  const markReadDelay = useUiStore((s) => s.markReadDelay);
  const isMobile = useIsMobile();
  const activeAccountId = useAuthStore((s) => s.activeAccountId);
  const officePreview = useServerCapability("office_preview", false);
  const heicPreview = useServerCapability("heic_preview", false);
  // Phones start with the one-line summary: screen space is scarce.
  const [headerMode, setHeaderMode] = useState<HeaderMode>(() =>
    isPhoneLayout() ? "summary" : "details",
  );
  const bodyMode = useUiStore((s) => s.readingBodyMode);
  const showHeaders = useUiStore((s) => s.readingShowHeaders);
  const toggleBodyMode = useUiStore((s) => s.toggleReadingBodyMode);
  const toggleShowHeaders = useUiStore((s) => s.toggleReadingShowHeaders);
  const [emailThemeState, setEmailThemeState] = useState<{
    key: string | null;
    theme: "auto" | "light" | "dark";
  }>({
    key: null,
    theme: "auto",
  });
  const allowedRemote = useRemoteContentStore((s) => s.allowed);
  const allowRemote = useRemoteContentStore((s) => s.allow);
  const allowImagesFrom = useAllowImagesFrom();
  // "Always show images from this sender" is offered in "Only from contacts
  // and allowed senders", where the allow list counts.
  const { data: remoteImageSettings } = useRemoteImageSettings();
  const imageProxyOn = useServerCapability("image_proxy", false);
  const [previewIndex, setPreviewIndex] = useState<number | null>(null);
  // Files (FILES_ENABLED): an attachment saved to My files.
  const filesOn = useFilesEnabled();
  const { editorOf, edit } = useEditFile();
  const [savingToFiles, setSavingToFiles] = useState<AttachmentRef | null>(null);
  const queryClient = useQueryClient();
  const selectMessage = useUiStore((s) => s.selectMessage);

  // isPending, not isLoading: after a reload the query waits (disabled) for the
  // folder list, and isLoading is false then, which showed "Failed to load message".
  const { data, isPending: isLoading, isError, error, refetch } = useMessage(
    activeFolder,
    selectedMessageUid ?? 0
  );

  // Once this message is shown, fetch the next one in the list in the background.
  const loadedUid = data?.uid;
  useEffect(() => {
    if (loadedUid === undefined || loadedUid !== selectedMessageUid) return;
    prefetchNextMessage(queryClient, activeFolder, loadedUid);
  }, [loadedUid, selectedMessageUid, activeFolder, queryClient]);

  const updateFlags = useUpdateFlags();
  // Refs so the mark-as-read timer callback always sees fresh values without
  // making them deps that restart the timer on flag changes (e.g. starring).
  const updateFlagsMutateRef = useRef(updateFlags.mutate);
  const activeFolderRef = useRef(activeFolder);
  const dataRef = useRef(data);
  useLayoutEffect(() => {
    updateFlagsMutateRef.current = updateFlags.mutate;
    activeFolderRef.current = activeFolder;
    dataRef.current = data;
  });

  const paneVariants = useMemo(() => createFadeSlideVariants(effectiveAnimationMode, "x"), [effectiveAnimationMode]);
  const messageKey = data ? remoteContentKey(data.folder_name, data.uid) : "";
  const emailTheme = emailThemeState.key === messageKey ? emailThemeState.theme : "auto";

  // When a message is not found on the server (stale cache), deselect it and
  // refresh the message list and search results so the ghost entry disappears.
  const handledStaleRef = useRef<string | null>(null);
  useEffect(() => {
    if (!isError || !error?.message?.includes("not found")) return;
    const messageKey = `${selectedMessageUid}:${activeFolder}`;
    if (handledStaleRef.current === messageKey) return;
    handledStaleRef.current = messageKey;
    selectMessage(null);
    queryClient.invalidateQueries({ queryKey: ["messages", activeFolder] });
    queryClient.invalidateQueries({ queryKey: ["folders"] });
    queryClient.invalidateQueries({ queryKey: ["search"] });
    queryClient.invalidateQueries({ queryKey: ["tag-messages"] });
  }, [isError, error, selectedMessageUid, activeFolder, selectMessage, queryClient]);

  // Auto-switch to plain text mode for plaintext-only emails
  useEffect(() => {
    const { setReadingBodyMode } = useUiStore.getState();
    const current = dataRef.current;
    if (current && !current.html && current.text) {
      setReadingBodyMode("plain");
    } else {
      setReadingBodyMode("html");
    }
  }, [data?.uid, data?.html, data?.text]);

  // Mark an unread message read once it has been shown for the time set in
  // Settings (markReadDelayMs: "when opened" is a 1.5s dwell on computers so
  // stepping through the list with the keyboard does not mark everything
  // read, at once on phones; or after N seconds; or never). Moving on to
  // another message (or back to the list) before then cancels it.
  // On mobile, only start the timer when the reading pane is visible.
  // All mutable values (data, mutate fn, folder) are accessed via refs so that
  // flag changes (e.g. starring) do not restart the timer.
  // Like Gmail, reading a conversation marks all of it read: an older unread
  // message in the same thread (e.g. two notifications a second apart) kept
  // the row unread although the conversation had been opened. Not with
  // conversation view off: then each message is read on its own.
  useEffect(() => {
    if (isMobile && mobilePanelView !== "reading") return;
    const delay = markReadDelayMs(markReadDelay, isMobile);
    if (delay === null) return;
    const current = dataRef.current;
    if (!current) return;
    const unreadSelf = !current.flags.includes("\\Seen");
    const knownFolders = new Set(
      (queryClient.getQueryData<{ folders: { name: string }[] }>(["folders"])?.folders ?? []).map((f) => f.name),
    );
    const unreadOthers = (conversationView ? (current.thread ?? []) : []).filter(
      (m) =>
        !(m.uid === current.uid && m.folder_name === current.folder_name) &&
        !m.flags.includes("\\Seen") &&
        knownFolders.has(m.folder_name),
    );
    if (!unreadSelf && unreadOthers.length === 0) return;

    const uid = current.uid;
    const timer = setTimeout(() => {
      if (unreadSelf) {
        updateFlagsMutateRef.current({ folder: activeFolderRef.current, uid, flags: ["\\Seen"], add: true });
      }
      for (const m of unreadOthers) {
        updateFlagsMutateRef.current({ folder: m.folder_name, uid: m.uid, flags: ["\\Seen"], add: true });
      }
    }, delay);
    return () => clearTimeout(timer);
  }, [data?.uid, data?.folder_name, mobilePanelView, isMobile, queryClient, markReadDelay, conversationView]);

  // No message selected
  if (selectedMessageUid === null) {
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 text-center">
        <Mail className="size-10 text-muted-foreground/40" strokeWidth={1.25} />
        <p className="text-sm font-medium text-muted-foreground">{t("selectMessage")}</p>
      </div>
    );
  }

  // Loading
  if (isLoading) {
    return (
      <div className="flex h-full flex-col overflow-y-auto w-full">
        <HeaderSkeleton />
        <BodySkeleton />
      </div>
    );
  }

  // Error
  if (isError || !data) {
    const errMsg = error?.message ?? t("unknownError");
    console.error(`[ReadingPane] Failed to load message uid=${selectedMessageUid} folder=${activeFolder}:`, errMsg);
    return (
      <div className="flex h-full flex-col items-center justify-center gap-3 px-4 py-8 text-center w-full">
        <p className="text-sm text-muted-foreground">{t("failedToLoad")}</p>
        <p className="max-w-md text-xs text-muted-foreground/60">{errMsg}</p>
        <Button variant="outline" size="sm" onClick={() => refetch()}>
          {tc("retry")}
        </Button>
      </div>
    );
  }

  const attachmentBaseUrl = `${process.env.NEXT_PUBLIC_BASE_PATH || ""}/api/messages/${encodeURIComponent(data.folder_id)}/${data.uid}/attachments`;
  // Settings → Reading → Remote images (the server's decision for this
  // sender), or "Show images" clicked for this message.
  const remoteView = remoteImageView(data.remote_images, allowedRemote.has(messageKey), imageProxyOn);
  const showRemoteBanner = remoteView.blockRemote && hasRemoteResources(data.html, { proxied: remoteView.blockProxied });
  const sender = data.from_address?.trim() ?? "";
  const alwaysShowImages = () => {
    allowImagesFrom.mutate(sender, {
      onSuccess: () => {
        allowRemote(messageKey);
        toast.success(t("remote.alwaysShown", { sender }));
      },
      onError: (e) => toast.error(t("remote.alwaysFailed", { error: e.message })),
    });
  };

  const cycleEmailTheme = () => {
    setEmailThemeState((prev) => {
      const current = prev.key === messageKey ? prev.theme : "auto";
      const next = current === "auto" ? "light" : current === "light" ? "dark" : "auto";
      return { key: messageKey, theme: next };
    });
  };

  const themeLabel =
    emailTheme === "auto" ? t("view.autoTheme") : emailTheme === "light" ? t("view.lightMode") : t("view.darkMode");
  const iconButton =
    "flex size-7 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-accent active:bg-accent/70";
  const mobileHeaderControls = (
    <div className="flex shrink-0 items-center md:hidden">
      <button
        type="button"
        aria-label={headerMode === "details" ? t("view.collapseHeader") : t("view.expandHeader")}
        onClick={() => setHeaderMode(headerMode === "details" ? "summary" : "details")}
        className={iconButton}
      >
        {headerMode === "details" ? <ChevronUp className="size-4" /> : <ChevronDown className="size-4" />}
      </button>
      <button
        type="button"
        aria-label={themeLabel}
        onClick={cycleEmailTheme}
        className={cn(iconButton, emailTheme !== "auto" && "text-primary")}
      >
        {emailTheme === "auto" && <Monitor className="size-4" />}
        {emailTheme === "light" && <Sun className="size-4" />}
        {emailTheme === "dark" && <Moon className="size-4" />}
      </button>
    </div>
  );

  const paneContent = (
    <div
      className="flex h-full w-full flex-col overflow-hidden"
    >
      {/* Header area */}
      <div className="shrink-0 space-y-1 overflow-x-hidden border-b border-border px-4 py-3 md:p-4">
        <SubjectHeading key={`${data.folder_name}-${data.uid}`} subject={data.subject} />

        {headerMode === "summary" ? (
          <div className="flex items-center gap-1 text-sm text-foreground">
            <SenderAvatar name={data.from_name} address={data.from_address} className="mr-1 size-6 text-[11px]" />
            <div className="min-w-0 flex-1 truncate">
              <span className="md:inline hidden">{t("headers.fromPrefix")} </span>
              <AddressChip
                address={data.from_address}
                name={data.from_name || null}
              />
              <span className="text-muted-foreground"> · {humanizeDate(data.date)}</span>
            </div>
            <div className="flex min-w-0 max-w-[50%] items-center gap-1">
              <SenderTrustMark message={data} />
              <UnsubscribeButton message={data} />
              <MailSourceLine fetchedFrom={data.fetched_from} />
              {mobileHeaderControls}
            </div>
          </div>
        ) : (
          <>
            {/* Top-aligned: when the address wraps, what is on the right stays at the
                height of "From:" (the first 32px of each side centred on the avatar). */}
            <div className="flex items-start gap-1 text-sm text-foreground">
              <SenderAvatar name={data.from_name} address={data.from_address} className="mr-1 size-8 text-sm" />
              <div className="min-w-0 flex-1 py-1.5">
                <span className="font-medium text-muted-foreground">{t("headers.from")} </span>
                <AddressChip
                  address={data.from_address}
                  name={data.from_name || null}
                />
              </div>
              <div className="flex h-8 min-w-0 max-w-[50%] items-center gap-1">
                <SenderTrustMark message={data} />
              <UnsubscribeButton message={data} />
                <MailSourceLine fetchedFrom={data.fetched_from} />
                {mobileHeaderControls}
              </div>
            </div>

            <div className="text-sm text-foreground">
              <span className="font-medium text-muted-foreground">{t("headers.to")} </span>
              {data.to_addresses.length > 0 ? (
                <AddressList addresses={data.to_addresses} />
              ) : (
                // No To header (sent as Bcc, e.g. a newsletter or a notice).
                <span className="italic text-muted-foreground">{t("headers.undisclosed")}</span>
              )}
            </div>

            {data.cc_addresses.length > 0 && (
              <div className="text-sm text-foreground">
                <span className="font-medium text-muted-foreground">{t("headers.cc")} </span>
                <AddressList addresses={data.cc_addresses} />
              </div>
            )}

            <div className="text-sm text-muted-foreground">
              {humanizeDate(data.date)}
            </div>
          </>
        )}

        {/* View toggle buttons (phones: icons on the From line instead); one
            line always, icons alone in a narrow pane */}
        <ViewToggleRow>
          {(compact) => {
            const toggle = (on: boolean) =>
              cn(
                "inline-flex shrink-0 items-center gap-1 whitespace-nowrap rounded py-0.5 text-xs transition-colors",
                compact ? "px-1.5" : "px-2",
                on
                  ? "bg-primary text-primary-foreground"
                  : "text-muted-foreground hover:bg-accent active:bg-accent/70 hover:text-foreground",
              );
            const detailsLabel = headerMode === "details" ? t("view.collapse") : t("view.expand");
            const label = (text: string) => (compact ? { "aria-label": text, title: text } : {});
            return (
              <>
                {/* Details / Summary toggle */}
                <button
                  type="button"
                  onClick={() => setHeaderMode(headerMode === "details" ? "summary" : "details")}
                  className={toggle(false)}
                  {...label(detailsLabel)}
                >
                  {headerMode === "details" ? <ChevronUp className="size-3" /> : <ChevronDown className="size-3" />}
                  {!compact && detailsLabel}
                </button>

                {/* Plain text / HTML toggle (phones: in the ... menu) */}
                <button
                  type="button"
                  onClick={toggleBodyMode}
                  aria-pressed={bodyMode === "plain"}
                  className={toggle(bodyMode === "plain")}
                  {...label(t("view.plainText"))}
                >
                  {/* One label, lit while on (like Headers): a lit "HTML" read as HTML being shown. */}
                  <Type className="size-3" />
                  {!compact && t("view.plainText")}
                </button>

                {/* Headers toggle (phones: in the ... menu) */}
                <button
                  type="button"
                  onClick={toggleShowHeaders}
                  aria-pressed={showHeaders}
                  className={toggle(showHeaders)}
                  {...label(t("view.headers"))}
                >
                  <FileCode className="size-3" />
                  {!compact && t("view.headers")}
                </button>

                {/* Email Theme toggle */}
                <button type="button" onClick={cycleEmailTheme} className={toggle(emailTheme !== "auto")} {...label(themeLabel)}>
                  {emailTheme === "auto" && <Monitor className="size-3" />}
                  {emailTheme === "light" && <Sun className="size-3" />}
                  {emailTheme === "dark" && <Moon className="size-3" />}
                  {!compact && themeLabel}
                </button>
              </>
            );
          }}
        </ViewToggleRow>
      </div>

      {/* Attachment bar */}
      {data.attachments.some((a) => !a.inline) && (
        <div className="flex shrink-0 gap-2 overflow-x-auto border-b border-border px-4 py-2">
          {data.attachments.map((att, i) => {
            // Images shown in the body are not listed again (as in Gmail).
            if (att.inline) return null;
            // A nameless part with the same size as a named one is the same
            // content twice (calendar invitations carry the invite both as a
            // text/calendar body part and as invite.ics).
            if (!att.filename && data.attachments.some((o) => o !== att && o.filename && o.size === att.size)) return null;
            const Icon = attachmentIcon(att.content_type ?? "", att.filename);
            const name = att.filename ?? t("attachments.attachment");
            const chip = (
              <button
                key={att.id}
                type="button"
                onClick={() => setPreviewIndex(i)}
                // Dragged out of the browser, the attachment is saved there (#123).
                draggable
                onDragStart={dragOutHandler({ mime: att.content_type, name, path: `/messages/${encodeURIComponent(data.folder_id)}/${data.uid}/attachments/${encodeURIComponent(att.id)}` })}
                className={cn(
                  "inline-flex shrink-0 items-center gap-1.5 rounded-md border border-border bg-muted/50 px-2.5 py-1 text-xs text-foreground transition-colors hover:bg-accent active:bg-accent/70",
                  filesOn && "rounded-r-none",
                )}
              >
                <Icon className="size-3.5 shrink-0 text-muted-foreground" />
                <span className="max-w-[200px] truncate">
                  {name}
                </span>
                <span className="text-muted-foreground">
                  ({formatFileSize(att.size)})
                </span>
              </button>
            );
            if (!filesOn) return chip;
            return (
              <span key={att.id} className="inline-flex shrink-0">
                {chip}
                <button
                  type="button"
                  onClick={() => setSavingToFiles({ folder: data.folder_id, uid: data.uid, attachmentId: att.id, filename: name })}
                  className="inline-flex items-center rounded-r-md border border-l-0 border-border bg-muted/50 px-1.5 text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                  aria-label={t("attachments.saveToFilesName", { name })}
                  title={t("attachments.saveToFiles")}
                  data-testid="save-to-files"
                >
                  <FolderInput className="size-3.5" />
                </button>
              </span>
            );
          })}
        </div>
      )}

      {/* Attachment previewer */}
      {previewIndex !== null && (
        <AttachmentPreviewer
          attachments={data.attachments}
          baseUrl={attachmentBaseUrl}
          accountId={activeAccountId}
          initialIndex={previewIndex}
          onClose={() => setPreviewIndex(null)}
          officePreview={officePreview}
          heicPreview={heicPreview}
          imageEdit={
            filesOn
              ? (att) =>
                  isEditableImage(att.content_type, att.filename)
                    ? editedCopyOf({ folder: data.folder_id, uid: data.uid, attachmentId: att.id, filename: att.filename ?? t("attachments.attachment") }, setSavingToFiles)
                    : null
              : undefined
          }
          actions={
            filesOn
              ? (att) => (
                  <>
                  {att.filename && editorOf(att.filename) && (
                    <EditButton
                      name={att.filename}
                      onEdit={() => {
                        setPreviewIndex(null);
                        void edit({ kind: "attachment", folderId: data.folder_id, uid: data.uid, attachmentId: att.id, filename: att.filename ?? "", contentType: att.content_type ?? "" });
                      }}
                    />
                  )}
                  <button
                    type="button"
                    onClick={() => setSavingToFiles({ folder: data.folder_id, uid: data.uid, attachmentId: att.id, filename: att.filename ?? t("attachments.attachment") })}
                    className="rounded-md p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
                    title={t("attachments.saveToFiles")}
                    aria-label={t("attachments.saveToFiles")}
                  >
                    <FolderInput className="size-4" />
                  </button>
                  </>
                )
              : undefined
          }
        />
      )}
      {savingToFiles && <SaveToFilesDialog attachment={savingToFiles} onClose={() => setSavingToFiles(null)} />}

      {/* Thread view — only shown when there are multiple messages in the thread
          (and conversation view is on: else each message is shown on its own) */}
      {conversationView && data.thread && data.thread.length > 1 && (() => {
        // Every folder except trash and spam, so replies in Sent show too; a
        // message stored in two folders is listed once (this folder's copy first).
        const skip = /(^|[/.])(trash|spam|junk)$/i;
        const seen = new Set<string>();
        const visibleThread = [...data.thread]
          .sort((x, y) => Number(y.folder_name === activeFolder) - Number(x.folder_name === activeFolder))
          .filter((m) => {
            if (m.uid === data.uid && m.folder_name === data.folder_name) {
              if (m.message_id) seen.add(m.message_id);
              return true;
            }
            if (skip.test(m.folder_name)) return false;
            if (m.message_id) {
              if (seen.has(m.message_id)) return false;
              seen.add(m.message_id);
            }
            return true;
          });
        return visibleThread.length > 1 ? (
          <ThreadView thread={visibleThread} currentUid={data.uid} currentFolder={data.folder_name} />
        ) : null;
      })()}

      {/* Meeting invitation: answer it here */}
      {data.attachments.some(
        (a) => /^(text\/calendar|application\/ics)/i.test(a.content_type) || /\.ics$/i.test(a.filename ?? ""),
      ) && <InviteCard folder={data.folder_name} uid={data.uid} />}

      {/* Follow-up reminder and muted conversation */}
      <ConversationNotes folder={data.folder_name} uid={data.uid} />

      {/* Sender warnings (look-alike domain, DMARC fail, borrowed name): never blocking */}
      <SenderTrustBanner message={data} />

      {/* Remote resources banner */}
      {showRemoteBanner && (
        <div className="flex shrink-0 items-center gap-2 border-b border-border bg-muted/50 px-4 py-2">
          <ShieldAlert className="size-4 shrink-0 text-muted-foreground" />
          <span className="flex-1 text-xs text-muted-foreground">
            {t("remote.blocked")}
          </span>
          <Button
            variant="outline"
            size="sm"
            className="h-6 text-xs"
            onClick={() => allowRemote(messageKey)}
          >
            {t("remote.allow")}
          </Button>
          {remoteView.heldBack && remoteImageSettings?.mode === "known" && sender.includes("@") && (
            <Button
              variant="ghost"
              size="sm"
              className="h-6 text-xs"
              disabled={allowImagesFrom.isPending}
              onClick={alwaysShowImages}
            >
              {t("remote.alwaysAllow")}
            </Button>
          )}
        </div>
      )}

      {/* Body area — fills remaining space */}
      {/* Scrolls plain-text bodies; HTML bodies fill it and scroll themselves. */}
      <div className="min-h-0 flex-1 overflow-y-auto" key={messageKey}>
        {showHeaders ? (
          <pre className="h-full overflow-auto whitespace-pre-wrap break-words p-4 text-xs leading-relaxed text-foreground">
            {data.raw_headers || t("view.noHeaders")}
          </pre>
        ) : bodyMode === "plain" ? (
          <pre className="h-full overflow-auto whitespace-pre-wrap break-words p-4 text-sm leading-relaxed text-foreground">
            {data.text ? <LinkifiedText text={data.text} /> : t("view.noPlainText")}
          </pre>
        ) : (
          <PgpBodyView
            key={`${data.folder_name}-${data.uid}`}
            message={data}
            emailTheme={emailTheme}
            blockRemoteResources={remoteView.blockRemote}
            blockProxiedImages={remoteView.blockProxied}
            lightEmailsDark={lightEmailsDark} />
        )}
      </div>
    </div>
  );

  return (
    <AnimatePresence mode="wait" initial={false}>
      <AnimatedDiv
        key={messageKey}
        data-testid="reading-pane-message-transition"
        variants={paneVariants}
        initial={paneVariants.initial}
        animate={paneVariants.animate}
        exit={paneVariants.exit}
        className="h-full min-w-0 w-full"
      >
        {paneContent}
      </AnimatedDiv>
    </AnimatePresence>
  );
}

/**
 * Below this width (of the row under the headers) the view toggles show
 * their icons alone, with the label as tooltip and name, so they stay on one
 * line in a narrow reading pane (beside the list on a foldable).
 */
export const COMPACT_VIEW_TOGGLES_PX = 480;

/** The row of view toggles under the headers: one line, compact when narrow. */
function ViewToggleRow({ children }: { children: (compact: boolean) => ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  const width = useElementWidth(ref);
  const compact = width !== null && width < COMPACT_VIEW_TOGGLES_PX;
  return (
    <div
      ref={ref}
      data-testid="view-toggles"
      data-compact={compact ? "true" : undefined}
      className="hidden min-w-0 flex-nowrap gap-1 overflow-x-auto pt-1 md:flex"
    >
      {children(compact)}
    </div>
  );
}

/**
 * The message's subject: two lines at most, a tap or click shows the whole of a
 * longer one (and folds it again). Only a cut-off subject reacts.
 */
function SubjectHeading({ subject }: { subject: string }) {
  const ref = useRef<HTMLHeadingElement>(null);
  const [expanded, setExpanded] = useState(false);
  const [clamped, setClamped] = useState(false);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el || expanded) return;
    const measure = () => setClamped(el.scrollHeight > el.clientHeight + 1);
    measure();
    const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(measure) : null;
    ro?.observe(el);
    return () => ro?.disconnect();
  }, [subject, expanded]);
  const interactive = clamped || expanded;
  return (
    <h2
      ref={ref}
      data-testid="reading-subject"
      className={`text-lg font-bold leading-tight break-words [overflow-wrap:anywhere] ${expanded ? "" : "line-clamp-2"} ${interactive ? "cursor-pointer" : ""}`}
      title={clamped && !expanded ? subject : undefined}
      aria-expanded={interactive ? expanded : undefined}
      role={interactive ? "button" : undefined}
      tabIndex={interactive ? 0 : undefined}
      onClick={interactive ? () => setExpanded((v) => !v) : undefined}
      onKeyDown={
        interactive
          ? (e) => {
              if (e.key === "Enter" || e.key === " ") {
                e.preventDefault();
                setExpanded((v) => !v);
              }
            }
          : undefined
      }
    >
      {subject}
    </h2>
  );
}

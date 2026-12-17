"use client";

import { useEffect } from "react";
import { toast } from "sonner";
import { fetchAccounts } from "@/lib/api";
import { uploadDraftFiles } from "@/lib/draftUpload";
import { translate } from "@/lib/i18n";
import { textToHtml } from "@/lib/mailto";
import { chatShareText, offerShare } from "@/lib/chatShare";
import {
  SHARE_PENDING_EVENT,
  clearPendingShare,
  discardShare,
  isFreshShare,
  loadSharedContent,
  pendingShare,
  shareBody,
  shareFromSearch,
  stashShareFromLocation,
  type SharedContent,
} from "@/lib/shareTarget";
import { useComposeStore } from "@/stores/useComposeStore";
import { useUiStore } from "@/stores/useUiStore";
import { randomUUID } from "@/lib/uuid";
import { sharedContactsOf, vcardOfShare } from "@/lib/vcardShare";

/** Put a share's files on the open message as draft attachments (like dropping them on it). */
export async function attachSharedFiles(files: File[]): Promise<void> {
  const store = useComposeStore.getState();
  const draftId = store.draftId ?? randomUUID();
  if (!store.draftId) store.setDraftId(draftId);
  await uploadDraftFiles(draftId, files, {
    keep: () => useComposeStore.getState().draftId === draftId,
    onUploaded: (atts) =>
      useComposeStore.getState().addAttachments(
        atts.map((a) => ({ id: a.id, filename: a.filename, contentType: a.content_type, size: a.size })),
      ),
  });
}

/**
 * A share of contact cards only (lib/vcardShare): Contacts opens with them
 * (the form prefilled, or a preview of several). True when the share was
 * contacts (also when none could be read: said, not sent on as mail).
 */
export async function openSharedContacts(share: { text: string; files: File[] }): Promise<boolean> {
  let vcf: string | null;
  try {
    vcf = await vcardOfShare(share);
  } catch {
    vcf = null;
  }
  if (vcf === null) return false;
  const shared = sharedContactsOf(vcf);
  if (shared.cards.length === 0) {
    toast.error(translate("contacts.shareImport")("invalid"));
    return true;
  }
  const ui = useUiStore.getState();
  ui.setSharedContacts(shared);
  ui.setContact(null, true);
  return true;
}

function openShared(content: SharedContent): void {
  useComposeStore.getState().openCompose();
  const { isHtml } = useComposeStore.getState();
  const body = shareBody(content);
  useComposeStore.setState({
    subject: content.title.trim(),
    body: body ? (isHtml ? textToHtml(body) : body) : "",
  });
}

/**
 * Opened from Android's share sheet (manifest share_target, received by the
 * service worker): start a new message with the shared title as subject, the
 * text and link as body and the files as attachments; with chat or Notes
 * on, the person first chooses between a new mail, a chat and a note
 * (lib/chatShare). The share waits in
 * session storage (stashed by the auth layout too) until the session is
 * confirmed, and its stored files are deleted once used.
 */
export function useShareLaunch() {
  useEffect(() => {
    let cancelled = false;

    const openPending = () => {
      if (pendingShare() === null) return;
      fetchAccounts()
        .then(async (data) => {
          if (cancelled || data.accounts.length === 0) return;
          // Read again: another run may have taken it meanwhile.
          const share = pendingShare();
          if (share === null) return;
          clearPendingShare();
          const t = translate("compose.toast");
          let content: SharedContent | null = null;
          try {
            content = await loadSharedContent(share);
          } catch {
            content = null;
          }
          try {
            if (!content) {
              toast.error(t("shareFailed"));
              return;
            }
            if (content.rejected.length > 0) {
              toast.warning(t("shareSkipped", { names: content.rejected.map((r) => r.name).join(", ") }));
            }
            const shared = content;
            if (await openSharedContacts(shared)) return;
            const toMail = async () => {
              openShared(shared);
              if (shared.files.length > 0) {
                try {
                  await attachSharedFiles(shared.files);
                } catch (e) {
                  toast.error(t("uploadFailed", { error: e instanceof Error ? e.message : String(e) }));
                }
              }
            };
            // The files are read already: the stored share can go either way.
            await offerShare({ text: chatShareText(shared.title, shared.text, shared.url), files: shared.files }, () => void toMail(), {
              title: shared.title,
              text: shared.text,
              url: shared.url,
            });
          } finally {
            if (share.kind === "stored") await discardShare(share.id);
          }
        })
        .catch(() => {
          // Not signed in: the layout goes to the login page; the share waits.
        });
    };

    const fromAddress = shareFromSearch(window.location.search);
    if (fromAddress !== null) isFreshShare(fromAddress);
    stashShareFromLocation();
    openPending();

    window.addEventListener(SHARE_PENDING_EVENT, openPending);
    return () => {
      cancelled = true;
      window.removeEventListener(SHARE_PENDING_EVENT, openPending);
    };
  }, []);
}

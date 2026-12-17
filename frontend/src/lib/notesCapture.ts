/**
 * Notes made from the rest of Rave (backend routes/notebook_capture.rs): a
 * mail saved as a note in the Inbox or added to a note (converted on the
 * server, with its pictures and files), and a note's `mid:` link back to
 * its mail.
 */
import { toast } from "sonner";
import { apiPost } from "@/lib/api";
import { ApiRequestError, errorMessage } from "@/lib/apiErrors";
import { translate } from "@/lib/i18n";
import { useUiStore } from "@/stores/useUiStore";
import type { NoteDetail } from "@/types/generated/NoteDetail";
import type { NoteFromMailBody } from "@/types/generated/NoteFromMailBody";

/** The header words a mail gets in a note, and the Inbox's name, in the user's language. */
function mailLabels(): NonNullable<NoteFromMailBody["labels"]> {
  const t = translate("notes.capture");
  return { from: t("from"), date: t("date"), open: t("openEmail"), untitled: t("noSubject"), inbox: t("inbox") };
}

/** Open a note (the toast's Open). */
export function showNote(id: string): void {
  useUiStore.getState().setNotesPlace(id, true);
}

/**
 * A mail as a new note in the Inbox (`noteId` absent) or at the end of a
 * note, with its own pictures and its files; the times in the browser's zone.
 */
export function noteFromMail(folderId: string, uid: number, noteId?: string): Promise<NoteDetail> {
  const body: NoteFromMailBody = {
    folder_id: folderId,
    uid,
    ...(noteId ? { note_id: noteId } : {}),
    attachments: true,
    // (`|| 0`: UTC is 0, not -0.)
    utc_offset: -new Date().getTimezoneOffset() || 0,
    labels: mailLabels(),
  };
  return apiPost<NoteDetail>("/notebook/from-mail", body as unknown as Record<string, unknown>);
}

/** Open the mail a note's `mid:` link names, wherever it is now (by its Message-ID). */
export async function openMailLink(link: string): Promise<void> {
  try {
    const { folder, uid } = await apiPost<{ folder: string; uid: number }>("/notebook/mail-link", { link });
    window.location.hash = `#/mail/${encodeURIComponent(folder)}/${uid}`;
  } catch (err) {
    const gone = err instanceof ApiRequestError && err.code === "NOTEBOOK_MAIL_GONE";
    toast.error(gone ? translate("notes.capture")("mailGone") : errorMessage(err));
  }
}

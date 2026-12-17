/**
 * Notes made from the rest of Rave (backend routes/notebook_capture.rs): a
 * mail saved as a note in the Inbox or added to a note (converted on the
 * server, with its pictures and files), something shared from the phone
 * kept as a note in the Inbox, and a note's `mid:` link back to its mail.
 */
import { toast } from "sonner";
import { apiPost, apiPostBytes } from "@/lib/api";
import { ApiRequestError, errorMessage } from "@/lib/apiErrors";
import { translate } from "@/lib/i18n";
import { saveNote } from "@/hooks/useNotebook";
import { useUiStore } from "@/stores/useUiStore";
import type { NoteAttachmentEntry } from "@/types/generated/NoteAttachmentEntry";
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

/** The Inbox note (made when missing, named in the user's language). */
export function openInbox(): Promise<NoteDetail> {
  return apiPost<NoteDetail>(`/notebook/inbox?name=${encodeURIComponent(translate("notes.capture")("inbox"))}`, {});
}

const PICTURE = /^image\/(png|jpeg|gif|webp)$/i;

/** A file's name as Markdown link text. */
function mdText(s: string): string {
  return s.replace(/[\\`*_[\]<>]/g, (c) => `\\${c}`);
}

/** Something shared to Rave: its title, text, link and files. */
export interface SharedForNote {
  title: string;
  text: string;
  url: string;
  files: File[];
}

/** A shared thing's note title: its title, else the text's first line, else the link. */
export function sharedNoteTitle(share: Pick<SharedForNote, "title" | "text" | "url">): string {
  const line = share.text.trim().split("\n")[0]?.trim() ?? "";
  const title = share.title.trim() || line || share.url.trim() || translate("notes.capture")("shared");
  return title.length > 120 ? `${title.slice(0, 119)}…` : title;
}

/** A shared thing's note text: the text, then the link unless the text already has it. */
export function sharedNoteBody(share: Pick<SharedForNote, "text" | "url">): string {
  const text = share.text.trim();
  const url = share.url.trim();
  if (!url || text.includes(url)) return text;
  return text ? `${text}\n\n${url}` : url;
}

/**
 * Keep a share as a new note in the Inbox: its text and link, its files as
 * the note's attachments (pictures shown, other files as links). Answers
 * the note; files that could not be stored are named in a toast.
 */
export async function saveShareAsNote(share: SharedForNote): Promise<NoteDetail> {
  const inbox = await openInbox();
  let note = await apiPost<NoteDetail>("/notebook/notes", { parent_id: inbox.id, title: sharedNoteTitle(share), body: sharedNoteBody(share) });
  if (share.files.length === 0) return note;
  const stored: NoteAttachmentEntry[] = [];
  for (const f of share.files) {
    try {
      stored.push(await apiPostBytes<NoteAttachmentEntry>(`/notebook/notes/${encodeURIComponent(note.id)}/attachments?name=${encodeURIComponent(f.name)}`, f));
    } catch (err) {
      toast.error(translate("notes.capture")("fileFailed", { name: f.name, error: errorMessage(err) }));
    }
  }
  if (stored.length === 0) return note;
  const lines = stored.map((a) => (PICTURE.test(a.mime) ? `![${mdText(a.name)}](attachment:${a.id})` : `[${mdText(a.name)}](attachment:${a.id})`));
  const body = [note.body.trim(), ...lines].filter(Boolean).join("\n\n");
  note = await saveNote(note.id, { body }, note.etag);
  return note;
}

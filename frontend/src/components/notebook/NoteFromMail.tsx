"use client";

import { useState, type ReactNode } from "react";
import { toast } from "sonner";
import { useNotebookEnabled } from "@/hooks/useNotebook";
import { errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { noteFromMail, showNote } from "@/lib/notesCapture";
import { NotePickerDialog } from "./NotePickerDialog";

/** A mail to save: its folder id (as the API gives it) and UID. */
export interface MailForNote {
  folderId: string;
  uid: number;
}

export interface NoteFromMailActions {
  /** Save as note: a new note in the Inbox. */
  save: (mail: MailForNote) => void;
  /** Add to note…: pick a note, the mail goes at its end. */
  add: (mail: MailForNote) => void;
}

/**
 * "Save as note" and "Add to note…" for the open mail (reading pane ⋯ menu,
 * the phone's menu): `actions` is null when the server has no Notes, and
 * `dialog` (the note picker of Add to note…) is to be rendered by the caller.
 * After saving, a toast opens the note.
 */
export function useNoteFromMail(): { actions: NoteFromMailActions | null; dialog: ReactNode } {
  const t = useTranslations("notes.capture");
  const enabled = useNotebookEnabled();
  const [picking, setPicking] = useState<MailForNote | null>(null);

  const run = (mail: MailForNote, noteId?: string) => {
    noteFromMail(mail.folderId, mail.uid, noteId).then(
      (note) => toast.success(noteId ? t("added", { title: note.title }) : t("saved"), { action: { label: t("open"), onClick: () => showNote(note.id) } }),
      (err) => toast.error(errorMessage(err)),
    );
  };

  const dialog = picking ? (
    <NotePickerDialog
      title={t("addToNoteTitle")}
      confirmLabel={t("add")}
      allowTop={false}
      onClose={() => setPicking(null)}
      onPick={(id) => {
        const mail = picking;
        setPicking(null);
        if (id) run(mail, id);
      }}
    />
  ) : null;

  return { actions: enabled ? { save: (mail) => run(mail), add: setPicking } : null, dialog };
}

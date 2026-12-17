"use client";

import { useCallback, useEffect, useMemo, useState, type RefObject } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import type { Editor, JSONContent } from "@tiptap/react";
import { AttachFromFilesDialog, fileImageForInserting, isWebImage } from "@/components/files/AttachFromFilesDialog";
import { FilePreview } from "@/components/files/FilePreview";
import type { PickedImage } from "@/components/mail/RichTextEditor";
import { AttachmentPreviewer } from "@/components/mail/ReadingPane/AttachmentPreviewer";
import { useFileDetail, useFilesEnabled } from "@/hooks/useFiles";
import { attachToNote, noteKey, uploadNoteAttachment } from "@/hooks/useNotebook";
import { useServerCapability } from "@/hooks/usePgp";
import { ApiRequestError, errorMessage } from "@/lib/apiErrors";
import { attachmentPreviewUrl, attachmentUrl } from "@/lib/notebook";
import { useTranslations } from "@/lib/i18n";
import type { FileEntry } from "@/types/files";
import type { NoteAttachmentEntry } from "@/types/generated/NoteAttachmentEntry";

/** What a link in a note opens in the app's viewer: one of its attachments, or a file of My files. */
export type NoteFileTarget = { attachment: string } | { file: number };

/** The viewer's target of a link's address (`attachment:<id>`, `files:<id>`), else null. */
export function fileTargetOf(href: string): NoteFileTarget | null {
  if (href.startsWith("attachment:")) return { attachment: href.slice(11) };
  const file = /^files:([1-9]\d{0,15})$/.exec(href);
  return file ? { file: Number(file[1]) } : null;
}

/** Links to `items` at the cursor, each followed by a space. */
export function insertLinks(editor: Editor, items: { name: string; href: string }[]): void {
  const content: JSONContent[] = items.flatMap((i) => [
    { type: "text", text: i.name, marks: [{ type: "link", attrs: { href: i.href } }] },
    { type: "text", text: " " },
  ]);
  editor.chain().focus().insertContent(content).run();
}

/**
 * Files and Immich in the note's editor: where *Insert image* may take a
 * picture from, how a picked one becomes an attachment (on the server: a
 * file of My files shares its bytes, an Immich photo is fetched there), and
 * *Insert from Files* (any file, as an attachment or a link to the file).
 */
export function useNoteFileInsert(noteId: string, editorRef: RefObject<Editor | null>) {
  const t = useTranslations("notes");
  const qc = useQueryClient();
  const filesOn = useFilesEnabled();
  // The image menu offers Immich once it knows an account is connected (as in compose).
  const immichOn = useServerCapability("immich", false);
  const imageSources = useMemo(() => ({ files: filesOn, immich: immichOn }), [filesOn, immichOn]);
  const [picking, setPicking] = useState(false);
  const changed = useCallback(() => void qc.invalidateQueries({ queryKey: noteKey(noteId) }), [qc, noteId]);

  const pickedImage = useCallback(
    async (pick: PickedImage): Promise<string | null> => {
      try {
        let a: NoteAttachmentEntry;
        if ("asset" in pick) a = await attachToNote(noteId, { immich_asset_id: pick.asset.id });
        else if (isWebImage(pick.file)) a = await attachToNote(noteId, { file_id: pick.file.id });
        // HEIC and Photoshop pictures: the server's JPEG of them, as a picture from the computer.
        else a = await uploadNoteAttachment(noteId, await fileImageForInserting(pick.file));
        return attachmentUrl(a.id);
      } finally {
        changed();
      }
    },
    [noteId, changed],
  );

  /** Picked files as attachments: pictures shown in the text, the rest as links that open them. */
  const attach = useCallback(
    async (files: FileEntry[]) => {
      setPicking(false);
      const links: { name: string; href: string }[] = [];
      for (const f of files) {
        try {
          const a = await attachToNote(noteId, { file_id: f.id });
          const editor = editorRef.current;
          if (!editor || editor.isDestroyed) continue;
          if (isWebImage(f)) editor.chain().focus().setImage({ src: attachmentUrl(a.id) }).run();
          else links.push({ name: a.name, href: `attachment:${a.id}` });
        } catch (e) {
          toast.error(t("attachFailed", { name: f.name, error: errorMessage(e) }));
        }
      }
      changed();
      const editor = editorRef.current;
      if (links.length && editor && !editor.isDestroyed) insertLinks(editor, links);
    },
    [noteId, editorRef, changed, t],
  );

  /** Picked files as links to them in Files (they follow the file's later changes). */
  const link = useCallback(
    (files: FileEntry[]) => {
      setPicking(false);
      const editor = editorRef.current;
      if (editor && !editor.isDestroyed) insertLinks(editor, files.map((f) => ({ name: f.name, href: `files:${f.id}` })));
    },
    [editorRef],
  );

  const dialog = picking ? (
    <AttachFromFilesDialog mode="note" onAttach={(files) => void attach(files)} onLinkFiles={link} onClose={() => setPicking(false)} />
  ) : null;

  const open = useCallback(() => setPicking(true), []);
  return { imageSources, pickedImage, insertFromFiles: filesOn ? open : null, dialog };
}

/**
 * An attachment of the note, or a file of My files a link points at, in
 * the app's viewer: pictures, PDF, office documents (converted), text;
 * a file of My files also has *Edit* when an editor takes it.
 */
export function NoteFileViewer({ target, attachments, onClose }: { target: NoteFileTarget; attachments: NoteAttachmentEntry[]; onClose: () => void }) {
  if ("file" in target) return <LinkedFileViewer id={target.file} onClose={onClose} />;
  return <AttachmentViewer id={target.attachment} attachments={attachments} onClose={onClose} />;
}

function AttachmentViewer({ id, attachments, onClose }: { id: string; attachments: NoteAttachmentEntry[]; onClose: () => void }) {
  const officePreview = useServerCapability("office_preview", false);
  const a = attachments.find((x) => x.id === id);
  // Not in this note (a link copied from another): its bytes in a new browser tab, as before.
  useEffect(() => {
    if (a) return;
    window.open(attachmentUrl(id), "_blank", "noopener");
    onClose();
  }, [a, id, onClose]);
  if (!a) return null;
  return (
    <AttachmentPreviewer
      attachments={[{ id: a.id, filename: a.name, content_type: a.mime || "application/octet-stream", size: a.size, content_id: null, inline: false }]}
      baseUrl=""
      accountId={null}
      initialIndex={0}
      onClose={onClose}
      officePreview={officePreview}
      urlOf={(x) => attachmentUrl(x.id)}
      officeUrlOf={(x) => attachmentPreviewUrl(x.id)}
    />
  );
}

function LinkedFileViewer({ id, onClose }: { id: number; onClose: () => void }) {
  const t = useTranslations("notes");
  const { data, error } = useFileDetail(id);
  const gone = !!error || (!!data && data.file.kind !== "file");
  useEffect(() => {
    if (!gone) return;
    toast.error(!error || (error instanceof ApiRequestError && error.status === 404) ? t("fileGone") : errorMessage(error));
    onClose();
  }, [gone, error, onClose, t]);
  if (!data || gone) return null;
  return <FilePreview files={[data.file]} initial={id} onClose={onClose} />;
}

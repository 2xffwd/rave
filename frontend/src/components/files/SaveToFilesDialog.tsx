"use client";

import { useState } from "react";
import { toast } from "sonner";
import { Input } from "@/components/ui/input";
import { useFileList, useSaveAttachmentToFiles } from "@/hooks/useFiles";
import { errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import type { ImageOp } from "@/lib/imageEdit";
import { useUiStore } from "@/stores/useUiStore";
import { FolderPickerDialog } from "./FolderPickerDialog";

/** The folder *Save to Files* uses when none is chosen (backend files::SAVED_FROM_MAIL). */
export const SAVED_FROM_MAIL = "Saved from mail";

/** A mail attachment to save. */
export interface AttachmentRef {
  folder: string;
  uid: number;
  attachmentId: string;
  filename: string;
  /** A picture's quick edits (#107): the copy saved is the edited picture. */
  imageOps?: ImageOp[];
  /** Told whether it was saved, when the dialog closes. */
  done?: (saved: boolean) => void;
}

/**
 * A mail attachment's quick edits saved as a copy in Files: Save opens
 * *Save to Files* for it (`open`), and says whether it was saved.
 */
export function editedCopyOf(ref: AttachmentRef, open: (ref: AttachmentRef) => void): { kind: "copy"; save: (ops: ImageOp[]) => Promise<boolean> } {
  return { kind: "copy", save: (imageOps) => new Promise<boolean>((done) => open({ ...ref, imageOps, done })) };
}

/**
 * *Save to Files* for a mail attachment: a folder of My files (at first
 * *Saved from mail*, made when missing) and the name. The file keeps a link
 * back to the message and gets the message's tags. With `imageOps`, the
 * picture as edited is saved (a GIF as PNG).
 */
export function SaveToFilesDialog({ attachment, onClose: close }: { attachment: AttachmentRef; onClose: () => void }) {
  const t = useTranslations("files");
  const onClose = () => {
    attachment.done?.(false);
    close();
  };
  const top = useFileList(null);
  const save = useSaveAttachmentToFiles();
  const [name, setName] = useState(attachment.filename);
  if (top.isLoading) return null;
  const savedFromMail = top.data?.items.find((f) => f.kind === "folder" && f.name.toLowerCase() === SAVED_FROM_MAIL.toLowerCase());

  const pick = (folder: number | null) => {
    save.mutate(
      {
        folder: attachment.folder,
        uid: attachment.uid,
        attachmentId: attachment.attachmentId,
        // At the top without the default folder: the server makes *Saved from mail*.
        parent: folder,
        name: name.trim() && name.trim() !== attachment.filename ? name.trim() : undefined,
        imageOps: attachment.imageOps,
      },
      {
        onSuccess: (f) => {
          attachment.done?.(true);
          close();
          toast.success(t("savedTo", { name: f.name }), {
            action: { label: t("show"), onClick: () => useUiStore.getState().setFilesPlace(f.parent_id === null ? null : String(f.parent_id), true) },
          });
        },
        onError: (e) => toast.error(errorMessage(e)),
      },
    );
  };

  return (
    <FolderPickerDialog
      title={t("saveToFilesTitle")}
      confirmLabel={(at) => (at === null ? t("saveToDefault") : t("saveHere"))}
      initial={savedFromMail?.id ?? null}
      onPick={pick}
      onClose={onClose}
      pending={save.isPending}
      testId="save-to-files-dialog"
    >
      <div>
        <label htmlFor="save-to-files-name" className="text-sm font-medium">
          {t("name")}
        </label>
        <Input id="save-to-files-name" className="mt-1.5" value={name} maxLength={255} onChange={(e) => setName(e.target.value)} />
        <p className="mt-1 text-xs text-muted-foreground">{attachment.imageOps?.length ? t("saveEditedImageHint") : t("saveToFilesHint")}</p>
      </div>
    </FolderPickerDialog>
  );
}

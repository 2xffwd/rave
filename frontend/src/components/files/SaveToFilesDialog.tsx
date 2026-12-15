"use client";

import { useState } from "react";
import { toast } from "sonner";
import { Input } from "@/components/ui/input";
import { useFileList, useSaveAttachmentToFiles, useSaveBodyImageToFiles, useSaveChatFileToFiles } from "@/hooks/useFiles";
import { useSaveImmichToFiles } from "@/hooks/useImmich";
import { errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import type { ImageOp } from "@/lib/imageEdit";
import { useUiStore } from "@/stores/useUiStore";
import { FolderPickerDialog } from "./FolderPickerDialog";

/** The folder *Save to Files* uses when none is chosen (backend files::SAVED_FROM_MAIL). */
export const SAVED_FROM_MAIL = "Saved from mail";
/** The same for chat files (backend files::SAVED_FROM_CHAT). */
export const SAVED_FROM_CHAT = "Saved from chat";

/** The same for Immich photos (backend files::SAVED_FROM_IMMICH). */
export const SAVED_FROM_IMMICH = "Saved from Immich";

/** A photo in Immich to save (a copy; the original in Immich is not changed). */
export interface ImmichRef {
  assetId: string;
  filename: string;
  /** Quick edits: the copy saved is the edited picture. */
  imageOps?: ImageOp[];
  done?: (saved: boolean) => void;
}

/** A mail attachment to save. */
export interface AttachmentRef {
  folder: string;
  uid: number;
  attachmentId: string;
  filename: string;
  /**
   * Send the name even when left as it is: a picture in a mail's text is
   * named after its address (`image-2.png`), which the attachment may not be.
   */
  sendName?: boolean;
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

/** A picture in a mail's text that is not an attachment: through the image proxy, or a data: URI. */
export interface BodyImageRef {
  folder: string;
  uid: number;
  src: string;
  filename: string;
}

/** A file posted in a chat, to save. */
export interface ChatFileRef {
  roomId: string;
  eventId: string;
  filename: string;
}

/**
 * *Save to Files* for a mail attachment or a chat file: a folder of My files
 * (at first *Saved from mail* or *Saved from chat*, made when missing) and
 * the name. The file keeps a link back to the message; from mail it gets the
 * message's tags. With an attachment's `imageOps`, the picture as edited is
 * saved (a GIF as PNG); its `done` is told whether it was saved.
 */
export function SaveToFilesDialog({
  attachment,
  chatFile,
  bodyImage,
  immich,
  onClose: close,
}: {
  attachment?: AttachmentRef;
  chatFile?: ChatFileRef;
  bodyImage?: BodyImageRef;
  immich?: ImmichRef;
  onClose: () => void;
}) {
  const t = useTranslations("files");
  const onClose = () => {
    attachment?.done?.(false);
    immich?.done?.(false);
    close();
  };
  const top = useFileList(null);
  const saveAttachment = useSaveAttachmentToFiles();
  const saveChat = useSaveChatFileToFiles();
  const saveImage = useSaveBodyImageToFiles();
  const saveImmich = useSaveImmichToFiles();
  const filename = chatFile?.filename ?? bodyImage?.filename ?? immich?.filename ?? attachment?.filename ?? "";
  const [name, setName] = useState(filename);
  if (top.isLoading) return null;
  const fromChat = !!chatFile;
  const defaultName = fromChat ? SAVED_FROM_CHAT : immich ? SAVED_FROM_IMMICH : SAVED_FROM_MAIL;
  const savedDefault = top.data?.items.find((f) => f.kind === "folder" && f.name.toLowerCase() === defaultName.toLowerCase());
  const pending = saveAttachment.isPending || saveChat.isPending || saveImage.isPending || saveImmich.isPending;

  const ops = attachment?.imageOps ?? immich?.imageOps;

  const pick = (folder: number | null) => {
    const newName = name.trim() && (name.trim() !== filename || attachment?.sendName) ? name.trim() : undefined;
    // At the top without the default folder: the server makes it.
    const saving = immich
      ? saveImmich.mutateAsync({ assetId: immich.assetId, parent: folder, name: newName, imageOps: immich.imageOps })
      : chatFile
      ? saveChat.mutateAsync({ roomId: chatFile.roomId, eventId: chatFile.eventId, parent: folder, name: newName })
      : bodyImage
      ? saveImage.mutateAsync({ folder: bodyImage.folder, uid: bodyImage.uid, src: bodyImage.src, parent: folder, name: newName })
      : saveAttachment.mutateAsync({
          folder: attachment!.folder,
          uid: attachment!.uid,
          attachmentId: attachment!.attachmentId,
          parent: folder,
          name: newName,
          imageOps: attachment!.imageOps,
        });
    saving.then(
      (f) => {
        attachment?.done?.(true);
        immich?.done?.(true);
        close();
        toast.success(t("savedTo", { name: f.name }), {
          action: { label: t("show"), onClick: () => useUiStore.getState().setFilesPlace(f.parent_id === null ? null : String(f.parent_id), true) },
        });
      },
      (e) => toast.error(errorMessage(e)),
    );
  };

  return (
    <FolderPickerDialog
      title={t("saveToFilesTitle")}
      confirmLabel={(at) => (at === null ? (fromChat ? t("saveToDefaultChat") : immich ? t("immich.saveToDefault") : t("saveToDefault")) : t("saveHere"))}
      initial={savedDefault?.id ?? null}
      onPick={pick}
      onClose={onClose}
      pending={pending}
      testId="save-to-files-dialog"
    >
      <div>
        <label htmlFor="save-to-files-name" className="text-sm font-medium">
          {t("name")}
        </label>
        <Input id="save-to-files-name" className="mt-1.5" value={name} maxLength={255} onChange={(e) => setName(e.target.value)} />
        <p className="mt-1 text-xs text-muted-foreground">
          {immich ? (ops?.length ? t("immich.saveEditedHint") : t("immich.saveHint")) : fromChat ? t("saveToFilesChatHint") : ops?.length ? t("saveEditedImageHint") : t("saveToFilesHint")}
        </p>
      </div>
    </FolderPickerDialog>
  );
}

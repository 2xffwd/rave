"use client";

import { useState, type ReactNode } from "react";
import { Copy, Download, Eye, FolderInput } from "lucide-react";
import { PointMenu, type PointMenuItem } from "@/components/shared/PointMenu";
import { SaveToFilesDialog, type AttachmentRef, type BodyImageRef } from "@/components/files/SaveToFilesDialog";
import { useFilesEnabled } from "@/hooks/useFiles";
import { canCopyImages, copyImageWithToast, saveUrlAs, type BodyImage } from "@/lib/bodyImage";
import { useTranslations } from "@/lib/i18n";

/** The message a mail's pictures belong to (for Save to Files). */
export interface BodyImageMessage {
  folder: string;
  uid: number;
}

/**
 * Save to Files for the pictures of a message's text: an inline (cid:)
 * picture as the attachment it is, a remote (image proxy) or data: picture
 * by its address. `saveToFiles(image)` is null where it cannot be (Files
 * off, no message on the server, a picture decrypted in this browser).
 */
export function useBodyImageSave(message: BodyImageMessage | null | undefined): {
  saveToFiles: (image: BodyImage) => (() => void) | null;
  dialog: ReactNode;
} {
  const filesOn = useFilesEnabled();
  const [saving, setSaving] = useState<{ attachment?: AttachmentRef; bodyImage?: BodyImageRef } | null>(null);
  const saveToFiles = (image: BodyImage) => {
    if (!filesOn || !message || image.kind === "local") return null;
    // The server keeps no SVG from a data: URI (it can carry script).
    if (image.kind === "data" && /^data:image\/svg/i.test(image.src)) return null;
    if (image.kind === "inline" && image.part !== undefined) {
      return () => setSaving({ attachment: { folder: message.folder, uid: message.uid, attachmentId: image.part!, filename: image.name, sendName: true } });
    }
    return () => setSaving({ bodyImage: { folder: message.folder, uid: message.uid, src: image.src, filename: image.name } });
  };
  const dialog = saving && <SaveToFilesDialog attachment={saving.attachment} bodyImage={saving.bodyImage} onClose={() => setSaving(null)} />;
  return { saveToFiles, dialog };
}

/**
 * The menu of a picture in a mail's text (right-click, long press, Shift+F10):
 * Save to Files…, Save as…, Copy image, Open in preview.
 */
export function BodyImageMenu({
  image,
  at,
  onClose,
  onPreview,
  onSaveToFiles,
  returnFocus,
}: {
  image: BodyImage;
  at: { x: number; y: number };
  onClose: () => void;
  onPreview: () => void;
  onSaveToFiles: (() => void) | null;
  returnFocus?: HTMLElement | null;
}) {
  const t = useTranslations("imageMenu");
  const items: PointMenuItem[] = [];
  if (onSaveToFiles) {
    items.push({ key: "files", label: t("saveToFiles"), icon: <FolderInput className="size-4 shrink-0" aria-hidden />, onSelect: onSaveToFiles, testId: "image-menu-save-to-files" });
  }
  items.push({ key: "save-as", label: t("saveAs"), icon: <Download className="size-4 shrink-0" aria-hidden />, onSelect: () => saveUrlAs(image.src, image.name), testId: "image-menu-save-as" });
  if (canCopyImages()) {
    items.push({
      key: "copy",
      label: t("copyImage"),
      icon: <Copy className="size-4 shrink-0" aria-hidden />,
      onSelect: () => void copyImageWithToast(image.src, t("copied"), t("copyFailed")),
      testId: "image-menu-copy",
    });
  }
  items.push({ key: "preview", label: t("openPreview"), icon: <Eye className="size-4 shrink-0" aria-hidden />, onSelect: onPreview, testId: "image-menu-preview" });
  return <PointMenu at={at} items={items} label={t("label")} onClose={onClose} returnFocus={returnFocus} testId="body-image-menu" />;
}

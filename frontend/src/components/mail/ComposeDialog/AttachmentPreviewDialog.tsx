"use client";

import { Dialog, DialogClose, DialogTitle } from "@/components/ui/Dialog";
import { Paperclip, X, Download } from "lucide-react";
import { formatFileSize } from "./utils";
import { useTranslations } from "@/lib/i18n";

interface Attachment {
  id: string;
  filename: string;
  contentType: string;
  size: number;
}

interface AttachmentPreviewDialogProps {
  attachment: Attachment;
  previewUrl: string;
  onClose: () => void;
}

export function AttachmentPreviewDialog({
  attachment,
  previewUrl,
  onClose,
}: AttachmentPreviewDialogProps) {
  const t = useTranslations("compose.attachmentPreview");
  const tc = useTranslations("common");
  return (
    <Dialog
      onClose={onClose}
      size="full"
      initialFocus={false}
      overlayClassName="bg-black/70"
      bodyClassName="flex items-center justify-center p-4"
      testId="attachment-preview-content-transition"
      header={
        <div className="flex items-center justify-between gap-2 border-b border-border px-4 py-3">
          <DialogTitle className="flex min-w-0 items-center gap-2 text-sm font-semibold">
            <Paperclip className="size-4 shrink-0 text-muted-foreground" aria-hidden />
            <span className="max-w-[400px] truncate">{attachment.filename}</span>
            <span className="shrink-0 text-xs font-normal text-muted-foreground">
              ({formatFileSize(attachment.size)})
            </span>
          </DialogTitle>
          <div className="flex shrink-0 items-center gap-1">
            <a
              href={previewUrl}
              download={attachment.filename}
              className="rounded-md p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
              title={tc("download")}
              aria-label={tc("download")}
            >
              <Download className="size-4" />
            </a>
            <DialogClose
              className="rounded-md p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
              title={tc("close")}
              aria-label={tc("close")}
            >
              <X className="size-4" />
            </DialogClose>
          </div>
        </div>
      }
    >
      {attachment.contentType.startsWith("image/") ? (
        // eslint-disable-next-line @next/next/no-img-element -- data URL from local attachment, not optimizable
        <img
          src={previewUrl}
          alt={attachment.filename}
          className="max-h-full max-w-full object-contain"
        />
      ) : attachment.contentType === "application/pdf" ? (
        <iframe
          src={previewUrl}
          className="h-full w-full border-none"
          title={attachment.filename}
        />
      ) : attachment.filename.endsWith(".txt") || attachment.contentType.startsWith("text/") ? (
        <iframe
          src={previewUrl}
          className="h-full w-full border-none"
          title={attachment.filename}
        />
      ) : (
        <div className="flex flex-col items-center gap-4 text-center">
          <Paperclip className="size-12 text-muted-foreground" />
          <p className="text-sm text-muted-foreground">
            {t("unavailable")}
          </p>
          <a
            href={previewUrl}
            download={attachment.filename}
            className="inline-flex items-center gap-2 rounded-lg bg-primary px-4 py-2 text-sm font-medium text-primary-foreground hover:bg-primary/90"
          >
            <Download className="size-4" />
            {tc("download")}
          </a>
        </div>
      )}
    </Dialog>
  );
}

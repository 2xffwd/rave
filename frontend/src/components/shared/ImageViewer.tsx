"use client";

import { Download, FolderInput, X } from "lucide-react";
import { useTranslations } from "@/lib/i18n";
import { Dialog, DialogClose, DialogTitle } from "@/components/ui/Dialog";
import { ZoomableImage } from "@/components/shared/ZoomableImage";

/**
 * A picture opened over the page (chat pictures, pictures in a mail's text):
 * zoomable, with its name, Save to Files and a download when there are, and a
 * close button.
 * The shared Dialog at full size, drawn as a dark lightbox over the whole window.
 */
export function ImageViewer({
  src,
  download,
  downloadName,
  name,
  onClose,
  onSaveToFiles,
}: {
  src: string;
  download?: string;
  /** The name to save the download as, when not `name`. */
  downloadName?: string;
  name: string;
  onClose: () => void;
  onSaveToFiles?: (() => void) | null;
}) {
  const tc = useTranslations("common");
  const tf = useTranslations("files");
  return (
    <Dialog
      onClose={onClose}
      size="full"
      initialFocus={false}
      testId="chat-lightbox"
      overlayClassName="bg-black/80"
      className="inset-0 rounded-none border-0 bg-transparent text-white shadow-none md:inset-0 md:rounded-none md:border-0"
      bodyClassName="overflow-hidden p-4"
      header={
        <div className="flex items-center gap-2 px-4 py-3">
          <DialogTitle className="min-w-0 flex-1 truncate text-sm font-medium">{name}</DialogTitle>
          {onSaveToFiles && (
            <button
              type="button"
              onClick={onSaveToFiles}
              className="rounded-md p-1.5 hover:bg-white/15"
              title={tf("saveToFiles")}
              aria-label={tf("saveToFiles")}
              data-testid="image-viewer-save-to-files"
            >
              <FolderInput className="size-5" />
            </button>
          )}
          {download && (
            <a href={download} download={downloadName ?? name} className="rounded-md p-1.5 hover:bg-white/15" title={tc("download")} aria-label={tc("download")}>
              <Download className="size-5" />
            </a>
          )}
          <DialogClose className="rounded-md p-1.5 hover:bg-white/15" title={tc("close")} aria-label={tc("close")}>
            <X className="size-5" />
          </DialogClose>
        </div>
      }
    >
      <ZoomableImage src={src} alt={name} onBackgroundClick={onClose} />
    </Dialog>
  );
}

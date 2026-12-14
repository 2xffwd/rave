"use client";

import { useMemo } from "react";
import { AttachmentPreviewer } from "@/components/mail/ReadingPane/AttachmentPreviewer";
import { fileContentUrl, filePreviewUrl } from "@/hooks/useFiles";
import { useServerCapability } from "@/hooks/usePgp";
import { useEditFile } from "@/hooks/useEditor";
import { EditButton } from "./EditButton";
import type { Attachment } from "@/types/message";
import type { FileEntry } from "@/types/files";

/**
 * A file of My files in the attachment viewer (images, PDF in pdf.js, office
 * files converted to PDF, text; otherwise Download), with the other files
 * of the list to step through, and *Edit* when an editor takes it.
 */
export function FilePreview({ files, initial, onClose }: { files: FileEntry[]; initial: number; onClose: () => void }) {
  const officePreview = useServerCapability("office_preview", false);
  const { editorOf, edit } = useEditFile();
  const attachments = useMemo<Attachment[]>(
    () =>
      files
        .filter((f) => f.kind === "file")
        .map((f) => ({ id: String(f.id), filename: f.name, content_type: f.mime || "application/octet-stream", size: f.size, content_id: null, inline: false })),
    [files],
  );
  const index = Math.max(0, attachments.findIndex((a) => a.id === String(initial)));
  if (attachments.length === 0) return null;
  return (
    <AttachmentPreviewer
      attachments={attachments}
      baseUrl=""
      accountId={null}
      initialIndex={index}
      onClose={onClose}
      officePreview={officePreview}
      urlOf={(a) => fileContentUrl(Number(a.id))}
      officeUrlOf={(a) => filePreviewUrl(Number(a.id))}
      actions={(a) => {
        const file = files.find((f) => String(f.id) === a.id);
        if (!file || !editorOf(file.name)) return null;
        return (
          <EditButton
            name={file.name}
            onEdit={() => {
              onClose();
              void edit({ kind: "file", file });
            }}
          />
        );
      }}
    />
  );
}

"use client";

import { useMemo } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { AttachmentPreviewer } from "@/components/mail/ReadingPane/AttachmentPreviewer";
import { editImageFile, fileContentUrl, fileHeicPreviewUrl, filePreviewUrl, invalidateFiles } from "@/hooks/useFiles";
import { ApiRequestError, errorMessage } from "@/lib/apiErrors";
import { isEditableImage } from "@/lib/imageEdit";
import { useTranslations } from "@/lib/i18n";
import { useUiStore } from "@/stores/useUiStore";
import { useServerCapability } from "@/hooks/usePgp";
import { useEditFile } from "@/hooks/useEditor";
import { EditButton } from "./EditButton";
import type { Attachment } from "@/types/message";
import type { FileEntry } from "@/types/files";

/**
 * A file of My files in the attachment viewer (images, PDF in pdf.js, office
 * files converted to PDF, text; otherwise Download), with the other files
 * of the list to step through, and *Edit* when an editor takes it. A
 * picture has quick edits (#107) saved as a new version of it.
 */
export function FilePreview({ files, initial, onClose }: { files: FileEntry[]; initial: number; onClose: () => void }) {
  const officePreview = useServerCapability("office_preview", false);
  const heicPreview = useServerCapability("heic_preview", false);
  const { editorOf, edit } = useEditFile();
  const t = useTranslations("reader.image");
  const qc = useQueryClient();
  const fileOf = (a: Attachment) => files.find((f) => String(f.id) === a.id);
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
      heicPreview={heicPreview}
      // The version in the address, so a picture saved meanwhile is loaded again.
      urlOf={(a) => {
        const etag = fileOf(a)?.etag;
        const url = fileContentUrl(Number(a.id));
        return etag ? `${url}${url.includes("?") ? "&" : "?"}v=${encodeURIComponent(etag)}` : url;
      }}
      officeUrlOf={(a) => filePreviewUrl(Number(a.id))}
      heicUrlOf={(a) => {
        const etag = fileOf(a)?.etag;
        const url = fileHeicPreviewUrl(Number(a.id));
        return etag ? `${url}${url.includes("?") ? "&" : "?"}v=${encodeURIComponent(etag)}` : url;
      }}
      imageEdit={(a) => {
        const file = fileOf(a);
        if (!file || !isEditableImage(file.mime, file.name)) return null;
        return {
          kind: "version",
          save: async (ops) => {
            try {
              const saved = await editImageFile(file.id, file.etag, ops);
              invalidateFiles(qc);
              if (saved.id === file.id) toast.success(t("savedVersion"));
              else
                toast.success(t("savedNext", { name: saved.name }), {
                  action: { label: t("show"), onClick: () => useUiStore.getState().setFilesPlace(saved.parent_id === null ? null : String(saved.parent_id), true) },
                });
              return true;
            } catch (e) {
              toast.error(errorMessage(e));
              // Changed meanwhile: the edit is kept as a conflict version (in Versions).
              if (e instanceof ApiRequestError && e.status === 412) {
                invalidateFiles(qc);
                return true;
              }
              return false;
            }
          },
        };
      }}
      actions={(a) => {
        const file = fileOf(a);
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

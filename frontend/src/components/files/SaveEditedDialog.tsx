"use client";

import { useState } from "react";
import { toast } from "sonner";
import { Input } from "@/components/ui/input";
import { useFileList, uploadFileTo } from "@/hooks/useFiles";
import { apiPost } from "@/lib/api";
import { errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { useUiStore } from "@/stores/useUiStore";
import type { FileEntry } from "@/types/files";
import { FolderPickerDialog } from "./FolderPickerDialog";
import { SAVED_FROM_MAIL } from "./SaveToFilesDialog";

/**
 * *Save to Files* for an edited copy of a mail attachment: the same folder
 * picker as for the attachment itself (*Saved from mail* first, made when
 * missing), with the edited bytes uploaded as a new file.
 */
export function SaveEditedDialog({ file, onClose, onSaved }: { file: File; onClose: () => void; onSaved: (f: FileEntry) => void }) {
  const t = useTranslations("files");
  const top = useFileList(null);
  const [name, setName] = useState(file.name);
  const [pending, setPending] = useState(false);
  if (top.isLoading) return null;
  const savedFromMail = top.data?.items.find((f) => f.kind === "folder" && f.name.toLowerCase() === SAVED_FROM_MAIL.toLowerCase());

  const pick = async (folder: number | null) => {
    setPending(true);
    try {
      let parent = folder;
      if (parent === null) {
        // At the top without the default folder: made now, as the server does for attachments.
        parent = savedFromMail?.id ?? (await apiPost<FileEntry>("/files/folders", { name: SAVED_FROM_MAIL })).id;
      }
      const n = name.trim() || file.name;
      const f = await uploadFileTo(parent, n === file.name ? file : new File([file], n, { type: file.type }));
      toast.success(t("savedTo", { name: f.name }), {
        action: { label: t("show"), onClick: () => useUiStore.getState().setFilesPlace(f.parent_id === null ? null : String(f.parent_id), true) },
      });
      onSaved(f);
    } catch (e) {
      toast.error(errorMessage(e));
    } finally {
      setPending(false);
    }
  };

  return (
    <FolderPickerDialog
      title={t("saveToFilesTitle")}
      confirmLabel={(at) => (at === null ? t("saveToDefault") : t("saveHere"))}
      initial={savedFromMail?.id ?? null}
      onPick={(f) => void pick(f)}
      onClose={onClose}
      pending={pending}
      testId="save-edited-dialog"
    >
      <div>
        <label htmlFor="save-edited-name" className="text-sm font-medium">
          {t("name")}
        </label>
        <Input id="save-edited-name" className="mt-1.5" value={name} maxLength={255} onChange={(e) => setName(e.target.value)} />
      </div>
    </FolderPickerDialog>
  );
}

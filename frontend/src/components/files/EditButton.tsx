"use client";

import { FilePen } from "lucide-react";
import { useTranslations } from "@/lib/i18n";

/** *Edit* in a preview's header (Files, mail attachments): opens the document editor. */
export function EditButton({ name, onEdit }: { name: string; onEdit: () => void }) {
  const t = useTranslations("files.editor");
  return (
    <button
      type="button"
      onClick={onEdit}
      className="rounded-md p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
      title={t("editHint")}
      aria-label={t("editName", { name })}
      data-testid="edit-file"
    >
      <FilePen className="size-4" />
    </button>
  );
}

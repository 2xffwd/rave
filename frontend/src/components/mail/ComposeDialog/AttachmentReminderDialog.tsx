"use client";

import { AlertDialog } from "@/components/ui/AlertDialog";
import { useTranslations } from "@/lib/i18n";

interface AttachmentReminderDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onConfirm: () => void;
}

/** "You mentioned an attachment but none is added" before a send goes. */
export function AttachmentReminderDialog({
  open,
  onOpenChange,
  onConfirm,
}: AttachmentReminderDialogProps) {
  const t = useTranslations("compose");

  return (
    <AlertDialog
      open={open}
      onCancel={() => onOpenChange(false)}
      title={t("attachmentReminder.title")}
      description={t("attachmentReminder.description")}
      cancelLabel={t("attachmentReminder.goBack")}
      confirmLabel={t("sendAnyway")}
      // Enter goes back to the mail, not on with the send.
      initialFocus="cancel"
      onConfirm={() => {
        onOpenChange(false);
        onConfirm();
      }}
      testId="attachment-reminder-content-transition"
    />
  );
}

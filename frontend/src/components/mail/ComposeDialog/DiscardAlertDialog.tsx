"use client";

import { AlertDialog } from "@/components/ui/AlertDialog";
import { useTranslations } from "@/lib/i18n";

interface DiscardAlertDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onConfirm: () => void;
}

export function DiscardAlertDialog({
  open,
  onOpenChange,
  onConfirm,
}: DiscardAlertDialogProps) {
  const t = useTranslations("compose.discard");
  const tc = useTranslations("common");

  return (
    <AlertDialog
      open={open}
      onCancel={() => onOpenChange(false)}
      title={t("title")}
      description={t("description")}
      confirmLabel={tc("discard")}
      destructive
      onConfirm={() => {
        onOpenChange(false);
        onConfirm();
      }}
      testId="discard-alert-content-transition"
    />
  );
}

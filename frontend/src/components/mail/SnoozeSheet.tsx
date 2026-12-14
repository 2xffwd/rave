"use client";

import { SnoozePicker } from "./SnoozeMenu";
import { Sheet } from "@/components/ui/Sheet";
import { useTranslations } from "@/lib/i18n";

/** The snooze picker as a sheet from the bottom of the screen (phones, after a swipe). */
export function SnoozeSheet({
  subject,
  onPick,
  onClose,
}: {
  subject: string;
  onPick: (at: Date) => void;
  onClose: () => void;
}) {
  const t = useTranslations("snooze");
  return (
    <Sheet title={t("snooze")} onClose={onClose} testId="snooze-sheet" className="rounded-t-xl border-x-0 pb-[env(safe-area-inset-bottom)] shadow-lg">
      <p className="truncate px-3 text-sm font-medium">{subject || t("noSubject")}</p>
      <SnoozePicker onPick={onPick} />
    </Sheet>
  );
}

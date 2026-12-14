"use client";

import { useTranslations } from "@/lib/i18n";

/** What to do with the mail already in an account when it is added. */
export type ExistingMail = "new" | "days" | "all";

/**
 * Existing mail: only new mail, the inbox's last N days, or the whole account
 * (Gmail's All Mail, or every folder of another IMAP server). The whole
 * account is never preselected: it takes days and room, so it is only offered
 * here and chosen and started on the account card after its estimate.
 */
export function ExistingMailChoice({
  idPrefix,
  value,
  onChange,
  days,
  onDays,
}: {
  idPrefix: string;
  value: ExistingMail;
  onChange: (v: ExistingMail) => void;
  days: string;
  onDays: (d: string) => void;
}) {
  const t = useTranslations("settings.accounts.import");
  const to = useTranslations("settings.otherAccounts");
  const radio = (v: ExistingMail, label: React.ReactNode) => (
    <label className="flex flex-wrap items-center gap-2 py-1 text-sm">
      <input type="radio" name={`${idPrefix}-existing`} value={v} checked={value === v} onChange={() => onChange(v)} />
      {label}
    </label>
  );
  return (
    <fieldset className="space-y-0.5 py-1" data-testid="existing-mail">
      <legend className="text-sm">{t("existing")}</legend>
      {radio("new", t("existingNew"))}
      {radio(
        "days",
        <>
          {t("existingDays")}
          <input
            aria-label={to("backfillDays")}
            inputMode="numeric"
            value={days}
            onFocus={() => onChange("days")}
            onChange={(e) => {
              onDays(e.target.value.replace(/\D/g, ""));
              onChange("days");
            }}
            className="w-14 rounded-md border border-border bg-background px-2 py-0.5 text-sm"
          />
          {t("existingDaysUnit")}
        </>,
      )}
      {radio("all", t("existingAll"))}
      {value === "all" && <p className="pl-6 text-xs text-muted-foreground">{t("existingAllHint")}</p>}
    </fieldset>
  );
}

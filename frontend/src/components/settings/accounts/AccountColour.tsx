"use client";

import { Ban, Check } from "lucide-react";
import { toast } from "sonner";
import { useDisplayPreferences, useUpdateDisplayPreferences } from "@/hooks/useDisplayPreferences";
import { useFetchAccounts, useSetAccountColour } from "@/hooks/useFetchAccounts";
import { accountColours } from "@/hooks/useMailSources";
import { useServerCapability } from "@/hooks/usePgp";
import { ACCOUNT_COLOURS, ACCOUNT_DOT_CLASS, colourSetting, type AccountColour, type AccountColourSetting } from "@/lib/accountColours";
import { errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";

/**
 * An account's dot colour in the inbox (issue #85): automatic (showing the
 * colour it gets now), one of the named colours, or no dot. Radio buttons, so
 * arrow keys are not needed: each swatch is its own button with its name.
 */
export function AccountColourPicker({
  value,
  auto,
  onChange,
  disabled,
  labelledBy,
}: {
  value: AccountColourSetting;
  /** The colour "automatic" gives the account now (null: none left, or unknown yet). */
  auto: AccountColour | null;
  onChange: (value: AccountColourSetting) => void;
  disabled?: boolean;
  labelledBy: string;
}) {
  const t = useTranslations("settings.accounts");
  const tcol = useTranslations("calendar.colors");
  const swatch = "flex size-6 items-center justify-center rounded-full border transition-colors disabled:opacity-50";
  const ring = (on: boolean) => (on ? "border-foreground ring-2 ring-primary ring-offset-1 ring-offset-background" : "border-transparent");
  return (
    <div role="radiogroup" aria-labelledby={labelledBy} className="flex flex-wrap items-center gap-1.5" data-testid="account-colour">
      <button
        type="button"
        role="radio"
        aria-checked={value === "auto"}
        disabled={disabled}
        onClick={() => onChange("auto")}
        title={t("colourAutoHint")}
        className={cn(
          "flex h-6 items-center gap-1.5 rounded-full border px-2 text-xs transition-colors hover:bg-accent disabled:opacity-50",
          value === "auto" ? "border-primary bg-accent font-medium" : "border-border",
        )}
      >
        {auto && <span aria-hidden className={cn("size-2.5 rounded-full", ACCOUNT_DOT_CLASS[auto])} />}
        {t("colourAuto")}
      </button>
      {ACCOUNT_COLOURS.map((c) => (
        <button
          key={c}
          type="button"
          role="radio"
          aria-checked={value === c}
          aria-label={tcol(c)}
          title={tcol(c)}
          disabled={disabled}
          onClick={() => onChange(c)}
          className={cn(swatch, ring(value === c))}
        >
          <span aria-hidden className={cn("flex size-4 items-center justify-center rounded-full", ACCOUNT_DOT_CLASS[c])}>
            {value === c && <Check className="size-3 text-white" />}
          </span>
        </button>
      ))}
      <button
        type="button"
        role="radio"
        aria-checked={value === "none"}
        aria-label={t("colourNone")}
        title={t("colourNone")}
        disabled={disabled}
        onClick={() => onChange("none")}
        className={cn(swatch, ring(value === "none"), "text-muted-foreground hover:text-foreground")}
      >
        <Ban aria-hidden className="size-4" />
      </button>
    </div>
  );
}

/**
 * What "automatic" gives an account (by id) or the mailbox (null), with the
 * others' colours as they are: shown on the Automatic chip also while
 * another colour is picked.
 */
function useAutoColour() {
  const { data: prefs } = useDisplayPreferences();
  const enabled = useServerCapability("fetch_accounts", false);
  const demo = useServerCapability("demo", false);
  const { data } = useFetchAccounts({ poll: false, enabled: enabled || demo });
  const accounts = data?.accounts ?? [];
  const autoOf = (id: number | null): AccountColour | null => {
    const list = accounts.map((a) => (a.id === id ? { ...a, colour: "auto" } : a));
    const colours = accountColours(list, id === null ? "auto" : prefs?.mailbox_colour);
    return id === null ? colours.mailbox : colours.of(id);
  };
  return { autoOf, prefs, accounts };
}

/** A connected account's colour row (its card, under Receive). */
export function AccountColourRow({ id, colour }: { id: number; colour: string | undefined }) {
  const t = useTranslations("settings.accounts");
  const set = useSetAccountColour();
  const { autoOf } = useAutoColour();
  const labelId = `account-colour-${id}`;
  return (
    <div className="space-y-1 py-2">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span id={labelId} className="text-sm">
          {t("colour")}
        </span>
        <AccountColourPicker
          labelledBy={labelId}
          value={colourSetting(colour)}
          auto={autoOf(id)}
          disabled={set.isPending}
          onChange={(c) => set.mutate({ id, colour: c }, { onError: (e) => toast.error(errorMessage(e)) })}
        />
      </div>
      <p className="text-xs text-muted-foreground">{t("colourHint")}</p>
    </div>
  );
}

/** The mailbox's own mail's colour row (the mailbox card), shown once there is a connected account. */
export function MailboxColourRow() {
  const t = useTranslations("settings.accounts");
  const update = useUpdateDisplayPreferences();
  const { autoOf, prefs, accounts } = useAutoColour();
  if (!prefs || !accounts.some((a) => !a.own_mailbox)) return null;
  const value = colourSetting(prefs.mailbox_colour);
  return (
    <div className="space-y-1 px-4 py-3" data-testid="mailbox-colour">
      <div className="flex flex-wrap items-center justify-between gap-2">
        <span id="mailbox-colour" className="text-sm font-medium">
          {t("colour")}
        </span>
        <AccountColourPicker
          labelledBy="mailbox-colour"
          value={value}
          auto={autoOf(null)}
          disabled={update.isPending}
          onChange={(c) => update.mutate({ mailbox_colour: c }, { onError: (e) => toast.error(errorMessage(e)) })}
        />
      </div>
      <p className="text-xs text-muted-foreground">{t("mailboxColourHint")}</p>
    </div>
  );
}

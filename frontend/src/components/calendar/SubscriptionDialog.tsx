"use client";

import { useRef, useState, type FormEvent } from "react";
import { Loader2 } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/Dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { EVENT_COLORS, REMINDER_OPTIONS } from "./calendarUtils";
import {
  DEFAULT_REFRESH_MINUTES,
  REFRESH_CHOICES,
  useAddSubscription,
  useCalendarSubscriptions,
  useSubscriptionDialog,
  useUpdateSubscription,
  type CalendarSubscription,
} from "@/hooks/useCalendarSubscriptions";
import { ApiRequestError, errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { subscriptionError } from "@/components/settings/accounts/CalendarSubscriptions";

const selectClass =
  "h-9 w-full rounded-md border border-input bg-background px-3 text-base text-foreground shadow-xs outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 dark:bg-input/30 md:text-sm";

function reminderLabel(minutes: number, tt: ReturnType<typeof useTranslations<"time">>): string {
  if (minutes % 1440 === 0) return tt("days", { count: minutes / 1440 });
  if (minutes % 60 === 0) return tt("hours", { count: minutes / 60 });
  return tt("minutes", { count: minutes });
}

/**
 * Add or edit a calendar subscription (an .ics / webcal:// URL): opened from
 * the Accounts page or a webcal: link (see `useSubscriptionDialog`). Mounted
 * once on the mail page.
 */
export function SubscriptionDialog() {
  const { open, editId, url: initialUrl, close } = useSubscriptionDialog();
  const { data } = useCalendarSubscriptions();
  const editing = editId != null ? data?.subscriptions.find((s) => s.id === editId) : undefined;
  if (!open || (editId != null && !editing)) return null;
  // Remounted per subscription, so the form starts from its values.
  return <SubscriptionForm key={editId ?? `new:${initialUrl}`} editing={editing} initialUrl={initialUrl} choices={data?.refresh_choices} onClose={close} />;
}

function SubscriptionForm({
  editing,
  initialUrl,
  choices,
  onClose,
}: {
  editing?: CalendarSubscription;
  initialUrl: string;
  choices?: number[];
  onClose: () => void;
}) {
  const t = useTranslations("calendar.subscriptions");
  const tcal = useTranslations("calendar");
  const tc = useTranslations("common");
  const tt = useTranslations("time");
  const tf = useTranslations("calendar.form");
  const add = useAddSubscription();
  const update = useUpdateSubscription();
  const [url, setUrl] = useState(initialUrl);
  const [name, setName] = useState(editing?.name ?? "");
  const [color, setColor] = useState(editing?.color ?? "blue");
  const [refresh, setRefresh] = useState(editing?.refresh_minutes ?? DEFAULT_REFRESH_MINUTES);
  const [reminder, setReminder] = useState<number | null>(editing?.reminder_minutes ?? null);
  const [error, setError] = useState<string | null>(null);
  const urlRef = useRef<HTMLInputElement>(null);
  const busy = add.isPending || update.isPending;
  const refreshChoices = choices?.length ? choices : REFRESH_CHOICES;

  const describe = (err: unknown) => {
    if (err instanceof ApiRequestError && err.code === "CALENDAR_SUBSCRIPTION_URL") {
      return t("notUpdated", { reason: subscriptionError(t, err.detail ?? null, null) });
    }
    return errorMessage(err);
  };

  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!editing && !url.trim()) {
      urlRef.current?.focus();
      return;
    }
    const body = {
      ...(url.trim() ? { url: url.trim() } : {}),
      name: name.trim(),
      color,
      refresh_minutes: refresh,
      reminder_minutes: reminder,
    };
    const done = {
      onSuccess: () => {
        toast.success(editing ? t("saved") : t("subscribed"));
        onClose();
      },
      onError: (err: unknown) => setError(describe(err)),
    };
    if (editing) update.mutate({ id: editing.id, ...body }, done);
    else add.mutate(body, done);
  };

  return (
    <Dialog
      title={editing ? t("dialogEdit") : t("dialogAdd")}
      description={t("lagHint")}
      onClose={onClose}
      testId="subscription-dialog"
      initialFocus={urlRef}
      footer={
        <>
          <Button type="button" variant="outline" onClick={onClose}>
            {tc("cancel")}
          </Button>
          <Button type="submit" form="subscription-form" disabled={busy}>
            {busy && <Loader2 className="size-4 animate-spin" />}
            {editing ? tc("save") : t("subscribe")}
          </Button>
        </>
      }
    >
      {error && (
        <div role="alert" className="mb-4 rounded-md bg-destructive/10 px-4 py-3 text-sm text-destructive">
          {error}
        </div>
      )}

      <form id="subscription-form" onSubmit={submit} className="space-y-4">
        <div className="space-y-1.5">
          <Label htmlFor="subscription-url">{t("url")}</Label>
          <Input
            id="subscription-url"
            ref={urlRef}
            type="url"
            inputMode="url"
            autoComplete="off"
            spellCheck={false}
            placeholder={t("urlPlaceholder")}
            value={url}
            onChange={(e) => {
              setUrl(e.target.value);
              setError(null);
            }}
            required={!editing}
          />
          <p className="text-xs text-muted-foreground">{editing ? t("urlEditHint", { host: editing.host }) : t("urlHint")}</p>
        </div>

        <div className="space-y-1.5">
          <Label htmlFor="subscription-name">{t("name")}</Label>
          <Input
            id="subscription-name"
            maxLength={200}
            placeholder={t("namePlaceholder")}
            value={name}
            onChange={(e) => setName(e.target.value)}
          />
        </div>

        <div className="space-y-1.5">
          <span className="text-sm font-medium" id="subscription-color-label">
            {t("color")}
          </span>
          <div className="flex gap-1.5" role="group" aria-labelledby="subscription-color-label">
            {EVENT_COLORS.map((c) => (
              <button
                key={c.value}
                type="button"
                onClick={() => setColor(c.value)}
                className={cn(
                  "size-6 rounded-full transition-all",
                  c.dot,
                  color === c.value ? "ring-2 ring-foreground ring-offset-2 ring-offset-background" : "opacity-50 hover:opacity-100",
                )}
                title={tcal(`colors.${c.value}`)}
                aria-label={tcal(`colors.${c.value}`)}
                aria-pressed={color === c.value}
              />
            ))}
          </div>
        </div>

        <div className="grid gap-4 sm:grid-cols-2">
          <div className="space-y-1.5">
            <Label htmlFor="subscription-refresh">{t("refresh")}</Label>
            <select id="subscription-refresh" className={selectClass} value={refresh} onChange={(e) => setRefresh(Number(e.target.value))}>
              {refreshChoices.map((m) => (
                <option key={m} value={m}>
                  {t("refreshEvery", { minutes: String(m) })}
                </option>
              ))}
            </select>
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="subscription-reminder">{t("reminders")}</Label>
            <select
              id="subscription-reminder"
              className={selectClass}
              value={reminder ?? ""}
              onChange={(e) => setReminder(e.target.value === "" ? null : Number(e.target.value))}
            >
              {REMINDER_OPTIONS.map((m) => (
                <option key={m ?? "none"} value={m ?? ""}>
                  {m === null ? tc("none") : tf("reminderBefore", { duration: reminderLabel(m, tt) })}
                </option>
              ))}
            </select>
          </div>
        </div>
        <p className="text-xs text-muted-foreground">{t("remindersHint")}</p>
      </form>
    </Dialog>
  );
}

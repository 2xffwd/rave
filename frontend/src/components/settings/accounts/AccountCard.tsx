"use client";

import { useState, type ComponentType, type ReactNode } from "react";
import { CalendarDays, CalendarPlus, Check, Contact, Download, KeyRound, ListTodo, Loader2, Lock, Mail, Pencil, RefreshCw, Send, Trash2, X } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Switch } from "@/components/ui/switch";
import { DemoLocked, LOCKED_CLASS, useDemo } from "@/components/shared/DemoLocked";
import { useCalDavAccounts, useCalDavDialog, type CalDavAccount } from "@/hooks/useCalDavAccounts";
import {
  useAutoconfig,
  useDeleteFetchAccount,
  useFetchAccounts,
  useFetchNow,
  useSaveFetchAccount,
  useSetSend,
  needsTrash,
  type FetchAccount,
  type FetchAccountInput,
  type MoveBlocked,
  type RemoveOptions,
  type SendResult,
} from "@/hooks/useFetchAccounts";
import {
  calendarOn,
  useConnectGoogle,
  useDisconnectGoogle,
  useDismissGoogleContactsSummary,
  useGoogleContactsSwitch,
  useGoogleTaskList,
  useGoogleTasksSwitch,
  useSelectGoogleCalendar,
  useSyncGoogle,
} from "@/hooks/useGoogleCalendars";
import { DetachChoice } from "@/components/tasks/DetachChoice";
import { useOAuthStart } from "@/hooks/useFetchAccounts";
import { useGraphCalendars, useRefreshGraph, useRemoveGraph, useUpdateGraphCalendar, type GraphAccount } from "@/hooks/useGraphCalendars";
import { caldavError } from "./CalDavAccountCard";
import { errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { formatNumber } from "@/lib/i18n/format";
import { cn } from "@/lib/utils";
import { EVENT_COLORS, getEventColorClasses } from "@/components/calendar/calendarUtils";
import { ApiRequestError } from "@/lib/apiErrors";
import type { Identity } from "@/types/identity";
import { SendThroughForm } from "../SendThrough";
import { CheckRow, fieldLabelClass, inputClass, StatusBadge } from "../SettingsUi";
import { formatAgo } from "../format";
import { CleanupPanel, SUGGESTED_DAYS } from "./CleanupPanel";
import { DeliverFolderPicker } from "./DeliverFolder";
import { TrashFolderPicker } from "./TrashFolder";
import { AccountColourRow } from "./AccountColour";
import { SignInForm } from "./SignInForm";
import { AddMailPanel } from "./AddMailPanel";
import { ImportPanel, importPercent } from "./ImportPanel";
import { GoogleDriveImport } from "./GoogleDriveImport";
import { ProviderIcon } from "./ProviderIcon";
import { AddressSummary } from "./AddressSummary";
import { CardShell, ServiceChip } from "./CardShell";
import { accountInput, nameTaken, routedThrough, routesThrough, sendsThrough, smtpServerName, type AccountsContext, type ConnectedAccount } from "./model";
import { confirmDialog } from "@/components/shared/ConfirmDialog";

/** The note on why deletions are not passed on at the source. */
function mirrorBlockedKey(blocked: MoveBlocked) {
  return blocked === "no_move" ? "mirrorBlockedNoMove" : blocked === "trash_missing" ? "mirrorBlockedTrashMissing" : "mirrorBlockedNoTrash";
}

/**
 * The trash folder at the source can be picked: one is picked already, or
 * a run found none (the server marks none). Hidden otherwise: a server that
 * marks one uses it.
 */
function showTrashPicker(mail: FetchAccount) {
  return !!mail.trash_folder || needsTrash(mail.mirror_blocked);
}

/** One service of an account: icon, name, what it does, its switch; settings below when on. */
function ServiceRow({
  icon: Icon,
  title,
  description,
  control,
  children,
  testId,
}: {
  icon: ComponentType<{ className?: string }>;
  title: string;
  description?: ReactNode;
  control?: ReactNode;
  children?: ReactNode;
  testId?: string;
}) {
  return (
    <div className="space-y-3 p-4" data-testid={testId}>
      <div className="flex items-start gap-3">
        <Icon className="mt-0.5 size-4 shrink-0 text-muted-foreground" />
        <div className="min-w-0 flex-1">
          <div className="text-sm font-medium">{title}</div>
          {description && <div className="mt-0.5 text-xs text-muted-foreground">{description}</div>}
        </div>
        {control && <div className="shrink-0">{control}</div>}
      </div>
      {children && <div className="space-y-3 pl-7">{children}</div>}
    </div>
  );
}

/** The calendar & contacts account of the same user, by its sign-in name (an address, mostly). */
function davAccountOf(account: ConnectedAccount, dav: CalDavAccount[]): CalDavAccount | undefined {
  const names = new Set([account.email, account.mail?.username ?? ""].map((n) => n.trim().toLowerCase()).filter(Boolean));
  return dav.find((d) => names.has(d.username.trim().toLowerCase()));
}

/**
 * Calendars, address books and task lists of an account without its own sync
 * (IMAP; Outlook's contacts) come from a calendar & contacts account
 * (CalDAV/CardDAV): the one already added for the same user, else a button
 * that adds one (locked in the demo, which cannot connect to other servers).
 */
function DavService({ account, kind }: { account: ConnectedAccount; kind: "calendar" | "contacts" }) {
  const t = useTranslations("settings.accounts");
  const demo = useDemo();
  const caldav = useCalDavAccounts();
  const openCalDav = useCalDavDialog((d) => d.openNew);
  const available = !!caldav.data?.available;
  const linked = available ? davAccountOf(account, caldav.data!.accounts) : undefined;
  const icon = kind === "calendar" ? CalendarDays : Contact;
  const title = t(kind === "calendar" ? "calendar" : "contacts");
  const testId = `service-dav-${kind}`;
  if (linked) {
    return (
      <ServiceRow
        icon={icon}
        title={title}
        testId={testId}
        description={t("davLinked", { name: linked.name })}
        control={<StatusBadge tone="ok">{t("davConnected")}</StatusBadge>}
      />
    );
  }
  const outlook = kind === "contacts" && account.provider === "microsoft" ? `${t("contactsOutlook")} ` : "";
  const how = !available && !demo ? t("davNotConfigured") : t(kind === "calendar" ? "davCalendar" : "davContacts");
  return (
    <ServiceRow icon={icon} title={title} testId={testId} description={outlook + how}>
      {available ? (
        <Button variant="outline" size="sm" onClick={openCalDav}>
          <CalendarPlus className="size-4" />
          {t("addCalDav")}
        </Button>
      ) : (
        demo && (
          <DemoLocked reason="lockedServers" align="start">
            {(locked) => (
              <Button variant="outline" size="sm" className={LOCKED_CLASS} {...locked}>
                <CalendarPlus className="size-4" />
                {t("addCalDav")}
              </Button>
            )}
          </DemoLocked>
        )
      )}
    </ServiceRow>
  );
}

/** Contacts: Google Contacts on a Google account, else from a calendar & contacts account. */
function ContactsService({ account, ctx }: { account: ConnectedAccount; ctx: AccountsContext }) {
  const t = useTranslations("settings.accounts");
  if (account.provider !== "google") return <DavService account={account} kind="contacts" />;
  if (!ctx.googleConfigured) return <ServiceRow icon={Contact} title={t("contacts")} description={t("contactsNotConfigured")} />;
  // Contacts ride on the Google connection the calendar switch makes.
  if (!account.calendar) return <ServiceRow icon={Contact} title={t("contacts")} description={t("contactsNeedsCalendar")} />;
  return <GoogleContactsService account={account} ctx={ctx} />;
}

/** The fetch status at the top of an open card: last fetch, today's count, mail left at the source (errors are in the summary). */
function MailStatus({ mail }: { mail: FetchAccount }) {
  const t = useTranslations("settings.otherAccounts");
  const ti = useTranslations("settings.accounts.import");
  const fetchNow = useFetchNow();
  // A one-off check of what Rave already fetches on its own (IDLE, at least every 5 minutes).
  const check = () =>
    fetchNow.mutate(mail.id, {
      onSuccess: (r) => toast.success(t("fetchedNow", { count: r.fetched })),
      onError: (e) => toast.error(errorMessage(e)),
    });
  return (
    <>
      <p className="text-xs text-muted-foreground" data-testid="account-status">
        {mail.last_ok_at ? t("lastFetch", { ago: formatAgo(mail.last_ok_at).toLocaleLowerCase() }) : t("neverFetched")}
        {" · "}
        {t("fetchedToday", { count: mail.fetched_today })}
        {mail.backfill_pending && ` · ${t("backfillPending")}`}
        {mail.import?.state === "running" && ` · ${ti("cardImporting", { percent: importPercent(mail.import) })}`}
        {mail.enabled && (
          <>
            {" · "}
            <button
              type="button"
              onClick={check}
              disabled={fetchNow.isPending}
              className="inline-flex items-center gap-1 underline underline-offset-2 hover:text-foreground disabled:opacity-60"
            >
              {fetchNow.isPending && <Loader2 className="size-3 animate-spin" />}
              {t("checkNow")}
            </button>
          </>
        )}
      </p>
      {mail.not_delivered > 0 && (
        <p className="text-xs text-amber-700 dark:text-amber-400">
          {t("notDelivered", { count: mail.not_delivered, reason: mail.last_not_delivered ?? "" })}
        </p>
      )}
    </>
  );
}

/**
 * Fetch the account's mail of the last N days once more, skipping what this
 * mailbox already has (by Message-ID): for an account connected later than the
 * old fetching stopped, or after a pause.
 */
function BackfillRow({ mail }: { mail: FetchAccount }) {
  const t = useTranslations("settings.accounts");
  const to = useTranslations("settings.otherAccounts");
  const save = useSaveFetchAccount();
  const fetchNow = useFetchNow();
  const [daysText, setDaysText] = useState("2");
  const days = Math.max(1, Math.min(365, parseInt(daysText, 10) || 2));
  const busy = save.isPending || fetchNow.isPending || mail.backfill_pending;
  const run = () =>
    save.mutate(
      { id: mail.id, input: accountInput(mail, { backfill_days: days }) },
      {
        onSuccess: () =>
          fetchNow.mutate(mail.id, {
            onSuccess: (r) => toast.success(to("fetchedNow", { count: r.fetched })),
            onError: (e) => toast.error(errorMessage(e)),
          }),
        onError: (e) => toast.error(errorMessage(e)),
      },
    );
  return (
    <div className="flex flex-wrap items-center gap-2 text-sm">
      <span>{t("backfillLabel")}</span>
      <input
        aria-label={to("backfillDays")}
        inputMode="numeric"
        value={daysText}
        onChange={(e) => setDaysText(e.target.value.replace(/\D/g, ""))}
        className="w-14 rounded-md border border-border bg-background px-2 py-1 text-sm"
      />
      <span>{to("days")}</span>
      <Button type="button" size="sm" variant="outline" onClick={run} disabled={busy}>
        {busy ? <Loader2 className="size-4 animate-spin" /> : <Download className="size-4" />}
        {t("backfillRun")}
      </Button>
    </div>
  );
}

/**
 * Mail that was at the source before Rave fetched from it: the inbox's last N
 * days (skipping what is here already) or the whole account (the import:
 * Gmail's All Mail, or every folder of another IMAP server). One choice and
 * one button instead of three.
 */
function OlderMail({ mail }: { mail: FetchAccount }) {
  const t = useTranslations("settings.accounts");
  // An import chosen when the account was added, running or finished: show it.
  const [mode, setMode] = useState<"days" | "all">(mail.import != null ? "all" : "days");
  return (
    <div className="space-y-2 rounded-md border border-border bg-background p-3" data-testid="older-mail">
      <div className="text-sm font-medium">{t("olderMail")}</div>
      <p className="text-xs text-muted-foreground">{t("olderMailHint")}</p>
      <div role="radiogroup" aria-label={t("olderMail")} className="flex flex-wrap gap-x-4 gap-y-1 text-sm">
        <label className="flex items-center gap-2">
          <input type="radio" name={`older-${mail.id}`} checked={mode === "days"} onChange={() => setMode("days")} />
          {t("olderMailDays")}
        </label>
        <label className="flex items-center gap-2">
          <input type="radio" name={`older-${mail.id}`} checked={mode === "all"} onChange={() => setMode("all")} />
          {t("olderMailAll")}
        </label>
      </div>
      {mode === "days" ? <BackfillRow mail={mail} /> : <ImportPanel mail={mail} embedded />}
    </div>
  );
}

/** Receiving: what is fetched, where it goes, cleanup at the source. */
function ReceiveSettings({ mail, ctx }: { mail: FetchAccount; ctx: AccountsContext }) {
  const t = useTranslations("settings.accounts");
  const to = useTranslations("settings.otherAccounts");
  const save = useSaveFetchAccount();
  const [cleanupDays, setCleanupDays] = useState(String(mail.cleanup_days ?? SUGGESTED_DAYS));
  const mirror = mail.mirror_deletes ?? "off";
  const sieveDecides = ctx.lmtp && mail.apply_filters;

  const patch = (p: Partial<FetchAccountInput>) =>
    save.mutate({ id: mail.id, input: accountInput(mail, p) }, { onError: (e) => toast.error(errorMessage(e)) });
  const days = Math.max(1, Math.min(3650, parseInt(cleanupDays, 10) || SUGGESTED_DAYS));

  return (
    <>
      <div className="divide-y divide-border rounded-md border border-border bg-background px-3">
        <CheckRow checked={mail.fetch_spam} disabled={save.isPending} onChange={() => patch({ fetch_spam: !mail.fetch_spam })}>
          {to("fetchSpam")}
        </CheckRow>
        <CheckRow checked={ctx.lmtp && mail.apply_filters} disabled={!ctx.lmtp || save.isPending} onChange={() => patch({ apply_filters: !mail.apply_filters })}>
          {to("applyFilters")}
        </CheckRow>
        <div className="flex flex-wrap items-center justify-between gap-2 py-2">
          <label htmlFor={`deliver-${mail.id}`} className="text-sm">
            {t("deliverTo")}
          </label>
          <DeliverFolderPicker
            id={`deliver-${mail.id}`}
            value={mail.deliver_folder ?? null}
            disabled={save.isPending}
            onChange={(folder) => patch({ deliver_folder: folder })}
          />
        </div>
        <AccountColourRow id={mail.id} colour={mail.colour} />
        <div className="flex flex-wrap items-center gap-2 py-1">
          <div className="min-w-0 flex-1">
            <CheckRow
              checked={mail.cleanup_days != null}
              disabled={save.isPending}
              onChange={() => patch({ cleanup_days: mail.cleanup_days != null ? null : days })}
            >
              {to("cleanup")}
            </CheckRow>
          </div>
          {mail.cleanup_days != null && (
            <label className="flex items-center gap-2 text-sm">
              {to("keepFor")}
              <input
                aria-label={to("keepDays")}
                inputMode="numeric"
                value={cleanupDays}
                onChange={(e) => setCleanupDays(e.target.value.replace(/\D/g, ""))}
                onBlur={() => days !== mail.cleanup_days && patch({ cleanup_days: days })}
                className="w-16 rounded-md border border-border bg-background px-2 py-1 text-sm"
              />
              {to("days")}
            </label>
          )}
        </div>
        <div className="py-1" data-testid="mirror-deletes">
          <CheckRow
            checked={mirror !== "off"}
            disabled={save.isPending}
            onChange={() => patch({ mirror_deletes: mirror !== "off" ? "off" : "deleted" })}
          >
            {to("mirror")}
          </CheckRow>
          {mirror !== "off" && (
            <div className="pl-6">
              <CheckRow
                checked={mirror === "trash"}
                disabled={save.isPending}
                onChange={() => patch({ mirror_deletes: mirror === "trash" ? "deleted" : "trash" })}
              >
                {to("mirrorTrash")}
              </CheckRow>
            </div>
          )}
        </div>
      </div>
      <p className="text-xs text-muted-foreground" data-testid="delivery-hint">
        {sieveDecides
          ? t("deliverySieve")
          : mail.deliver_folder
            ? t("deliveryFolder")
            : ctx.lmtp
              ? to("deliveryLmtp")
              : to("deliveryAppend")}
        {mail.cleanup_days != null && ` ${to("cleanupExplained")}`}
        {mirror !== "off" && ` ${to("mirrorExplained")}`}
        {mirror === "trash" && ` ${to("mirrorTrashExplained")}`}
        {mirror !== "off" && ` ${to("mirrorTrashBefore")}`}
      </p>
      {mirror !== "off" && mail.mirror_blocked && (
        <p className="text-xs text-amber-700 dark:text-amber-400" data-testid="mirror-blocked" role="status">
          {to(mirrorBlockedKey(mail.mirror_blocked))}
        </p>
      )}
      {showTrashPicker(mail) && <TrashFolderPicker account={mail} />}
      <OlderMail mail={mail} />
      {(mail.cleanup_days != null || mirror !== "off") && <CleanupPanel account={mail} />}
      {mail.cleanup_days != null && mail.last_cleanup_at != null && (
        <p className="text-xs text-muted-foreground">
          {to("lastCleanup", { ago: formatAgo(mail.last_cleanup_at).toLocaleLowerCase(), count: formatNumber(mail.last_cleanup_moved ?? 0) })}
        </p>
      )}
    </>
  );
}

/** Mail for a calendar-only account: off until its choices are made. */
function AddMailRow({ account, ctx }: { account: ConnectedAccount; ctx: AccountsContext }) {
  const t = useTranslations("settings.accounts");
  const [open, setOpen] = useState(false);
  return (
    <ServiceRow
      icon={Mail}
      title={t("mail")}
      description={t("mailAddHint")}
      testId="service-mail"
      control={<Switch aria-label={t("receive")} checked={open} onChange={() => setOpen(!open)} />}
    >
      {open && <AddMailPanel account={account} ctx={ctx} onCancel={() => setOpen(false)} />}
    </ServiceRow>
  );
}

/** The addresses that lose their route, and what that means here. */
function UnroutedList({ identities, smtpDefault, intro }: { identities: Identity[]; smtpDefault: boolean; intro: string }) {
  const t = useTranslations("settings.accounts");
  return (
    <div className="space-y-1">
      <p className="text-sm">{intro}</p>
      <ul className="list-inside list-disc text-sm" data-testid="affected-addresses">
        {identities.map((i) => (
          <li key={i.id}>{i.email}</li>
        ))}
      </ul>
      <p className={smtpDefault ? "text-xs text-muted-foreground" : "text-xs text-destructive"}>
        {smtpDefault ? t("sendOffDefault") : t("sendOffNoDefault")}
      </p>
    </div>
  );
}

/** Mail: receive and send, and the account's addresses. */
function MailService({ account, ctx }: { account: ConnectedAccount; ctx: AccountsContext }) {
  const t = useTranslations("settings.accounts");
  const td = useTranslations("demo");
  const demo = useDemo();
  const tc = useTranslations("common");
  const mail = account.mail;
  const save = useSaveFetchAccount();
  const setSend = useSetSend();
  const autoconfig = useAutoconfig();
  const [confirmOff, setConfirmOff] = useState(false);
  const routed = routedThrough(account, ctx.identities);
  const sending = routed.length > 0;

  if (!ctx.fetchEnabled) {
    // The demo's example accounts: their mail is in the demo already, nothing is fetched.
    return (
      <ServiceRow icon={Mail} title={t("mail")} description={demo ? td("accountMail") : t("mailUnavailable")}>
        {demo && mail && (
          <div className="rounded-md border border-border bg-background px-3">
            <AccountColourRow id={mail.id} colour={mail.colour} />
          </div>
        )}
      </ServiceRow>
    );
  }

  if (!mail) {
    // A calendar-only Google account: the toggle opens the choices for mail
    // (spam, existing mail, Google sign-in or an app password).
    return <AddMailRow account={account} ctx={ctx} />;
  }

  const toggleReceive = (on: boolean) =>
    save.mutate(
      { id: mail.id, input: accountInput(mail, { enabled: on }) },
      {
        onSuccess: () => toast.success(on ? t("receiveOn") : t("receiveOff")),
        onError: (e) => toast.error(errorMessage(e)),
      },
    );

  const sendResult = (on: boolean) => (r: SendResult) => {
    if (on) {
      const updated = r.updated ?? [account.email];
      if (updated.length > 0) toast.success(t("sendOn", { email: updated.join(", ") }));
      else toast.success(t("sendNothingChanged"));
      for (const s of r.skipped ?? []) toast(t("sendSkipped", { email: s.email, via: smtpServerName(s.via) }));
    } else {
      toast.success(t("sendOff"));
      const unrouted = r.unrouted ?? [];
      if (!ctx.smtpDefault && unrouted.length > 0) toast.error(t("unroutedWarning", { emails: unrouted.join(", ") }));
    }
  };

  const toggleSend = (on: boolean) => {
    if (!on) {
      // Turning off removes every route through the account: say which first.
      setConfirmOff(true);
      return;
    }
    const go = (server?: { host: string; port: number; security: string }) =>
      setSend.mutate({ id: mail.id, enabled: true, ...server }, { onSuccess: sendResult(true), onError: (e) => toast.error(errorMessage(e)) });
    // The outgoing server from the lookup is only a suggestion; the server
    // keeps the login to the account's own.
    if (mail.auth === "password" && mail.username.includes("@")) {
      autoconfig.mutate(mail.username, {
        onSuccess: (r) => go(r.smtp ? { host: r.smtp.host, port: r.smtp.port, security: r.smtp.security } : undefined),
        onError: () => go(),
      });
    } else {
      go();
    }
  };

  const turnOff = () =>
    setSend.mutate(
      { id: mail.id, enabled: false },
      {
        onSuccess: (r) => {
          setConfirmOff(false);
          sendResult(false)(r);
        },
        onError: (e) => toast.error(errorMessage(e)),
      },
    );

  return (
    <>
      <ServiceRow
        icon={Mail}
        title={t("receive")}
        description={mail.own_mailbox ? t("receiveOwnMailbox") : t("receiveDescription")}
        testId="service-receive"
        control={<Switch aria-label={t("receive")} checked={mail.enabled && !mail.own_mailbox} disabled={save.isPending || !!mail.own_mailbox} onChange={toggleReceive} />}
      >
        {mail.enabled && <ReceiveSettings mail={mail} ctx={ctx} />}
      </ServiceRow>
      <ServiceRow
        icon={Send}
        title={t("send")}
        description={ctx.identitySmtp ? t("sendDescription", { email: account.email }) : t("sendUnavailable")}
        testId="service-send"
        control={
          <Switch
            aria-label={t("send")}
            checked={sending}
            disabled={!ctx.identitySmtp || setSend.isPending || autoconfig.isPending || confirmOff}
            onChange={toggleSend}
          />
        }
      >
        {confirmOff && (
          <div className="space-y-3 rounded-md border border-border bg-background p-3" role="group" aria-label={t("sendOffTitle", { name: account.name })} data-testid="send-off-confirm">
            <p className="text-sm font-medium">{t("sendOffTitle", { name: account.name })}</p>
            <UnroutedList identities={routed} smtpDefault={ctx.smtpDefault} intro={t("sendOffList")} />
            <div className="flex flex-wrap gap-2">
              <Button type="button" size="sm" variant="destructive" onClick={turnOff} disabled={setSend.isPending}>
                {setSend.isPending && <Loader2 className="size-4 animate-spin" />}
                {t("sendOffConfirm")}
              </Button>
              <Button type="button" size="sm" variant="ghost" onClick={() => setConfirmOff(false)}>
                {tc("cancel")}
              </Button>
            </div>
          </div>
        )}
      </ServiceRow>
    </>
  );
}

/** The state of a Microsoft calendar in words. */
function graphStatus(t: ReturnType<typeof useTranslations<"calendar.caldav">>, tm: ReturnType<typeof useTranslations<"calendar.microsoft">>, a: GraphAccount): string {
  if (a.refreshing) return t("refreshing");
  if (a.status === "needs_consent") return tm("needsConsent");
  if (a.status === "pending") return t("pending");
  if (a.status === "error") {
    const code = a.error === "auth" ? "denied" : a.error;
    const reason = t("notSynced", { reason: caldavError(t, code, a.error_detail) });
    return a.last_ok_at ? `${reason}; ${t("lastGood", { time: formatAgo(a.last_ok_at) })}` : reason;
  }
  return a.last_ok_at ? t("synced", { time: formatAgo(a.last_ok_at) }) : t("pending");
}

const colorSelect =
  "h-8 rounded-md border border-input bg-background px-2 text-sm text-foreground outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 dark:bg-input/30";

/**
 * Calendar of a Microsoft account (Outlook.com / Microsoft 365, through
 * Microsoft Graph): turning it on signs in again to allow calendar access;
 * then its calendars with show/hide and colours, the sync state and "Sync now".
 */
function MicrosoftCalendarService({ account, ctx }: { account: ConnectedAccount; ctx: AccountsContext }) {
  const t = useTranslations("settings.accounts");
  const tm = useTranslations("calendar.microsoft");
  const tdav = useTranslations("calendar.caldav");
  const tcal = useTranslations("calendar");
  const tsc = useTranslations("settings.calendars");
  const tc = useTranslations("common");
  const { data } = useGraphCalendars();
  const start = useOAuthStart();
  const remove = useRemoveGraph();
  const refresh = useRefreshGraph();
  const update = useUpdateGraphCalendar();
  const mail = account.mail;
  const source = mail ? data?.accounts.find((a) => a.fetch_account_id === mail.id) : undefined;

  if (!data?.available || !ctx.oauth.includes("microsoft")) {
    return <ServiceRow icon={CalendarDays} title={t("calendar")} description={tm("notConfigured")} />;
  }
  if (!mail || mail.auth !== "microsoft") {
    return <ServiceRow icon={CalendarDays} title={t("calendar")} description={tm("needsMicrosoftSignIn")} />;
  }

  const turnOn = () =>
    start.mutate(
      {
        provider: "microsoft",
        options: {
          name: mail.name,
          fetch_spam: mail.fetch_spam,
          apply_filters: mail.apply_filters,
          cleanup_days: mail.cleanup_days,
          backfill_days: null,
          receive: mail.enabled,
          calendar: true,
          login_hint: account.email,
        },
      },
      { onError: (e) => toast.error(errorMessage(e)) },
    );
  const toggle = (on: boolean) => {
    if (on) turnOn();
    else if (source) {
      void confirmDialog({ message: tm("confirmOff", { email: account.email }), confirmLabel: tc("turnOff"), destructive: true }).then(
        (ok) => ok && remove.mutate(source.id, { onError: (e) => toast.error(errorMessage(e)) }),
      );
    }
  };
  const syncNow = () =>
    source &&
    refresh.mutate(source.id, {
      onError: (e) => toast.error(e instanceof ApiRequestError && e.code === "CALENDAR_MICROSOFT_BUSY" ? tdav("busy") : errorMessage(e)),
    });
  const failing = source?.status === "error" || source?.status === "needs_consent";

  return (
    <ServiceRow
      icon={CalendarDays}
      title={t("calendar")}
      description={source ? t("calendarOn") : tm("calendarOff")}
      testId="service-calendar"
      control={<Switch aria-label={t("calendar")} checked={source != null} disabled={start.isPending || remove.isPending} onChange={toggle} />}
    >
      {source && (
        <>
          <p className={cn("text-xs", failing ? "text-destructive" : "text-muted-foreground")} role="status" data-testid="graph-status">
            {graphStatus(tdav, tm, source)}
          </p>
          {source.status === "needs_consent" && (
            <Button variant="outline" size="sm" onClick={turnOn} disabled={start.isPending}>
              {start.isPending && <Loader2 className="size-4 animate-spin" />}
              {t("signIn")}
            </Button>
          )}
          {source.calendars.length > 0 && (
            <ul className="divide-y divide-border rounded-md border border-border bg-background" data-testid="graph-calendars">
              {source.calendars.map((c) => (
                <li key={c.id} className="flex flex-wrap items-center gap-3 px-3 py-2 text-sm">
                  <label className="flex min-w-0 flex-1 cursor-pointer items-center gap-3">
                    <input
                      type="checkbox"
                      checked={c.visible}
                      aria-label={tdav("showCalendar", { name: c.name })}
                      disabled={update.isPending}
                      onChange={(e) => update.mutate({ account: source.id, calendar: c.id, visible: e.target.checked })}
                    />
                    <span className={cn("size-3 shrink-0 rounded-full", getEventColorClasses(c.color).dot)} aria-hidden />
                    <span className="min-w-0 flex-1 truncate">{c.name}</span>
                  </label>
                  {c.is_primary && <span className="text-[11px] text-muted-foreground">{tsc("primary")}</span>}
                  {!c.can_write && <span className="text-[11px] text-muted-foreground">{tdav("readOnlyCalendar")}</span>}
                  <span className="text-[11px] text-muted-foreground">{tdav("events", { count: c.events })}</span>
                  <select
                    aria-label={tdav("colorOf", { name: c.name })}
                    className={colorSelect}
                    value={c.color}
                    onChange={(e) => update.mutate({ account: source.id, calendar: c.id, color: e.target.value })}
                  >
                    {EVENT_COLORS.map((col) => (
                      <option key={col.value} value={col.value}>
                        {tcal(`colors.${col.value}`)}
                      </option>
                    ))}
                  </select>
                </li>
              ))}
            </ul>
          )}
          {source.status !== "needs_consent" && (
            <Button variant="outline" size="sm" onClick={syncNow} disabled={refresh.isPending || source.refreshing}>
              <RefreshCw className={cn("size-4", (refresh.isPending || source.refreshing) && "animate-spin")} /> {tdav("refreshNow")}
            </Button>
          )}
        </>
      )}
    </ServiceRow>
  );
}

/** Calendar: Google's calendar connection (one sign-in with mail), Outlook's through Microsoft Graph, else a calendar & contacts account. */
function CalendarService({ account, ctx }: { account: ConnectedAccount; ctx: AccountsContext }) {
  const t = useTranslations("settings.accounts");
  const tcal = useTranslations("settings.calendars");
  const tc = useTranslations("common");
  const connect = useConnectGoogle();
  const disconnect = useDisconnectGoogle();
  const select = useSelectGoogleCalendar();
  const sync = useSyncGoogle();
  const cal = account.calendar;

  if (account.provider === "microsoft") {
    return <MicrosoftCalendarService account={account} ctx={ctx} />;
  }
  if (account.provider !== "google") {
    return <DavService account={account} kind="calendar" />;
  }
  if (!ctx.googleConfigured) {
    return <ServiceRow icon={CalendarDays} title={t("calendar")} description={t("calendarNotConfigured")} />;
  }

  const toggle = (on: boolean) => {
    if (on) {
      connect.mutate(account.email, { onError: (e) => toast.error(errorMessage(e)) });
    } else if (cal) {
      void confirmDialog({ message: tcal("confirmDisconnect", { email: cal.email }), confirmLabel: tc("disconnect"), destructive: true }).then(
        (ok) => ok && disconnect.mutate(cal.id, { onError: (e) => toast.error(errorMessage(e)) }),
      );
    }
  };

  return (
    <ServiceRow
      icon={CalendarDays}
      title={t("calendar")}
      description={calendarOn(cal) ? t("calendarOn") : t("calendarOff")}
      testId="service-calendar"
      control={<Switch aria-label={t("calendar")} checked={calendarOn(cal)} disabled={connect.isPending || disconnect.isPending} onChange={toggle} />}
    >
      {calendarOn(cal) &&
        (cal.calendars.length === 0 ? (
          <p className="text-xs text-muted-foreground">{tcal("fetching")}</p>
        ) : (
          <>
            <ul className="divide-y divide-border rounded-md border border-border bg-background">
              {cal.calendars.map((c) => (
                <li key={c.calendar_id}>
                  <label className="flex cursor-pointer items-center gap-3 px-3 py-2 text-sm">
                    <input
                      type="checkbox"
                      checked={c.selected}
                      disabled={select.isPending}
                      onChange={(e) => select.mutate({ account_id: cal.id, calendar_id: c.calendar_id, selected: e.target.checked })}
                    />
                    <span
                      className={cn("size-3 shrink-0 rounded-full", getEventColorClasses(null).bg)}
                      style={c.color ? { backgroundColor: c.color } : undefined}
                    />
                    <span className="min-w-0 flex-1 truncate">{c.summary}</span>
                    {c.primary && <span className="text-[11px] text-muted-foreground">{tcal("primary")}</span>}
                    {(c.access_role === "reader" || c.access_role === "freeBusyReader") && (
                      <span className="text-[11px] text-muted-foreground">{tcal("readOnly")}</span>
                    )}
                  </label>
                </li>
              ))}
            </ul>
            <Button variant="outline" size="sm" onClick={() => sync.mutate()} disabled={sync.isPending}>
              <RefreshCw className={cn("size-4", sync.isPending && "animate-spin")} /> {tcal("updateNow")}
            </Button>
          </>
        ))}
    </ServiceRow>
  );
}

/** A Google Cloud console page Google gave to enable an API (https, console hosts only). */
function safeConsoleUrl(url: string | null | undefined): string | null {
  if (!url) return null;
  try {
    const u = new URL(url);
    const host = u.hostname;
    const ok = u.protocol === "https:" && !u.username && !u.password && !u.port;
    return ok && (host === "console.developers.google.com" || host === "console.cloud.google.com") ? u.href : null;
  } catch {
    return null;
  }
}

/**
 * Tasks: Google Tasks of the account's Google connection, two-way. Needs the
 * Tasks scope at Google, asked for (an added grant) when it is switched on;
 * switching it or a list off asks whether the tasks stay in Rave.
 */
function GoogleTasksService({ account, ctx }: { account: ConnectedAccount; ctx: AccountsContext }) {
  const t = useTranslations("settings.accounts.googleTasks");
  const tdav = useTranslations("calendar.caldav");
  const toggle = useGoogleTasksSwitch();
  const list = useGoogleTaskList();
  const connect = useConnectGoogle();
  const [asking, setAsking] = useState<{ list: number | null; name: string } | null>(null);
  const cal = account.calendar;
  if (account.provider !== "google" || !ctx.googleConfigured || !cal) return null;
  const tasks = cal.tasks;
  const on = !!tasks?.enabled;
  const needsScope = tasks?.status === "needs_scope" || (on && cal.tasks_scope === false);
  const approve = () =>
    connect.mutate({ hint: cal.email, tasks: true }, { onError: (e) => toast.error(errorMessage(e)) });
  const switchOn = () =>
    toggle.mutate(
      { id: cal.id, enabled: true },
      {
        onSuccess: (r) => {
          if (r.needs_scope) approve();
        },
        onError: (e) => toast.error(errorMessage(e)),
      },
    );
  const confirmOff = (keep: boolean) => {
    if (!asking) return;
    const done = { onSettled: () => setAsking(null), onError: (e: Error) => toast.error(errorMessage(e)) };
    if (asking.list === null) toggle.mutate({ id: cal.id, enabled: false, keep }, done);
    else list.mutate({ id: cal.id, list: asking.list, enabled: false, keep }, done);
  };
  let status: ReactNode = null;
  const enableUrl = tasks?.error_code === "api_disabled" ? safeConsoleUrl(tasks.error_detail) : null;
  if (on && needsScope) status = t("needsScope");
  else if (on && tasks.status === "pending") status = tdav("pending");
  else if (on && tasks.status === "error" && enableUrl)
    status = t.rich("apiDisabled", {
      link: (chunks) => (
        <a href={enableUrl} target="_blank" rel="noopener noreferrer" className="underline">
          {chunks}
        </a>
      ),
    });
  else if (on && tasks.status === "error") status = t("error", { reason: tasks.error ?? "" });
  else if (on && tasks.last_ok_at) status = tdav("synced", { time: formatAgo(tasks.last_ok_at) });
  return (
    <ServiceRow
      icon={ListTodo}
      title={t("title")}
      description={on ? t("on") : t("off")}
      testId="service-google-tasks"
      control={
        <Switch
          aria-label={t("title")}
          checked={on}
          disabled={toggle.isPending}
          onChange={(v: boolean) => (v ? switchOn() : setAsking({ list: null, name: cal.email }))}
        />
      }
    >
      {asking && (
        <DetachChoice
          message={asking.list === null ? t("offQuestion", { name: asking.name }) : tdav("tasks.listOffQuestion", { name: asking.name })}
          confirmLabel={tdav("tasks.switchOff")}
          pending={toggle.isPending || list.isPending}
          onConfirm={confirmOff}
          onCancel={() => setAsking(null)}
        />
      )}
      {status && (
        <p className={cn("text-xs", tasks?.status === "error" ? "text-destructive" : "text-muted-foreground")} role="status">
          {status}
        </p>
      )}
      {on && needsScope && (
        <Button variant="outline" size="sm" onClick={approve} disabled={connect.isPending}>
          {connect.isPending && <Loader2 className="size-4 animate-spin" />}
          {t("approve")}
        </Button>
      )}
      {on && tasks.lists.length > 0 && (
        <ul className="divide-y divide-border rounded-md border border-border bg-background" data-testid="google-task-lists">
          {tasks.lists.map((l) => (
            <li key={l.id}>
              <label className={cn("flex cursor-pointer items-center gap-3 px-3 py-2 text-sm", !l.enabled && "text-muted-foreground")}>
                <input
                  type="checkbox"
                  checked={l.enabled}
                  disabled={list.isPending}
                  aria-label={tdav("tasks.syncList", { name: l.name })}
                  onChange={(e) =>
                    e.target.checked
                      ? list.mutate({ id: cal.id, list: l.id, enabled: true }, { onError: (err) => toast.error(errorMessage(err)) })
                      : setAsking({ list: l.id, name: l.name })
                  }
                />
                <span className="min-w-0 flex-1 truncate">{l.name}</span>
                {l.enabled && <span className="text-[11px] text-muted-foreground">{tdav("tasks.count", { count: l.tasks })}</span>}
              </label>
            </li>
          ))}
        </ul>
      )}
      {on && <p className="text-xs text-muted-foreground">{t("limits")}</p>}
    </ServiceRow>
  );
}

/**
 * Contacts: Google Contacts ("My Contacts") of the account's Google
 * connection, two-way, as an address book. Needs the contacts scope at
 * Google, asked for (an added grant) when it is switched on; switching it
 * off asks whether the contacts stay in Rave. After the first sync, how it
 * went (contacts of Rave's own linked, contacts added) until dismissed.
 */
function GoogleContactsService({ account, ctx }: { account: ConnectedAccount; ctx: AccountsContext }) {
  const t = useTranslations("settings.accounts.googleContacts");
  const tdav = useTranslations("calendar.caldav");
  const toggle = useGoogleContactsSwitch();
  const dismiss = useDismissGoogleContactsSummary();
  const connect = useConnectGoogle();
  const [asking, setAsking] = useState(false);
  const cal = account.calendar;
  if (account.provider !== "google" || !ctx.googleConfigured || !cal) return null;
  const contacts = cal.contacts;
  const on = !!contacts?.enabled;
  const needsScope = contacts?.status === "needs_scope" || (on && cal.contacts_scope === false);
  const approve = () => connect.mutate({ hint: cal.email, contacts: true }, { onError: (e) => toast.error(errorMessage(e)) });
  const switchOn = () =>
    toggle.mutate(
      { id: cal.id, enabled: true },
      {
        onSuccess: (r) => {
          if (r.needs_scope) approve();
        },
        onError: (e) => toast.error(errorMessage(e)),
      },
    );
  const confirmOff = (keep: boolean) =>
    toggle.mutate({ id: cal.id, enabled: false, keep }, { onSettled: () => setAsking(false), onError: (e: Error) => toast.error(errorMessage(e)) });
  let status: ReactNode = null;
  const enableUrl = contacts?.error_code === "api_disabled" ? safeConsoleUrl(contacts.error_detail) : null;
  if (on && needsScope) status = t("needsScope");
  else if (on && contacts.status === "pending") status = tdav("pending");
  else if (on && contacts.status === "error" && enableUrl)
    status = t.rich("apiDisabled", {
      link: (chunks) => (
        <a href={enableUrl} target="_blank" rel="noopener noreferrer" className="underline">
          {chunks}
        </a>
      ),
    });
  else if (on && contacts.status === "error") status = t("error", { reason: contacts.error ?? "" });
  else if (on && contacts.last_ok_at) status = tdav("synced", { time: formatAgo(contacts.last_ok_at) });
  const summary = on ? contacts.summary : null;
  return (
    <ServiceRow
      icon={Contact}
      title={t("title")}
      description={on ? t("on") : t("off")}
      testId="service-google-contacts"
      control={
        <Switch aria-label={t("title")} checked={on} disabled={toggle.isPending} onChange={(v: boolean) => (v ? switchOn() : setAsking(true))} />
      }
    >
      {asking && (
        <DetachChoice
          message={t("offQuestion", { name: cal.email })}
          confirmLabel={tdav("tasks.switchOff")}
          pending={toggle.isPending}
          onConfirm={confirmOff}
          onCancel={() => setAsking(false)}
          labels={{ legend: t("detachLegend"), keep: t("detachKeep"), keepHint: t("detachKeepHint"), remove: t("detachRemove"), removeHint: t("detachRemoveHint") }}
        />
      )}
      {status && (
        <p className={cn("text-xs", contacts?.status === "error" ? "text-destructive" : "text-muted-foreground")} role="status">
          {status}
        </p>
      )}
      {on && needsScope && (
        <Button variant="outline" size="sm" onClick={approve} disabled={connect.isPending}>
          {connect.isPending && <Loader2 className="size-4 animate-spin" />}
          {t("approve")}
        </Button>
      )}
      {summary && (
        <div className="flex items-start gap-2 rounded-md border border-border bg-muted/60 p-2 text-xs" data-testid="google-contacts-summary">
          <p className="min-w-0 flex-1">{t("summary", { linked: summary.linked, added: summary.added })}</p>
          <button type="button" className="text-muted-foreground hover:text-foreground" aria-label={t("dismissSummary")} onClick={() => dismiss.mutate(cal.id)}>
            <X className="size-3.5" />
          </button>
        </div>
      )}
      {on && contacts.book && !needsScope && (
        <p className="text-xs text-muted-foreground" data-testid="google-contacts-book">
          {t("book", { name: contacts.book.name, count: contacts.book.contacts })}
        </p>
      )}
      {on && <p className="text-xs text-muted-foreground">{t("limits")}</p>}
    </ServiceRow>
  );
}

/**
 * Renaming an account: the name the inbox's per-account entries and the
 * account lists show, kept as typed (also the address itself). Empty names
 * it after its address. Another account's name is refused, so no two look
 * alike.
 */
function RenamePanel({ mail, onDone }: { mail: FetchAccount; onDone: () => void }) {
  const t = useTranslations("settings.accounts");
  const tc = useTranslations("common");
  const others = (useFetchAccounts({ poll: false }).data?.accounts ?? []).filter((a) => a.id !== mail.id);
  const save = useSaveFetchAccount();
  const [name, setName] = useState(mail.name);
  const [error, setError] = useState<string | null>(null);
  const id = `account-rename-${mail.id}`;

  const submit = () => {
    const trimmed = name.trim();
    if (nameTaken(trimmed, others)) {
      setError(t("nameTaken"));
      return;
    }
    if (trimmed === mail.name) {
      onDone();
      return;
    }
    setError(null);
    save.mutate(
      { id: mail.id, input: accountInput(mail, { name: trimmed }) },
      {
        onSuccess: () => {
          toast.success(t("renamed", { name: trimmed || mail.username }));
          onDone();
        },
        onError: (e) => setError(errorMessage(e)),
      },
    );
  };

  return (
    <form
      className="space-y-3 border-t border-border p-4"
      data-testid="rename-panel"
      onSubmit={(e) => {
        e.preventDefault();
        submit();
      }}
    >
      <div>
        <label htmlFor={id} className={fieldLabelClass}>{t("accountName")}</label>
        <input
          id={id}
          value={name}
          maxLength={100}
          onChange={(e) => {
            setName(e.target.value);
            setError(null);
          }}
          className={inputClass}
          placeholder={mail.username}
          aria-describedby={`${id}-hint`}
          aria-invalid={error ? true : undefined}
          autoFocus
        />
        <p id={`${id}-hint`} className="mt-1 text-xs text-muted-foreground">{t("renameHint")}</p>
      </div>
      {error && (
        <p className="text-sm text-destructive" role="alert">
          {error}
        </p>
      )}
      <div className="flex flex-wrap items-center gap-2">
        <Button type="submit" disabled={save.isPending}>
          {save.isPending ? <Loader2 className="size-4 animate-spin" /> : <Check className="size-4" />}
          {tc("save")}
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          {tc("cancel")}
        </Button>
      </div>
    </form>
  );
}

/** Removing an account: what happens to its identity and calendar and to addresses sending through it; local mail stays. */
function RemovePanel({ account, ctx, onCancel }: { account: ConnectedAccount; ctx: AccountsContext; onCancel: () => void }) {
  const t = useTranslations("settings.accounts");
  const tc = useTranslations("common");
  const remove = useDeleteFetchAccount();
  const disconnect = useDisconnectGoogle();
  const [opts, setOpts] = useState<RemoveOptions>({ identity: "keep", calendar: "keep", tasks: "keep", contacts: "keep" });
  // Synced Google tasks and contacts leave with the calendar connection: they stay in Rave by default.
  const hasTasks = !!account.calendar?.tasks?.enabled;
  const hasContacts = !!account.calendar?.contacts?.enabled;
  const [routing, setRouting] = useState<number | null>(null);
  const mail = account.mail;
  // Addresses that send through the account and stay: they lose their route.
  const affected = routedThrough(account, ctx.identities).filter(
    (i) => !(opts.identity === "delete" && i.account_id === mail?.id && !i.is_default),
  );

  const go = () => {
    const done = {
      onSuccess: (r?: { unrouted?: string[] }) => {
        toast.success(t("removed", { name: account.name }));
        const unrouted = r?.unrouted ?? [];
        if (!ctx.smtpDefault && unrouted.length > 0) toast.error(t("unroutedWarning", { emails: unrouted.join(", ") }));
      },
      onError: (e: Error) => toast.error(errorMessage(e)),
    };
    if (mail) remove.mutate({ id: mail.id, ...opts }, done);
    else if (account.calendar)
      disconnect.mutate(
        { id: account.calendar.id, keepTasks: opts.tasks !== "remove", keepContacts: opts.contacts !== "remove" },
        { onSuccess: () => done.onSuccess(), onError: done.onError },
      );
  };

  const choice = (name: keyof RemoveOptions, value: string, label: string) => (
    <label className="flex items-center gap-2 text-sm">
      <input type="radio" name={`${name}-${account.key}`} checked={(opts[name] ?? "keep") === value} onChange={() => setOpts((o) => ({ ...o, [name]: value }))} />
      {label}
    </label>
  );

  return (
    <div className="space-y-3 border-t border-border bg-destructive/5 p-4" data-testid="remove-panel" role="group" aria-label={t("removeTitle", { name: account.name })}>
      <p className="text-sm font-medium">{t("removeTitle", { name: account.name })}</p>
      {mail && account.identities.length > 0 && (
        <fieldset className="space-y-1">
          <legend className="mb-1 text-xs font-medium text-muted-foreground">{t("removeIdentity")}</legend>
          {choice("identity", "keep", ctx.smtpDefault ? t("removeIdentityKeep") : t("removeIdentityKeepNoDefault"))}
          {choice("identity", "delete", t("removeIdentityDelete"))}
        </fieldset>
      )}
      {affected.length > 0 && (
        <div className="space-y-2" data-testid="remove-routes">
          <p className="text-sm">{t("removeRoutes", { name: account.name })}</p>
          <ul className="divide-y divide-border rounded-md border border-border bg-background">
            {affected.map((i) => (
              <li key={i.id} className="space-y-2 p-2">
                <div className="flex flex-wrap items-center justify-between gap-2">
                  <span className="truncate text-sm">{i.email}</span>
                  <Button type="button" size="sm" variant="outline" onClick={() => setRouting(routing === i.id ? null : i.id)} aria-expanded={routing === i.id}>
                    {t("chooseRoute")}
                  </Button>
                </div>
                {routing === i.id && <SendThroughForm identity={i} onDone={() => setRouting(null)} excludeAccount={mail?.id} />}
              </li>
            ))}
          </ul>
          <p className={ctx.smtpDefault ? "text-xs text-muted-foreground" : "text-xs text-destructive"}>
            {ctx.smtpDefault ? t("removeRoutesDefault") : t("removeRoutesNoDefault")}
          </p>
        </div>
      )}
      {mail && account.calendar && (
        <fieldset className="space-y-1">
          <legend className="mb-1 text-xs font-medium text-muted-foreground">{t("removeCalendar")}</legend>
          {choice("calendar", "keep", t("removeCalendarKeep"))}
          {choice("calendar", "disconnect", t("removeCalendarDisconnect"))}
        </fieldset>
      )}
      {hasTasks && (!mail || opts.calendar === "disconnect") && (
        <fieldset className="space-y-1" data-testid="remove-tasks-choice">
          <legend className="mb-1 text-xs font-medium text-muted-foreground">{t("removeTasks")}</legend>
          {choice("tasks", "keep", t("removeTasksKeep"))}
          {choice("tasks", "remove", t("removeTasksRemove"))}
        </fieldset>
      )}
      {hasContacts && (!mail || opts.calendar === "disconnect") && (
        <fieldset className="space-y-1" data-testid="remove-contacts-choice">
          <legend className="mb-1 text-xs font-medium text-muted-foreground">{t("removeContacts")}</legend>
          {choice("contacts", "keep", t("removeContactsKeep"))}
          {choice("contacts", "remove", t("removeContactsRemove"))}
        </fieldset>
      )}
      <p className="text-xs text-muted-foreground">{mail ? t("removeMailStays") : t("removeCalendarOnly")}</p>
      <div className="flex flex-wrap gap-2">
        <Button type="button" variant="destructive" size="sm" onClick={go} disabled={remove.isPending || disconnect.isPending}>
          {(remove.isPending || disconnect.isPending) && <Loader2 className="size-4 animate-spin" />}
          {t("remove")}
        </Button>
        <Button type="button" variant="ghost" size="sm" onClick={onCancel}>
          {tc("cancel")}
        </Button>
      </div>
    </div>
  );
}

/** An account's problem in words, or null: a failing fetch, mail left at the source. */
export function accountProblem(account: ConnectedAccount): string | null {
  const mail = account.mail;
  if (!mail?.enabled) return null;
  const failing = mail.last_error && (!mail.last_ok_at || (mail.last_error_at ?? 0) >= mail.last_ok_at);
  return failing ? (mail.last_error_code ?? mail.last_error) : null;
}

/**
 * One connected account as a collapsible card. Its summary line says what it
 * does without opening it: provider, name and address, its services with
 * their state (a failing fetch in red words), the last fetch, its addresses
 * (★ for the default) and those that leave by another route.
 */
export function AccountCard({
  account,
  ctx,
  open,
  onToggle,
}: {
  account: ConnectedAccount;
  ctx: AccountsContext;
  open: boolean;
  onToggle: () => void;
}) {
  const t = useTranslations("settings.accounts");
  const to = useTranslations("settings.otherAccounts");
  const td = useTranslations("demo");
  const tc = useTranslations("common");
  const [panel, setPanel] = useState<"remove" | "signin" | "rename" | null>(null);
  const demo = useDemo();
  const mail = account.mail;
  const failing = accountProblem(account) != null;
  const sending = sendsThrough(account, ctx.identities);
  // The demo's example accounts are never fetched, yet their mail is in the inbox: labelled, not "Off".
  const demoAccount = demo && !mail?.enabled;
  const off = !demoAccount && !mail?.enabled && !sending && !account.calendar;

  const summary = (
    <>
      <div className="flex flex-wrap items-center gap-1.5">
        {mail?.enabled && <ServiceChip tone={failing ? "error" : "ok"}>{failing ? t("chipReceiveFailed") : t("chipReceiving")}</ServiceChip>}
        {sending && <ServiceChip tone="ok">{t("chipSending")}</ServiceChip>}
        {calendarOn(account.calendar) && <ServiceChip tone="ok">{t("chipCalendar")}</ServiceChip>}
        {off && <ServiceChip tone="muted">{t("chipOff")}</ServiceChip>}
        {demoAccount && <ServiceChip tone="ok">{td("demoAccount")}</ServiceChip>}
      </div>
      {demoAccount && (
        <p className="text-xs text-muted-foreground" data-testid="demo-account-hint">
          {td("demoAccountHint")}
        </p>
      )}
      {failing && <p className="line-clamp-2 text-xs text-destructive" data-testid="summary-error">{mail!.last_error}</p>}
      <p className="flex flex-wrap items-center gap-x-1.5 text-xs text-muted-foreground">
        {mail?.enabled && (
          <span data-testid="summary-fetch">
            {mail.last_ok_at ? to("lastFetch", { ago: formatAgo(mail.last_ok_at).toLocaleLowerCase() }) : to("neverFetched")}
          </span>
        )}
        {mail?.enabled && account.identities.length > 0 && <span aria-hidden>·</span>}
        <AddressSummary identities={account.identities} ownRoute={(r) => mail != null && routesThrough(r, mail.id)} />
      </p>
    </>
  );

  return (
    <CardShell
      cardKey={account.key}
      label={account.name}
      open={open}
      onToggle={onToggle}
      icon={<ProviderIcon provider={account.provider} />}
      title={account.name}
      subtitle={account.name !== account.email ? account.email : undefined}
      summary={summary}
      actions={
        demo ? (
          // The demo's example accounts: shown, never changed. One lock in
          // place of the sign-in and remove buttons, which looked usable.
          <DemoLocked reason="lockedServers" note="popover">
            {(locked) => (
              <Button type="button" size="sm" variant="ghost" className="cursor-help gap-1.5 text-xs text-muted-foreground" data-testid="demo-example-account" {...locked}>
                <Lock className="size-3.5" aria-hidden />
                {td("exampleAccount")}
              </Button>
            )}
          </DemoLocked>
        ) : (
          <>
            {mail && (
              <Button type="button" size="icon" variant="ghost" aria-label={t("renameAccount", { name: account.name })} title={tc("rename")} onClick={() => setPanel(panel === "rename" ? null : "rename")}>
                <Pencil className="size-4" />
              </Button>
            )}
            {mail && (
              <Button type="button" size="icon" variant="ghost" aria-label={t("signInSettings", { name: account.name })} title={t("signInSettingsShort")} onClick={() => setPanel(panel === "signin" ? null : "signin")}>
                <KeyRound className="size-4" />
              </Button>
            )}
            <Button type="button" size="icon" variant="ghost" aria-label={t("removeTitle", { name: account.name })} title={t("remove")} onClick={() => setPanel(panel === "remove" ? null : "remove")}>
              <Trash2 className="size-4" />
            </Button>
          </>
        )
      }
      panel={
        <>
          {panel === "rename" && mail && <RenamePanel mail={mail} onDone={() => setPanel(null)} />}
          {panel === "signin" && mail && (
            <div className="border-t border-border p-4">
              <SignInForm account={mail} ctx={ctx} onDone={() => setPanel(null)} />
            </div>
          )}
          {panel === "remove" && <RemovePanel account={account} ctx={ctx} onCancel={() => setPanel(null)} />}
        </>
      }
    >
      <div className="divide-y divide-border border-t border-border">
        {mail?.enabled && (
          <div className="space-y-1 px-4 py-3">
            <MailStatus mail={mail} />
          </div>
        )}
        <MailService account={account} ctx={ctx} />
        <CalendarService account={account} ctx={ctx} />
        <GoogleTasksService account={account} ctx={ctx} />
        <ContactsService account={account} ctx={ctx} />
        <GoogleDriveImport account={account} ctx={ctx} />
      </div>
    </CardShell>
  );
}

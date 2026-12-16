"use client";

import { useEffect, useRef, useState } from "react";
import { CalendarPlus, Download, Images, Plus } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { useExportNotice } from "@/hooks/useAdmin";
import { useCalDavAccounts, useCalDavDialog } from "@/hooks/useCalDavAccounts";
import { useFetchAccounts } from "@/hooks/useFetchAccounts";
import { useGoogleCalendars } from "@/hooks/useGoogleCalendars";
import { useIdentities } from "@/hooks/useIdentities";
import { useImmichAccount } from "@/hooks/useImmich";
import { useServerCapability } from "@/hooks/usePgp";
import { DemoLocked, LOCKED_CLASS, useDemo } from "@/components/shared/DemoLocked";
import { getLocale, translate, useTranslations } from "@/lib/i18n";
import { useSettingsTarget } from "@/lib/settingsTarget";
import { formatDate } from "../format";
import { SettingsLoading, SettingsPage, SettingsSection } from "../SettingsUi";
import { AccountCard, accountProblem } from "./AccountCard";
import { AccountsOverview, type OverviewRow } from "./AccountsOverview";
import { AddAccountForm } from "./AddAccountForm";
import { OVERVIEW_ID } from "./AddressSummary";
import { CalDavAccountCard } from "./CalDavAccountCard";
import { CalDavDialog } from "./CalDavDialog";
import { CalendarSubscriptions } from "./CalendarSubscriptions";
import { ImmichCard, ImmichDialog, useImmichDialog } from "./ImmichCard";
import { MailboxCard } from "./MailboxCard";
import { connectedAccounts, withAddress, MAILBOX_KEY, outgoingServers, ownerKey, type AccountsContext } from "./model";
import { OutgoingServerCard } from "./OutgoingServerCard";
import { useCardsOpen } from "./useCardsOpen";

/** Back from a provider's sign-in: `?fetch_oauth=<outcome>` (mail) or `?google=<outcome>` (calendar). */
const MAIL_OUTCOMES = {
  connected: ["oauthConnected", "success"],
  cancelled: ["oauthCancelled", "error"],
  expired: ["oauthExpired", "error"],
  imap: ["oauthImap", "error"],
  limit: ["oauthLimit", "error"],
  unavailable: ["oauthFailed", "error"],
  failed: ["oauthFailed", "error"],
} as const;

const CALENDAR_OUTCOMES = {
  connected: ["outcomeConnected", "success"],
  cancelled: ["outcomeCancelled", "error"],
  expired: ["outcomeExpired", "error"],
  failed: ["outcomeFailed", "error"],
  unavailable: ["outcomeUnavailable", "error"],
} as const;

/** What a Google connect turned on (`&connected=calendar,contacts,tasks,drive`) → its name's key. */
const GOOGLE_FEATURES = { calendar: "featureCalendars", contacts: "featureContacts", tasks: "featureTasks", drive: "featureDrive" } as const;

/**
 * The message for a Google connect that went through: the account and what
 * it turned on ("anna@gmail.com connected: calendars and Google Drive"), or
 * the general one from servers that do not say.
 */
function googleConnectedText(q: URLSearchParams): string {
  const t = translate("settings.calendars");
  const account = q.get("account");
  const names = (q.get("connected") ?? "")
    .split(",")
    .filter((f): f is keyof typeof GOOGLE_FEATURES => f in GOOGLE_FEATURES)
    .map((f) => t(GOOGLE_FEATURES[f]));
  if (!account || names.length === 0) return t("outcomeConnected");
  let what: string;
  try {
    what = new Intl.ListFormat(getLocale(), { type: "conjunction" }).format(names);
  } catch {
    what = names.join(", ");
  }
  return t("outcomeConnectedWhat", { account, what });
}

/** Say how a sign-in went, then drop the note from the URL. Returns which sign-in it was. */
function announceOutcome(): "mail" | "calendar" | null {
  const q = new URLSearchParams(window.location.search);
  // A Drive connect started in Files goes back there (FilesImport takeDriveConnectReturn).
  if (q.has("google_for")) return null;
  const mail = window.location.search.match(/[?&]fetch_oauth=(\w+)/);
  const calendar = window.location.search.match(/[?&]google=(\w+)/);
  if (!mail && !calendar) return null;
  let text: string;
  let kind: "success" | "error";
  if (mail) {
    const [key, k] = MAIL_OUTCOMES[mail[1] as keyof typeof MAIL_OUTCOMES] ?? MAIL_OUTCOMES.failed;
    text = translate("settings.otherAccounts")(key);
    kind = k;
  } else {
    const [key, k] = CALENDAR_OUTCOMES[calendar![1] as keyof typeof CALENDAR_OUTCOMES] ?? CALENDAR_OUTCOMES.failed;
    text = key === "outcomeConnected" ? googleConnectedText(q) : translate("settings.calendars")(key);
    kind = k;
  }
  if (kind === "success") toast.success(text);
  else toast.error(text);
  history.replaceState(null, "", window.location.pathname + window.location.hash);
  return mail ? "mail" : "calendar";
}

/**
 * Settings → My account → Accounts: every address on top (the one place they
 * are added, edited and deleted), then one collapsible card per account: the
 * mailbox you sign in with, your connected accounts (Gmail, a work account...)
 * and the outgoing servers your addresses send through (Mailgun...). A card
 * counts the addresses whose mail arrives in it, as a link to the table.
 */
export function AccountsSettings() {
  const t = useTranslations("settings.accounts");
  const tm = useTranslations("settings.mailbox");
  const fetchEnabled = useServerCapability("fetch_accounts", false);
  const identitySmtp = useServerCapability("identity_smtp", false);
  const smtpDefault = useServerCapability("smtp_default", true);
  // The public demo cannot connect to other servers: the add buttons are
  // shown disabled with why, and a line on top says what this page is for.
  const demo = useDemo();
  const td = useTranslations("demo");
  // The demo lists its example accounts (never fetched; the feature is off there).
  const listAccounts = fetchEnabled || demo;
  const fetch = useFetchAccounts({ enabled: listAccounts });
  const identities = useIdentities();
  const google = useGoogleCalendars();
  const caldav = useCalDavAccounts();
  const caldavAccounts = caldav.data?.available ? caldav.data.accounts : [];
  const openCalDav = useCalDavDialog((d) => d.openNew);
  // Immich (#99): with Files on the server; one server per user.
  const immich = useImmichAccount(true);
  const immichAccount = immich.data?.account ?? null;
  const openImmich = useImmichDialog((d) => d.openNew);
  // An administrator exported this mailbox: told here until dismissed.
  const exportNotice = useExportNotice();
  const [adding, setAdding] = useState(false);
  const [addingAddress, setAddingAddress] = useState(false);
  // Back from a provider's sign-in: which one, until its card is opened.
  const oauthReturn = useRef<"mail" | "calendar" | null>(null);
  const refetchCalendars = google.refetch;

  useEffect(() => {
    const outcome = announceOutcome();
    if (!outcome) return;
    oauthReturn.current = outcome;
    // A first calendar sync runs in the background; show its calendars when they arrive.
    const t1 = setTimeout(() => void refetchCalendars(), 3000);
    const t2 = setTimeout(() => void refetchCalendars(), 10000);
    return () => {
      clearTimeout(t1);
      clearTimeout(t2);
    };
  }, [refetchCalendars]);

  const loading = (listAccounts && fetch.isLoading) || identities.isLoading || google.isLoading;
  const allIdentities = identities.data ?? [];
  const accounts = connectedAccounts(listAccounts ? (fetch.data?.accounts ?? []) : [], allIdentities, google.data?.accounts ?? []);
  const servers = identitySmtp ? outgoingServers(allIdentities) : [];
  const mailboxIdentities = allIdentities.filter((i) => ownerKey(i, accounts) === MAILBOX_KEY);

  const cards = [
    { key: MAILBOX_KEY, error: null },
    ...accounts.map((a) => ({ key: a.key, error: accountProblem(a) })),
    ...servers.map((s) => ({ key: s.key, error: null })),
    ...caldavAccounts.map((a) => ({ key: `caldav-${a.id}`, error: a.status === "error" || a.status === "needs_auth" ? (a.error ?? a.status) : null })),
    ...(immichAccount ? [{ key: "immich", error: immich.data?.problem && immich.data.problem !== "unreachable" ? immich.data.problem : null }] : []),
  ];
  const cardsOpen = useCardsOpen(cards, !loading);
  const { openCard } = cardsOpen;

  // Back from a provider's sign-in: open the account it was for (the newest).
  useEffect(() => {
    if (loading || !oauthReturn.current) return;
    const latest =
      oauthReturn.current === "mail"
        ? [...accounts].filter((a) => a.mail).sort((a, b) => b.mail!.id - a.mail!.id)[0]
        : [...accounts].filter((a) => a.calendar).sort((a, b) => b.calendar!.id - a.calendar!.id)[0];
    if (latest) openCard(latest.key);
    oauthReturn.current = null;
  }, [loading, accounts, openCard]);

  // A search result or link pointing into a card: open that card first.
  const target = useSettingsTarget((s) => s.id);
  const targetSeq = useSettingsTarget((s) => s.seq);
  const claims: Record<string, string[]> = {
    [MAILBOX_KEY]: ["setting-mailbox", "setting-auto-empty"],
    ...Object.fromEntries(accounts.map((a) => [a.key, [`account-card-${a.key}`]])),
    ...Object.fromEntries(servers.map((s) => [s.key, ["setting-outgoing-servers", `account-card-${s.key}`]])),
  };
  const claimed = target ? Object.keys(claims).filter((k) => claims[k].includes(target)) : [];
  const claimedKey = claimed.join(",");
  useEffect(() => {
    if (loading || !claimedKey) return;
    for (const k of claimedKey.split(",")) openCard(k);
    // Done: a later visit to this tab does not open it again (asked again, seq, does).
    useSettingsTarget.getState().clear();
  }, [loading, claimedKey, targetSeq, openCard]);

  if (loading) return <SettingsLoading label={t("loading")} />;

  const ctx: AccountsContext = {
    fetchEnabled: fetchEnabled && !fetch.isError,
    identitySmtp,
    lmtp: fetch.data?.lmtp ?? false,
    allowPlain: fetch.data?.allow_plain ?? false,
    oauth: fetch.data?.oauth ?? [],
    googleConfigured: google.data?.configured ?? false,
    smtpDefault,
    identities: allIdentities,
  };
  const canAdd = ctx.fetchEnabled || ctx.googleConfigured;

  const rows: OverviewRow[] = allIdentities.map((identity) => {
    const owner = accounts.find((a) => a.key === ownerKey(identity, accounts));
    return {
      identity,
      // A switched-off account still owns the address: named, marked off.
      // The demo's example accounts are never fetched, but their mail is there.
      receivesIn: !owner
        ? t("receivesMailbox")
        : owner.mail
          ? owner.mail.enabled
            ? owner.name
            : demo
              ? td("receivesDemo", { name: owner.name })
              : t("receivesOff", { name: owner.name })
          : null,
      fetched: !owner || !!owner.mail?.enabled || (demo && !!owner.mail),
      fixedEmail: owner != null && identity.email.toLowerCase() === owner.email.toLowerCase(),
    };
  });
  const receiveOptions = [
    { id: null, label: t("receivesMailbox") },
    ...accounts.flatMap((a) => (a.mail ? [{ id: a.mail.id, label: withAddress(a.name, a.email) }] : [])),
  ];
  // The default address first, then as listed.
  rows.sort((a, b) => Number(b.identity.is_default) - Number(a.identity.is_default));

  return (
    <SettingsPage
      title={t("title")}
      description={t("description")}
      actions={
        <div className="flex flex-wrap justify-end gap-2">
          {canAdd
            ? !adding && (
                <Button type="button" onClick={() => setAdding(true)}>
                  <Plus className="size-4" />
                  {t("addAccount")}
                </Button>
              )
            : demo && (
                <DemoLocked reason="lockedServers">
                  {(locked) => (
                    <Button type="button" className={LOCKED_CLASS} {...locked}>
                      <Plus className="size-4" />
                      {t("addAccount")}
                    </Button>
                  )}
                </DemoLocked>
              )}
          {caldav.data?.available ? (
            <>
              <Button type="button" variant="outline" onClick={openCalDav}>
                <CalendarPlus className="size-4" />
                {t("addCalDav")}
              </Button>
              {immich.available && immich.data && !immichAccount && (
                <Button type="button" variant="outline" onClick={openImmich}>
                  <Images className="size-4" />
                  {t("addImmich")}
                </Button>
              )}
            </>
          ) : (
            demo && (
              <DemoLocked reason="lockedServers">
                {(locked) => (
                  <Button type="button" variant="outline" className={LOCKED_CLASS} {...locked}>
                    <CalendarPlus className="size-4" />
                    {t("addCalDav")}
                  </Button>
                )}
              </DemoLocked>
            )
          )}
        </div>
      }
    >
      {demo && (
        <p role="note" data-testid="demo-accounts-intro" className="rounded-lg border border-border bg-muted/40 px-4 py-3 text-sm text-muted-foreground">
          {td("accountsIntro")}
        </p>
      )}
      {exportNotice.exportedAt != null && (
        <div role="status" className="flex flex-wrap items-center gap-3 rounded-lg border border-amber-500/30 bg-amber-500/10 p-4">
          <Download className="size-4 shrink-0 text-amber-700 dark:text-amber-400" />
          <p className="min-w-48 flex-1 text-sm">{tm("exportNotice", { date: formatDate(exportNotice.exportedAt) })}</p>
          <Button variant="outline" size="sm" disabled={exportNotice.dismissing} onClick={exportNotice.dismiss}>
            {tm("exportNoticeDismiss")}
          </Button>
        </div>
      )}
      {fetch.isError && fetchEnabled && <p className="text-sm text-destructive">{t("loadFailed")}</p>}
      {adding && <AddAccountForm ctx={ctx} onDone={() => setAdding(false)} />}

      <SettingsSection
        id={OVERVIEW_ID}
        title={t("overview")}
        description={t("overviewDescription")}
        card={false}
        actions={
          !addingAddress && (
            <Button type="button" variant="outline" size="sm" onClick={() => setAddingAddress(true)}>
              <Plus className="size-4" />
              {tm("addAddress")}
            </Button>
          )
        }
      >
        <AccountsOverview rows={rows} receiveOptions={receiveOptions} adding={addingAddress} onAddDone={() => setAddingAddress(false)} />
      </SettingsSection>

      <div className="space-y-4">
        <MailboxCard
          identities={mailboxIdentities}
          open={cardsOpen.isOpen(MAILBOX_KEY)}
          onToggle={() => cardsOpen.toggle(MAILBOX_KEY)}
          smtpDefault={smtpDefault}
        />
      </div>

      <SettingsSection
        id="setting-connected-accounts"
        title={t("connected")}
        card={false}
      >
        {accounts.length === 0 && caldavAccounts.length === 0 && !immichAccount ? (
          <div className="rounded-xl border border-dashed border-border p-6 text-center text-sm text-muted-foreground">{t("none")}</div>
        ) : (
          <div className="space-y-4">
            {accounts.map((a) => (
              <AccountCard key={a.key} account={a} ctx={ctx} open={cardsOpen.isOpen(a.key)} onToggle={() => cardsOpen.toggle(a.key)} />
            ))}
            {caldavAccounts.map((a) => (
              <CalDavAccountCard
                key={a.id}
                account={a}
                open={cardsOpen.isOpen(`caldav-${a.id}`)}
                onToggle={() => cardsOpen.toggle(`caldav-${a.id}`)}
              />
            ))}
            {immichAccount && <ImmichCard account={immichAccount} problem={immich.data?.problem ?? null} open={cardsOpen.isOpen("immich")} onToggle={() => cardsOpen.toggle("immich")} />}
          </div>
        )}
      </SettingsSection>

      <CalDavDialog />
      <ImmichDialog allowsPrivate={immich.data?.allows_private ?? false} />
      <CalendarSubscriptions />

      {identitySmtp && (
        <SettingsSection id="setting-outgoing-servers" title={t("outgoing")} description={t("outgoingDescription")} card={false}>
          {servers.length === 0 ? (
            <div className="rounded-xl border border-dashed border-border p-6 text-center text-sm text-muted-foreground">{t("outgoingHint")}</div>
          ) : (
            <div className="space-y-4">
              {servers.map((s) => (
                <OutgoingServerCard key={s.key} server={s} open={cardsOpen.isOpen(s.key)} onToggle={() => cardsOpen.toggle(s.key)} />
              ))}
            </div>
          )}
        </SettingsSection>
      )}
    </SettingsPage>
  );
}

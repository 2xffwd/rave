"use client";

import { Inbox } from "lucide-react";
import { useAuthStore } from "@/stores/useAuthStore";
import { useUiStore } from "@/stores/useUiStore";
import { useTranslations } from "@/lib/i18n";
import type { SettingsTabId } from "@/lib/settingsRegistry";
import type { Identity } from "@/types/identity";
import { StatusBadge } from "../SettingsUi";
import { AddressSummary } from "./AddressSummary";
import { AutoEmpty } from "./AutoEmpty";
import { MailboxColourRow } from "./AccountColour";
import { CardShell, ServiceChip } from "./CardShell";
import { MAILBOX_KEY } from "./model";

function TabLink({ tab, children }: { tab: SettingsTabId; children: React.ReactNode }) {
  return (
    <button type="button" className="underline underline-offset-2 hover:text-foreground" onClick={() => useUiStore.getState().setSettingsTab(tab)}>
      {children}
    </button>
  );
}

/**
 * The mailbox you sign in to Rave with, as the first card: its server,
 * emptying its Trash and Junk automatically, and where signing in, security,
 * filters, vacation and storage live (links, not copies). Its addresses (those that belong to no connected account) are
 * counted in the summary, a link to the address table on top where they are
 * managed.
 */
export function MailboxCard({
  identities,
  open,
  onToggle,
  smtpDefault,
}: {
  identities: Identity[];
  open: boolean;
  onToggle: () => void;
  smtpDefault: boolean;
}) {
  const t = useTranslations("settings.mailbox");
  const ta = useTranslations("settings.accounts");
  const tabs = useTranslations("settings.tabs");
  const accounts = useAuthStore((s) => s.accounts);
  const activeId = useAuthStore((s) => s.activeAccountId);
  const me = accounts.find((a) => a.id === activeId) ?? accounts[0];
  const title = ta("mailboxCard");

  return (
    <CardShell
      id="setting-mailbox"
      cardKey={MAILBOX_KEY}
      label={title}
      open={open}
      onToggle={onToggle}
      icon={
        <span aria-hidden className="flex size-10 shrink-0 items-center justify-center rounded-full bg-primary/10 text-primary">
          <Inbox className="size-5" />
        </span>
      }
      title={title}
      subtitle={me?.email ?? t("thisMailbox")}
      summary={
        <>
          <div className="flex flex-wrap items-center gap-1.5">
            <ServiceChip tone="ok">{ta("chipReceiving")}</ServiceChip>
            {smtpDefault && <ServiceChip tone="ok">{ta("chipSending")}</ServiceChip>}
          </div>
          <p className="text-xs text-muted-foreground">
            <AddressSummary identities={identities} ownRoute={(r) => r.kind === "default"} />
          </p>
        </>
      }
    >
      <div className="divide-y divide-border border-t border-border">
        <div className="flex flex-wrap items-center gap-3 p-4">
          <div className="min-w-0 flex-1 basis-40">
            <div className="truncate text-sm font-medium">{me?.email ?? t("thisMailbox")}</div>
            {me?.imapHost && <div className="truncate text-xs text-muted-foreground">{t("server", { host: me.imapHost })}</div>}
          </div>
          <StatusBadge tone="ok">{t("signedIn")}</StatusBadge>
        </div>
        <AutoEmpty />
        <MailboxColourRow />
        <div className="space-y-1 px-4 py-3 text-xs text-muted-foreground">
          <p>{t.rich("signInHint", { link: (chunks) => <TabLink tab="signin">{chunks}</TabLink> })}</p>
          <p className="flex flex-wrap gap-x-2" data-testid="mailbox-links">
            <span>{ta("mailboxLinks")}</span>
            <TabLink tab="security">{tabs("security")}</TabLink>
            <TabLink tab="filters">{tabs("filters")}</TabLink>
            <TabLink tab="vacation">{tabs("vacation")}</TabLink>
          </p>
          <p>{ta.rich("storageLink", { link: (chunks) => <TabLink tab="status">{chunks}</TabLink> })}</p>
        </div>
      </div>
    </CardShell>
  );
}

"use client";

import { Children, type ReactNode } from "react";
import { useAccountDot, useMailSource } from "@/hooks/useMailSources";
import { useTranslations } from "@/lib/i18n";
import { ACCOUNT_DOT_CLASS } from "@/lib/accountColours";
import { cn } from "@/lib/utils";
import { ProviderIcon } from "@/components/settings/accounts/ProviderIcon";

const ICON = "size-3.5 border-0 bg-transparent [&_svg]:size-3.5";

/*
 * The connected account an inbox message belongs to (`fetched_from`), shown
 * only with *Show the inbox by account* switched off: then it stands in for
 * the inbox's per-account entries. Only for an account that is configured
 * (hooks/useMailSources.ts), never the bare stored name: that could be a
 * header the sender wrote. The server sends `fetched_from` for inbox mail
 * only.
 */

/** In a message list row: the account's icon, its name in the tooltip. Nothing for direct mail. */
export function MailSourceIcon({ fetchedFrom }: { fetchedFrom?: string | null }) {
  // Most rows: nothing to look up, no subscription.
  return fetchedFrom ? <SourceIcon fetchedFrom={fetchedFrom} /> : null;
}

function SourceIcon({ fetchedFrom }: { fetchedFrom: string }) {
  const t = useTranslations("mailList");
  const source = useMailSource(fetchedFrom);
  if (!source) return null;
  const title = t("mailFor", { account: source.full });
  return (
    <span role="img" aria-label={title} title={title} data-testid="mail-source" className="flex shrink-0">
      <ProviderIcon provider={source.provider} className={ICON} />
    </span>
  );
}

/**
 * In a message list row that mixes accounts (lib/accountColours.ts): the
 * account's colour as a dot in the row's left padding, so it takes no width
 * of its own; the account in its tooltip and accessible name. The row is
 * `relative`. Nothing when the account's dot is off or the account unknown.
 */
export function AccountDot({ message }: { message: { fetched_from?: string | null; folder_name: string; from_address?: string | null } }) {
  const t = useTranslations("mailList");
  const dot = useAccountDot(message);
  if (!dot) return null;
  const title = t("mailFor", { account: dot.label });
  return (
    <span
      role="img"
      aria-label={title}
      title={title}
      data-testid="account-dot"
      data-colour={dot.colour}
      className="absolute inset-y-0 left-0 flex w-3 items-center justify-center"
    >
      <span className={cn("size-2 rounded-full", ACCOUNT_DOT_CLASS[dot.colour])} />
    </span>
  );
}

/**
 * In the reading pane, at the right end of the From line: "via [icon] Gmail"
 * (the words around the account as the language orders them, left out on
 * phones, as there is no hover to show a tooltip; the name shortened when
 * the line is full). Nothing for direct mail.
 */
export function MailSourceLine({ fetchedFrom }: { fetchedFrom?: string | null }) {
  const t = useTranslations("reader");
  const tl = useTranslations("mailList");
  const source = useMailSource(fetchedFrom);
  if (!source) return null;
  const name = (chunks: ReactNode) => (
    <span className="flex min-w-0 shrink items-center gap-1">
      <ProviderIcon provider={source.provider} className={ICON} />
      <span className="truncate">{chunks}</span>
    </span>
  );
  // The message's own words ("via", "kautta") around the account: hidden on phones.
  const parts = Children.map(t.rich("headers.via", { account: source.label, name }), (part) =>
    typeof part === "string" ? <span className="hidden whitespace-pre md:inline">{part}</span> : part,
  );
  return (
    <span
      className="flex min-w-0 shrink items-center text-xs text-muted-foreground"
      title={tl("mailFor", { account: source.full })}
      data-testid="mail-source-line"
    >
      {parts}
    </span>
  );
}

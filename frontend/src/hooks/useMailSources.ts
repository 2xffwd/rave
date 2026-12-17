"use client";

import { useEffect, useSyncExternalStore } from "react";
import { useDisplayPreferences } from "@/hooks/useDisplayPreferences";
import { useFetchAccounts, type FetchAccount } from "@/hooks/useFetchAccounts";
import { useFolders } from "@/hooks/useFolders";
import { useServerCapability } from "@/hooks/usePgp";
import { fetchedFromValue } from "@/lib/replyIdentity";
import { useAuthStore } from "@/stores/useAuthStore";
import { accountLabels, providerOf, withAddress, type Provider } from "@/components/settings/accounts/model";
import { assignAccountColours, MAILBOX_SOURCE, type AccountColour } from "@/lib/accountColours";

/** A connected account as a message's source shows it. */
export interface MailSourceAccount {
  /** The label the inbox's per-account entries use. */
  label: string;
  /** The label with the account's address, for the tooltip. */
  full: string;
  provider: Provider;
  /** Its dot's colour where a list mixes accounts (null: no dot). */
  colour?: AccountColour | null;
}

/** The mailbox's own mail where a list mixes accounts: its address and its dot's colour. */
export interface MailboxSource {
  label: string;
  colour: AccountColour | null;
}

/**
 * What the account dots need (null: they are off, or there is no connected
 * account): the mailbox's own mail, and the folders whose mail Rave knows the
 * account of (`fetched_from`): the inbox and each account's "Deliver to
 * folder". There, mail with no account is the mailbox's own.
 */
export interface AccountDotsState {
  mailbox: MailboxSource;
  deliverFolders: ReadonlySet<string>;
  /**
   * The sent folder, whose mail has no account it came through: there a
   * row's dot is that of the account its From address is (lower case), the
   * mailbox's own address being `MAILBOX_SOURCE`.
   */
  sentFolder?: string | null;
  byAddress?: ReadonlyMap<string, string>;
}

/**
 * Which account an inbox message belongs to (`fetched_from`, the name as
 * `X-Rave-Fetched-From` carries it), shared by every row outside React Query
 * like the sender images (hooks/useSenderImage.ts): the setting and the
 * accounts are read once, in PreferencesLoader, and each row only looks its
 * value up here, so rows add no query observers. `shown` is off while the
 * inbox shows its per-account entries (the default) and while the settings
 * load; only configured accounts are in `accounts`, so a value naming none
 * (a removed account, or a header a sender wrote) shows nothing.
 */
export interface MailSourcesState {
  shown: boolean;
  accounts: ReadonlyMap<string, MailSourceAccount>;
  /** The account colour dots (Settings → Reading, on by default); absent: off. */
  dots?: AccountDotsState | null;
}

const EMPTY: MailSourcesState = { shown: false, accounts: new Map(), dots: null };
let state: MailSourcesState = EMPTY;
const listeners = new Set<() => void>();

/** Replaces the shared state; exported for tests. */
export function setMailSources(next: MailSourcesState): void {
  if (next === state) return;
  state = next;
  listeners.forEach((l) => l());
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}
const read = () => state;

type SourceFields = Pick<FetchAccount, "id" | "name" | "username" | "auth" | "host"> &
  Partial<Pick<FetchAccount, "colour" | "own_mailbox">>;

/**
 * The accounts that can have mail of their own here, as the account colours
 * count them: every connected account by id, then the mailbox's own mail. An
 * account that is the signed-in mailbox itself (receiving stays off) has none.
 */
export function colourSources(accounts: readonly SourceFields[], mailboxColour: string | null | undefined) {
  return [
    ...accounts.filter((a) => !a.own_mailbox).map((a) => ({ key: `account-${a.id}`, colour: a.colour })),
    { key: MAILBOX_SOURCE, colour: mailboxColour },
  ];
}

/** Each account's dot colour by id, and the mailbox's (`MAILBOX_SOURCE`). */
export function accountColours(accounts: readonly SourceFields[], mailboxColour: string | null | undefined) {
  const colours = assignAccountColours(colourSources(accounts, mailboxColour));
  return {
    of: (id: number) => colours.get(`account-${id}`) ?? null,
    mailbox: colours.get(MAILBOX_SOURCE) ?? null,
  };
}

/** The accounts by the value `fetched_from` holds for them. */
export function mailSourceAccounts(accounts: readonly SourceFields[], mailboxColour?: string | null): Map<string, MailSourceAccount> {
  const labelOf = accountLabels(accounts);
  const colours = accountColours(accounts, mailboxColour);
  const map = new Map<string, MailSourceAccount>();
  for (const a of accounts) {
    const key = fetchedFromValue(a.name);
    if (map.has(key)) continue;
    const label = labelOf(a);
    map.set(key, { label, full: withAddress(label, a.username), provider: providerOf(a, null), colour: colours.of(a.id) });
  }
  return map;
}

/** Each account's address (lower case) by the value `fetched_from` holds for it, and the mailbox's own. */
export function sourcesByAddress(accounts: readonly Pick<FetchAccount, "name" | "username">[], mailbox: string): Map<string, string> {
  const map = new Map<string, string>();
  if (mailbox) map.set(mailbox.toLowerCase(), MAILBOX_SOURCE);
  for (const a of accounts) {
    const address = a.username.toLowerCase();
    if (address.includes("@") && !map.has(address)) map.set(address, fetchedFromValue(a.name));
  }
  return map;
}

/** The folders other than the inbox that accounts deliver into. */
function deliverFolders(accounts: readonly Pick<FetchAccount, "deliver_folder">[]): Set<string> {
  return new Set(accounts.flatMap((a) => (a.deliver_folder && a.deliver_folder.toUpperCase() !== "INBOX" ? [a.deliver_folder] : [])));
}

/**
 * Keeps the shared state up to date: the icons shown only with *Show the
 * inbox by account* switched off, the dots unless *Account colours* is off;
 * the accounts only asked for when either is on (and the server has
 * connected accounts at all). Mounted once, in PreferencesLoader.
 */
export function useMailSourceSettings(): void {
  const { data: prefs } = useDisplayPreferences();
  const shown = prefs?.inbox_by_account === false;
  const dotsOn = !!prefs && prefs.account_dots !== false;
  const mailboxColour = prefs?.mailbox_colour;
  // The public demo lists its example accounts with fetching off.
  const fetchCapability = useServerCapability("fetch_accounts", false);
  const demo = useServerCapability("demo", false);
  const fetchEnabled = fetchCapability || demo;
  const wanted = (shown || dotsOn) && fetchEnabled;
  const { data } = useFetchAccounts({ enabled: wanted, poll: false });
  const accounts = wanted ? data?.accounts : undefined;
  const mailbox = useAuthStore((s) => s.activeAccount()?.email) ?? "";
  const { data: folders } = useFolders();
  const sentFolder = folders?.folders.find((f) => f.attributes.some((a) => a.toLowerCase() === "\\sent"))?.name ?? "Sent";
  useEffect(() => {
    if (!wanted) {
      setMailSources(EMPTY);
      return;
    }
    const list = accounts ?? [];
    const withMail = list.some((a) => !a.own_mailbox);
    const dots: AccountDotsState | null =
      dotsOn && withMail
        ? {
            mailbox: { label: mailbox, colour: accountColours(list, mailboxColour).mailbox },
            deliverFolders: deliverFolders(list),
            sentFolder,
            byAddress: sourcesByAddress(list.filter((a) => !a.own_mailbox), mailbox),
          }
        : null;
    setMailSources({ shown, accounts: mailSourceAccounts(list, mailboxColour), dots });
  }, [wanted, shown, dotsOn, accounts, mailboxColour, mailbox, sentFolder]);
}

/** The shared state, for a list deciding whether it mixes accounts. */
export function useMailSourcesState(): MailSourcesState {
  return useSyncExternalStore(subscribe, read, read);
}

/** Whether Rave knows the account of mail in `folder` (the inbox, or a folder an account delivers into). */
function knowsAccounts(folder: string, dots: AccountDotsState): boolean {
  return folder.toUpperCase() === "INBOX" || dots.deliverFolders.has(folder);
}

/** The fields of a message its dot is decided by. */
type DotMessage = { fetched_from?: string | null; folder_name: string; from_address?: string | null };

/**
 * The account a message's dot is for: a connected account (by the value
 * `fetched_from` holds), the mailbox's own mail (`MAILBOX_SOURCE`) where Rave
 * knows the accounts of a folder's mail, in the sent folder the account of
 * its From address; else null (no dot).
 */
export function dotSourceOf(m: DotMessage, state: MailSourcesState): string | null {
  const dots = state.dots;
  if (!dots) return null;
  if (dots.sentFolder && m.folder_name === dots.sentFolder) {
    const key = m.from_address ? dots.byAddress?.get(m.from_address.toLowerCase()) : undefined;
    return key && (key === MAILBOX_SOURCE || state.accounts.has(key)) ? key : null;
  }
  if (m.fetched_from) return state.accounts.has(m.fetched_from) ? m.fetched_from : null;
  return knowsAccounts(m.folder_name, dots) ? MAILBOX_SOURCE : null;
}

/**
 * Whether a list's rows come from more than one account, so their dots say
 * something: the merged inbox with mail of two accounts loaded, not an
 * account's own entry, a folder of one account or a mailbox without any.
 */
export function mixesAccounts(messages: readonly DotMessage[], state: MailSourcesState): boolean {
  if (!state.dots) return false;
  let first: string | null = null;
  for (const m of messages) {
    const key = dotSourceOf(m, state);
    if (key === null) continue;
    if (first === null) first = key;
    else if (key !== first) return true;
  }
  return false;
}

/** A row's dot: its colour and whose mail it is (null: none). */
export function useAccountDot(message: DotMessage): { colour: AccountColour; label: string } | null {
  const current = useSyncExternalStore(subscribe, read, read);
  const key = dotSourceOf(message, current);
  if (key === null || !current.dots) return null;
  if (key === MAILBOX_SOURCE) {
    const { colour, label } = current.dots.mailbox;
    return colour ? { colour, label } : null;
  }
  const account = current.accounts.get(key);
  return account?.colour ? { colour: account.colour, label: account.full } : null;
}

/** The account an inbox message belongs to, when one is to be shown for it. */
export function useMailSource(fetchedFrom: string | null | undefined): MailSourceAccount | null {
  const current = useSyncExternalStore(subscribe, read, read);
  if (!fetchedFrom || !current.shown) return null;
  return current.accounts.get(fetchedFrom) ?? null;
}

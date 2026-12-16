import { extractHeader } from "@/lib/email-utils";
import type { Identity } from "@/types/identity";

/** What choosing the reply identity needs of a message (the message detail). */
export interface ReplySource {
  to_addresses: { address: string }[];
  cc_addresses: { address: string }[];
  /**
   * The header block: `Delivered-To` / `X-Original-To` say which address the
   * mail was delivered to (Bcc, lists, aliases), and fetched mail has
   * `X-Rave-Fetched-From: <account name>` at the top.
   */
  raw_headers?: string | null;
  /**
   * The connected account the server puts the message under (its name as
   * `X-Rave-Fetched-From` writes it), worked out from To, Cc, `Delivered-To`,
   * `X-Original-To` and the fetching account; set in the inbox and the
   * folders accounts deliver into, else null.
   */
  fetched_from?: string | null;
}

/** A connected account, as far as the reply identity goes. */
export interface ReplyAccount {
  id: number;
  name: string;
  username: string;
  /** Its own inbox folder (IMAP name); null or "": the Inbox. */
  deliver_folder?: string | null;
}

/** Where the message is read: the folder, and the one account's mail shown in it. */
export interface ReplyView {
  folder?: string | null;
  /** An account's id (as a string), "direct" for the mailbox's own mail, or null. */
  source?: string | null;
}

/**
 * The account name as the backend writes it into `X-Rave-Fetched-From`
 * (backend fetch/deliver.rs `fetched_from_header`): printable ASCII only,
 * anything else as "?", at most 200 characters, trimmed.
 */
export function fetchedFromValue(accountName: string): string {
  return Array.from(accountName)
    .map((c) => (/^[\x21-\x7e ]$/.test(c) ? c : "?"))
    .slice(0, 200)
    .join("")
    .trim();
}

/** `anna+news@example.com` → `anna@example.com` (lower case). */
export function stripPlus(email: string): string {
  const lower = email.trim().toLowerCase();
  const at = lower.lastIndexOf("@");
  if (at < 0) return lower;
  const local = lower.slice(0, at);
  const plus = local.indexOf("+");
  return plus < 0 ? lower : `${local.slice(0, plus)}${lower.slice(at)}`;
}

/**
 * An address as it is compared loosely: lower case without a sub-address
 * (`anna+news@` → `anna@`), and Gmail's without dots, as gmail.com (Gmail
 * delivers `a.n.n.a@googlemail.com` to `anna@gmail.com`).
 */
export function looseAddress(email: string): string {
  const stripped = stripPlus(email.trim().replace(/^<|>$/g, ""));
  const at = stripped.lastIndexOf("@");
  const domain = stripped.slice(at + 1);
  if (at < 0 || (domain !== "gmail.com" && domain !== "googlemail.com")) return stripped;
  return `${stripped.slice(0, at).replace(/\./g, "")}@gmail.com`;
}

/**
 * Public mail providers: everyone has an address there, so another address
 * on the same domain says nothing about which of yours the mail was for
 * (two Gmail accounts, a newsletter to someone else's Gmail address).
 */
const PUBLIC_DOMAINS = new Set([
  "gmail.com", "googlemail.com", "outlook.com", "hotmail.com", "live.com", "msn.com",
  "yahoo.com", "ymail.com", "icloud.com", "me.com", "mac.com", "aol.com", "proton.me",
  "protonmail.com", "pm.me", "gmx.com", "gmx.net", "gmx.de", "web.de", "mail.com",
  "zoho.com", "fastmail.com", "tutanota.com", "tuta.io", "yandex.ru", "yandex.com",
  "ya.ru", "mail.ru", "inbox.ru", "list.ru", "bk.ru", "rambler.ru", "qq.com", "163.com",
]);

/** Every address in the `name` headers of a header block (all of them, top to bottom). */
function headerAddresses(rawHeaders: string | null | undefined, name: string): string[] {
  if (!rawHeaders) return [];
  const unfolded = rawHeaders.replace(/\r?\n(?=[ \t])/g, " ");
  const out: string[] = [];
  for (const line of unfolded.split(/\r?\n/)) {
    const colon = line.indexOf(":");
    if (colon < 0 || line.slice(0, colon).trim().toLowerCase() !== name.toLowerCase()) continue;
    for (const m of line.slice(colon + 1).matchAll(/[^\s<>,;"]+@[^\s<>,;"]+/g)) out.push(m[0].toLowerCase());
  }
  return out;
}

/**
 * The identity to reply from, the same everywhere (Reply and Reply all in the
 * toolbar, the R shortcut, the phone's reply button):
 *
 * 1. an identity whose address is in To or Cc;
 * 2. the same compared loosely (`looseAddress`: `anna+news@` → `anna@`,
 *    Gmail without dots);
 * 3. one of the mailbox's own identities (your own domains) on the same domain
 *    as an address in To or Cc: mail to `info@example.com` is answered from
 *    `anna@example.com`, also when it came in through a fetched account
 *    (forwarded to Gmail and fetched from there). Never on a public
 *    provider's domain (gmail.com and the like: `PUBLIC_DOMAINS`), here and
 *    in 7;
 * 4. the connected account the message belongs to: the server's `fetched_from`
 *    (from To, Cc, `Delivered-To`, `X-Original-To` and the fetching account),
 *    else the `X-Rave-Fetched-From` header. Its identity whose address the
 *    mail was delivered to, else the one with the account's own address, else
 *    the account's first;
 * 5. an identity the mail was delivered to (`Delivered-To`, `X-Original-To`:
 *    Bcc, mailing lists, aliases);
 * 6. the account being read: one account's mail in the inbox, or the folder an
 *    account delivers into (`view`); "direct" mail takes the mailbox's own;
 * 7. any identity on the same domain as an address in To or Cc;
 * 8. null: the compose window takes the default identity.
 */
export function replyIdentityId(
  message: ReplySource,
  identities: Identity[] | undefined,
  accounts: ReplyAccount[] = [],
  view: ReplyView = {},
): number | null {
  if (!identities || identities.length === 0) return null;
  const recipients = [...message.to_addresses, ...message.cc_addresses].map((a) => a.address.trim().toLowerCase());
  const email = (i: Identity) => i.email.trim().toLowerCase();

  const exact = identities.find((i) => recipients.includes(email(i)));
  if (exact) return exact.id;

  const loose = recipients.map(looseAddress);
  const plus = identities.find((i) => loose.includes(looseAddress(i.email)));
  if (plus) return plus.id;

  const domainOf = (address: string) => address.slice(address.lastIndexOf("@") + 1).trim().toLowerCase();
  const domains = recipients.filter((r) => r.includes("@")).map(domainOf).filter((d) => !PUBLIC_DOMAINS.has(d));
  const sameDomain = (pool: Identity[]) => {
    for (const domain of domains) {
      const hit = pool.find((i) => domainOf(i.email) === domain);
      if (hit) return hit;
    }
    return undefined;
  };
  const ownDomain = sameDomain(identities.filter((i) => i.account_id == null));
  if (ownDomain) return ownDomain.id;

  const delivered = [
    ...headerAddresses(message.raw_headers, "Delivered-To"),
    ...headerAddresses(message.raw_headers, "X-Original-To"),
  ].map(looseAddress);
  const deliveredTo = (pool: Identity[]) => pool.find((i) => delivered.includes(looseAddress(i.email)));
  /** The identity to answer an account's mail from (see 4). */
  const ofAccount = (account: ReplyAccount) => {
    const own = looseAddress(account.username);
    const pool = identities.filter((i) => i.account_id === account.id);
    return (
      deliveredTo(pool) ??
      pool.find((i) => looseAddress(i.email) === own) ??
      pool[0] ??
      identities.find((i) => looseAddress(i.email) === own)
    );
  };

  const header = message.raw_headers ? extractHeader(message.raw_headers, "X-Rave-Fetched-From") : null;
  for (const source of [message.fetched_from, header]) {
    if (!source) continue;
    const account = accounts.find((a) => fetchedFromValue(a.name) === source);
    const match = account && ofAccount(account);
    if (match) return match.id;
  }

  const bcc = deliveredTo(identities);
  if (bcc) return bcc.id;

  const viewed =
    view.source != null && view.source !== "direct"
      ? accounts.find((a) => String(a.id) === view.source)
      : view.folder && view.folder.toUpperCase() !== "INBOX"
        ? accounts.find((a) => a.deliver_folder === view.folder)
        : undefined;
  const fromViewed = viewed && ofAccount(viewed);
  if (fromViewed) return fromViewed.id;
  if (view.source === "direct") {
    const mailbox = identities.filter((i) => i.account_id == null);
    const own = mailbox.find((i) => i.is_default) ?? mailbox[0];
    if (own) return own.id;
  }

  return sameDomain(identities)?.id ?? null;
}

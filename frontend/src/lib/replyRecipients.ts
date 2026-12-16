import { extractHeader } from "@/lib/email-utils";
import { decodeWords } from "@/lib/mime";

/** An address with its display name, as in the message detail. */
export interface ReplyAddress {
  name: string | null;
  address: string;
}

/** What choosing reply recipients needs of a message (the message detail). */
export interface ReplyRecipientSource {
  from_address: string;
  from_name?: string | null;
  to_addresses: ReplyAddress[];
  cc_addresses: ReplyAddress[];
  raw_headers?: string | null;
}

export interface ReplyRecipients {
  to: ReplyAddress[];
  cc: ReplyAddress[];
}

const key = (address: string) => address.trim().toLowerCase();

/**
 * An RFC 5322 address list ("Anna <a@x>, "Svensson, B" <b@x>, Team: c@x;")
 * as addresses with display names: quoted names, comments, groups and
 * RFC 2047 encoded words. Entries without an `@` are dropped.
 */
export function parseAddressList(value: string | null | undefined): ReplyAddress[] {
  if (!value) return [];
  // Split on top-level commas and group ends; drop comments; remember group starts.
  const parts: string[] = [];
  let current = "";
  let quoted = false;
  let angle = false;
  let comment = 0;
  for (let i = 0; i < value.length; i++) {
    const c = value[i];
    if (quoted) {
      current += c;
      if (c === "\\" && i + 1 < value.length) current += value[++i];
      else if (c === '"') quoted = false;
    } else if (comment > 0) {
      if (c === "\\") i++;
      else if (c === "(") comment++;
      else if (c === ")") comment--;
    } else if (c === '"') {
      quoted = true;
      current += c;
    } else if (c === "(") {
      comment = 1;
    } else if (c === "<") {
      angle = true;
      current += c;
    } else if (c === ">") {
      angle = false;
      current += c;
    } else if (c === ":" && !angle) {
      // "Group name:" starts a group; the name is not an address.
      current = "";
    } else if ((c === "," || c === ";") && !angle) {
      parts.push(current);
      current = "";
    } else {
      current += c;
    }
  }
  parts.push(current);

  const out: ReplyAddress[] = [];
  for (const raw of parts) {
    const part = raw.trim();
    if (!part) continue;
    const open = part.lastIndexOf("<");
    const close = part.lastIndexOf(">");
    let address: string;
    let name: string | null = null;
    if (open >= 0 && close > open) {
      address = part.slice(open + 1, close).trim();
      name = part.slice(0, open).trim() || null;
    } else {
      address = part;
    }
    address = address.replace(/^mailto:/i, "").replace(/\s+/g, "");
    if (!address.includes("@")) continue;
    if (name) {
      name = name.startsWith('"') && name.endsWith('"') && name.length >= 2
        ? name.slice(1, -1).replace(/\\(.)/g, "$1")
        : name;
      name = decodeWords(name).trim() || null;
    }
    out.push({ name, address });
  }
  return out;
}

/** Unique by address (case-insensitive), first wins, a later display name fills a missing one. */
function dedupe(list: ReplyAddress[]): ReplyAddress[] {
  const seen = new Map<string, ReplyAddress>();
  for (const a of list) {
    const k = key(a.address);
    if (!k) continue;
    const had = seen.get(k);
    if (!had) seen.set(k, { name: a.name?.trim() || null, address: a.address.trim() });
    else if (!had.name && a.name?.trim()) had.name = a.name.trim();
  }
  return [...seen.values()];
}

/**
 * Who a reply goes to, the way Gmail, Thunderbird, Outlook and Apple Mail do it:
 *
 * - from someone else: To = Reply-To when the message has one, else From;
 * - from one of `myAddresses` (a message you sent): To = its To without your
 *   own addresses; with nothing left, its Reply-To without your addresses (a
 *   website form that mails you from your own address with the visitor as
 *   Reply-To), and only a true note to self goes back to you;
 * - Reply all: Cc = the original To and Cc without the chosen To and without
 *   any of your addresses (for your own message: its Cc).
 *
 * Addresses are unique case-insensitively and keep their display names.
 */
export function replyRecipients(
  message: ReplyRecipientSource,
  myAddresses: Iterable<string>,
  { all = false }: { all?: boolean } = {},
): ReplyRecipients {
  const mine = new Set([...myAddresses].map(key).filter(Boolean));
  const isMine = (a: ReplyAddress) => mine.has(key(a.address));
  const sender: ReplyAddress = { name: message.from_name || null, address: message.from_address };

  const replyTo = parseAddressList(message.raw_headers ? extractHeader(message.raw_headers, "Reply-To") : null);
  let to: ReplyAddress[];
  if (mine.has(key(message.from_address))) {
    to = dedupe(message.to_addresses.filter((a) => !isMine(a)));
    if (to.length === 0) to = dedupe(replyTo.filter((a) => !isMine(a)));
    if (to.length === 0) to = [sender];
  } else {
    to = dedupe(replyTo.length > 0 ? replyTo : [sender]);
  }
  if (!all) return { to, cc: [] };

  const chosen = new Set(to.map((a) => key(a.address)));
  const cc = dedupe(
    [...message.to_addresses, ...message.cc_addresses].filter((a) => !isMine(a) && !chosen.has(key(a.address))),
  );
  return { to, cc };
}

/**
 * Addresses for the compose fields, which are split on commas: "Name <a@x>"
 * when the name is safe there, else the bare address.
 */
export function formatRecipients(list: ReplyAddress[]): string {
  return list
    .map(({ name, address }) => {
      const n = name?.trim();
      if (!n || /[,;"\\<>\r\n]/.test(n) || key(n) === key(address)) return address;
      // Atext and spaces need no quotes; dots, colons and the like do.
      return /^[\p{L}\p{N}\s!#$%&'*+\-/=?^_`{|}~]+$/u.test(n) ? `${n} <${address}>` : `"${n}" <${address}>`;
    })
    .join(", ");
}

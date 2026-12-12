/**
 * Bridge special messages (the server marks them, backend matrix/special.rs): contact cards from
 * vCards, and who counts as the sender of a run of messages.
 */
import type { ChatMessage } from "@/types/chat";
import type { ContactEntry, ContactInput, PostalAddress } from "@/types/contact";

/** Largest vCard file read for a contact card (bytes). */
export const MAX_VCARD = 64 * 1024;
/** Contacts shown from one file at most. */
const MAX_CARDS = 10;

/** A contact from a vCard: what the card shows and "Add to contacts" saves. */
export interface VCardContact {
  name: string;
  phones: ContactEntry[];
  emails: ContactEntry[];
  company: string;
  /** NOTE, BDAY (`YYYY-MM-DD` or `--MM-DD`) and ADR: read for the contact form; absent when the card has none. */
  notes?: string;
  birthday?: string;
  addresses?: PostalAddress[];
}

/** vCard TYPE values Rave's contacts know (types/contact EntryKind). */
const KNOWN_TYPES = new Set(["home", "work", "cell", "main", "fax", "pager"]);

function unescape(v: string): string {
  return v.replace(/\\([nN,;:\\])/g, (_, c: string) => (c === "n" || c === "N" ? "\n" : c));
}

/** A vCard BDAY as the contact form keeps it: `YYYY-MM-DD`, `--MM-DD`, or "" when not a date. */
function vcardBirthday(v: string): string {
  const s = v.trim().replace(/T.*$/, "");
  let m = s.match(/^(\d{4})-?(\d{2})-?(\d{2})$/);
  if (m) return `${m[1]}-${m[2]}-${m[3]}`;
  m = s.match(/^--(\d{2})-?(\d{2})$/);
  return m ? `--${m[1]}-${m[2]}` : "";
}

/** The vCard's contacts (most `max`, by default {@link MAX_CARDS}); those without a name, number or address left out. */
export function parseVCards(text: string, max = MAX_CARDS): VCardContact[] {
  // Folded lines (RFC 6350 3.2) go back together.
  const lines = text.replace(/\r\n|\r/g, "\n").replace(/\n[ \t]/g, "").split("\n");
  const out: VCardContact[] = [];
  let cur: (VCardContact & { n: string }) | null = null;
  for (const line of lines) {
    const colon = line.indexOf(":");
    if (colon < 0) continue;
    const head = line.slice(0, colon);
    const value = line.slice(colon + 1).trim();
    const [rawName, ...params] = head.split(";");
    // `item1.TEL` → TEL
    const prop = rawName.replace(/^[^.]*\./, "").toUpperCase();
    if (prop === "BEGIN" && value.toUpperCase() === "VCARD") {
      cur = { name: "", n: "", phones: [], emails: [], company: "" };
      continue;
    }
    if (!cur) continue;
    if (prop === "END" && value.toUpperCase() === "VCARD") {
      const name = cur.name || cur.n;
      if (name || cur.phones.length || cur.emails.length) {
        const { phones, emails, company, notes, birthday, addresses } = cur;
        out.push({ name, phones, emails, company, ...(notes ? { notes } : {}), ...(birthday ? { birthday } : {}), ...(addresses ? { addresses } : {}) });
      }
      cur = null;
      if (out.length >= max) break;
      continue;
    }
    const types = params
      .flatMap((p) => {
        const [k, v] = p.includes("=") ? p.split("=", 2) : ["TYPE", p];
        return k.toUpperCase() === "TYPE" ? v.split(",") : [];
      })
      .map((t) => t.replace(/"/g, "").trim().toLowerCase())
      .map((t) => (t === "mobile" || t === "iphone" ? "cell" : t))
      .filter((t) => KNOWN_TYPES.has(t));
    switch (prop) {
      case "FN":
        cur.name = unescape(value).trim();
        break;
      case "N": {
        // family;given;additional;prefix;suffix
        const [family = "", given = "", additional = ""] = value.split(/(?<!\\);/).map(unescape);
        cur.n = [given, additional, family].map((s) => s.trim()).filter(Boolean).join(" ");
        break;
      }
      case "TEL": {
        const v = unescape(value).replace(/^tel:/i, "").trim();
        if (v && cur.phones.length < 10) cur.phones.push({ types, value: v });
        break;
      }
      case "EMAIL": {
        const v = unescape(value).replace(/^mailto:/i, "").trim();
        if (v && cur.emails.length < 10) cur.emails.push({ types, value: v });
        break;
      }
      case "ORG":
        cur.company = unescape(value.split(/(?<!\\);/)[0] ?? "").trim();
        break;
      case "NOTE": {
        const v = unescape(value).trim();
        if (v) cur.notes = cur.notes ? `${cur.notes}\n${v}` : v;
        break;
      }
      case "BDAY": {
        const v = vcardBirthday(value);
        if (v) cur.birthday = v;
        break;
      }
      case "ADR": {
        // pobox;extended;street;city;region;postal code;country
        const [pobox = "", ext = "", street = "", city = "", region = "", postal = "", country = ""] = value.split(/(?<!\\);/).map((p) => unescape(p).trim());
        const lines = [street, ext, pobox].filter(Boolean).join("\n");
        const a = { types, street: lines, city, region, postal_code: postal, country };
        if ([lines, city, region, postal, country].some(Boolean) && (cur.addresses?.length ?? 0) < 10) cur.addresses = [...(cur.addresses ?? []), a];
        break;
      }
    }
  }
  return out;
}

/** What "Add to contacts" saves for a card. */
export function contactInput(c: VCardContact): ContactInput {
  const [first, ...rest] = c.emails;
  return {
    name: c.name,
    email: first?.value ?? "",
    email_kind: first ? { types: first.types } : undefined,
    emails: rest,
    phones: c.phones,
    company: c.company || undefined,
    ...(c.notes ? { notes: c.notes } : {}),
    ...(c.birthday ? { birthday: c.birthday } : {}),
    ...(c.addresses?.length ? { addresses: c.addresses } : {}),
  };
}

/** The name a contact card's file stands for ("Anna.vcf" → "Anna"). */
export function vcardFileName(filename: string | null | undefined): string {
  return (filename ?? "").replace(/\.vcf$/i, "").trim();
}

/**
 * Who a run of messages is from: the sender, and a bot's or webhook's own profile (Slack) when the
 * message has one, so two bots behind the same bridge user start runs of their own.
 */
export function runSender(m: Pick<ChatMessage, "sender" | "profile_id">): string {
  return m.profile_id ? `${m.sender}\u0000${m.profile_id}` : m.sender;
}

/** Whether a message shows as a bridge's special content (components/chat/ChatSpecial: SpecialContent). */
export function isSpecial(m: Pick<ChatMessage, "kind" | "poll" | "contact">): boolean {
  switch (m.kind) {
    case "call":
    case "waiting":
    case "unsupported":
    case "view_once":
      return true;
    case "poll":
      return !!m.poll;
    case "media":
      return !!m.contact;
    default:
      return false;
  }
}

/** Whether a run of one sender's messages ends before `m` (another sender or bot, or a system line between). */
export function sameRun(prev: ChatMessage | undefined, m: ChatMessage): boolean {
  return !!prev && prev.kind !== "system" && runSender(prev) === runSender(m);
}

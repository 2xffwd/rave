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

/** Whether a property's parameters say its value is quoted-printable (vCard 2.1: `ENCODING=QUOTED-PRINTABLE`, or bare). */
const isQuotedPrintable = (head: string) => /;(?:ENCODING=)?QUOTED-PRINTABLE(?:;|$)/i.test(head);

/**
 * A quoted-printable value (vCard 2.1, as Android and Samsung write names with
 * letters outside ASCII: `=C3=85sa` → Åsa) in its `CHARSET` (UTF-8 when not
 * given or not known).
 */
function decodeQuotedPrintable(value: string, head: string): string {
  const bytes: number[] = [];
  for (let i = 0; i < value.length; i++) {
    const hex = value[i] === "=" ? value.slice(i + 1, i + 3) : "";
    if (/^[0-9A-Fa-f]{2}$/.test(hex)) {
      bytes.push(parseInt(hex, 16));
      i += 2;
    } else {
      for (const b of new TextEncoder().encode(value[i])) bytes.push(b);
    }
  }
  const charset = /;CHARSET=([^;:]+)/i.exec(head)?.[1]?.replace(/"/g, "").trim() || "utf-8";
  try {
    return new TextDecoder(charset).decode(new Uint8Array(bytes));
  } catch {
    return new TextDecoder("utf-8").decode(new Uint8Array(bytes));
  }
}

/**
 * Logical lines: folded lines (RFC 6350 3.2) back together, and the soft
 * line breaks of quoted-printable values (vCard 2.1: a line ending in `=`
 * goes on on the next).
 */
function contentLines(text: string): string[] {
  const out: string[] = [];
  for (const raw of text.replace(/\r\n|\r/g, "\n").split("\n")) {
    const last = out.length - 1;
    if (last >= 0 && /^[ \t]/.test(raw)) out[last] += raw.slice(1);
    else if (last >= 0 && out[last].endsWith("=") && isQuotedPrintable(out[last].slice(0, Math.max(0, out[last].indexOf(":")))))
      out[last] = out[last].slice(0, -1) + raw;
    else out.push(raw);
  }
  return out;
}

/** The vCard's contacts (most `max`, by default {@link MAX_CARDS}); those without a name, number or address left out. */
export function parseVCards(text: string, max = MAX_CARDS): VCardContact[] {
  const lines = contentLines(text);
  const out: VCardContact[] = [];
  let cur: (VCardContact & { n: string }) | null = null;
  for (const line of lines) {
    const colon = line.indexOf(":");
    if (colon < 0) continue;
    const head = line.slice(0, colon);
    const rawValue = line.slice(colon + 1);
    const value = (isQuotedPrintable(head) ? decodeQuotedPrintable(rawValue, head) : rawValue).trim();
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

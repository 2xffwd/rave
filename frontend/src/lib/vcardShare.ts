/**
 * Contacts shared to Rave: a vCard (one card or several) from the phone's
 * contacts app arrives through the share target (the PWA's service worker or
 * the Android app) like any other share. When everything shared is contact
 * cards, it goes to Contacts (the form prefilled, or an import preview)
 * instead of into a new message.
 */

import { parseVCards, type VCardContact } from "@/lib/chatSpecial";

/** Most cards read from one share (a whole address book exported is imported on the server instead). */
export const MAX_SHARED_CARDS = 500;
/** Largest vCard share read (bytes). */
export const MAX_SHARED_VCARD = 5 * 1024 * 1024;

const VCARD_TYPES = new Set(["text/vcard", "text/x-vcard", "text/directory", "text/x-vcalendar-contact"]);

/** Whether a file is a contact card (vCard), by its type or, without a useful type, its name. */
export function isVcardFile(file: Pick<File, "name" | "type">): boolean {
  const type = (file.type || "").toLowerCase().split(";")[0].trim();
  if (VCARD_TYPES.has(type)) return true;
  return /\.(vcf|vcard)$/i.test(file.name || "");
}

/** Whether text is a vCard (as some apps share a contact: as text). */
export function isVcardText(text: string): boolean {
  return /^\s*BEGIN:VCARD/i.test(text);
}

/** Contacts shared to Rave: the cards read from it, and the vCard text itself (for an import of many). */
export interface SharedContacts {
  cards: VCardContact[];
  vcf: string;
}

/**
 * The vCard text of a share that is contacts only (every file a vCard, or no
 * files and the text a vCard), or null for any other share (it goes to mail).
 */
export async function vcardOfShare(share: { text: string; files: File[] }): Promise<string | null> {
  if (share.files.length > 0) {
    if (!share.files.every(isVcardFile)) return null;
    if (share.files.reduce((n, f) => n + f.size, 0) > MAX_SHARED_VCARD) return null;
    const parts = await Promise.all(share.files.map((f) => f.text()));
    return parts.map((p) => p.trim()).filter(Boolean).join("\r\n");
  }
  return isVcardText(share.text) ? share.text.trim() : null;
}

/** The contacts in shared vCard text (none: not a contact card Rave can read). */
export function sharedContactsOf(vcf: string): SharedContacts {
  return { cards: parseVCards(vcf, MAX_SHARED_CARDS), vcf };
}

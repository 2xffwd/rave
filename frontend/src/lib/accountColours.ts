/**
 * Account colours (issue #85): a small dot on message rows where a list mixes
 * mail of several accounts (the inbox with connected accounts delivering into
 * it), so each row shows at a glance which account the mail came to.
 *
 * Each connected account has a setting (`colour` in GET /api/fetch-accounts), and so does
 * the mailbox's own mail (display preference `mailbox_colour`): "auto", "none"
 * (no dot) or one of the named colours, the calendar's (calendarUtils
 * `EVENT_COLORS`), whose -500 shades read on light and dark backgrounds.
 */

/**
 * The named colours, in the order automatic colours are handed out (backend
 * `fetch_accounts::colour::NAMED`). Orange last: it is close to the default
 * palette's accent, which marks unread mail.
 */
export const ACCOUNT_COLOURS = ["blue", "green", "purple", "teal", "pink", "yellow", "red", "orange"] as const;

export type AccountColour = (typeof ACCOUNT_COLOURS)[number];
export type AccountColourSetting = "auto" | "none" | AccountColour;

/** The key of the mailbox's own mail among the sources (as the inbox's per-account entries call it). */
export const MAILBOX_SOURCE = "direct";

/** The dot's class per colour (the calendar's dots). */
export const ACCOUNT_DOT_CLASS: Record<AccountColour, string> = {
  blue: "bg-blue-500",
  green: "bg-green-500",
  purple: "bg-purple-500",
  teal: "bg-teal-500",
  pink: "bg-pink-500",
  yellow: "bg-yellow-500",
  red: "bg-red-500",
  orange: "bg-orange-500",
};

/** A stored or sent setting as one this version knows ("auto" for anything else). */
export function colourSetting(value: string | null | undefined): AccountColourSetting {
  if (value === "none" || (ACCOUNT_COLOURS as readonly string[]).includes(value ?? "")) return value as AccountColourSetting;
  return "auto";
}

/**
 * Each source's colour (null: no dot). `sources` in a stable order: the
 * connected accounts by id, then the mailbox. A colour picked for a source is
 * its own. An automatic one takes the palette's colour at its place in the
 * list, or when that one is picked for another account or already handed
 * out, the next free one after it; so no two accounts share a colour while
 * the palette lasts, and picking a colour for one account leaves the others'
 * as they were unless it takes theirs. With more accounts than colours, the
 * rest get the colour at their place again.
 */
export function assignAccountColours(
  sources: readonly { key: string; colour: string | null | undefined }[],
): Map<string, AccountColour | null> {
  const out = new Map<string, AccountColour | null>();
  const used = new Set<AccountColour>();
  for (const s of sources) {
    const c = colourSetting(s.colour);
    if (c !== "auto" && c !== "none") used.add(c);
  }
  const n = ACCOUNT_COLOURS.length;
  sources.forEach((s, place) => {
    const c = colourSetting(s.colour);
    if (c === "none") out.set(s.key, null);
    else if (c !== "auto") out.set(s.key, c);
    else {
      let pick: AccountColour = ACCOUNT_COLOURS[place % n];
      for (let i = 0; i < n; i++) {
        const candidate = ACCOUNT_COLOURS[(place + i) % n];
        if (!used.has(candidate)) {
          pick = candidate;
          break;
        }
      }
      used.add(pick);
      out.set(s.key, pick);
    }
  });
  return out;
}

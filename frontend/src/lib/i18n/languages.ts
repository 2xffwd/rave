/**
 * The languages Rave is translated into, and how the one to show is chosen.
 *
 * The setting (display_preferences.language) is "auto" or one of LOCALES.
 * "auto" follows the browser (navigator.languages): the first of its languages
 * that Rave has, else English. To add a language, add it here, add its
 * messages file (src/messages/<code>.json) to lib/i18n/messages.ts, and add the
 * code to LANGUAGES in backend/src/db/display_preferences.rs. See
 * docs/translating.md.
 */

export const LOCALES = ["en", "sv", "da", "de", "es", "fi", "fr", "it", "nb", "nl", "pt", "ru"] as const;
export type Locale = (typeof LOCALES)[number];
export type LanguagePref = "auto" | Locale;

export const DEFAULT_LOCALE: Locale = "en";

export interface LanguageInfo {
  /** The language's own name, shown in the language picker. */
  name: string;
  /** Locale used for dates and numbers when the browser's own region does not
   *  match the language (e.g. an English browser with Swedish chosen). */
  formatTag: string;
  /** Locale for the ISO date format (2026-12-03 14:00), keeping this
   *  language's month and weekday names. */
  isoTag: string;
}

export const LANGUAGES: Record<Locale, LanguageInfo> = {
  en: { name: "English", formatTag: "en-US", isoTag: "en-SE" },
  sv: { name: "Svenska", formatTag: "sv-SE", isoTag: "sv-SE" },
  da: { name: "Dansk", formatTag: "da-DK", isoTag: "da-DK" },
  de: { name: "Deutsch", formatTag: "de-DE", isoTag: "de-SE" },
  es: { name: "Español", formatTag: "es-ES", isoTag: "es-SE" },
  fi: { name: "Suomi", formatTag: "fi-FI", isoTag: "fi-SE" },
  fr: { name: "Français", formatTag: "fr-FR", isoTag: "fr-SE" },
  it: { name: "Italiano", formatTag: "it-IT", isoTag: "it-SE" },
  nb: { name: "Norsk (bokmål)", formatTag: "nb-NO", isoTag: "nb-SE" },
  nl: { name: "Nederlands", formatTag: "nl-NL", isoTag: "nl-SE" },
  pt: { name: "Português (Brasil)", formatTag: "pt-BR", isoTag: "pt-SE" },
  ru: { name: "Русский", formatTag: "ru-RU", isoTag: "ru-SE" },
};

/** Browser language codes that mean one of LOCALES (Norwegian "no"/"nn" → Bokmål). */
export const LOCALE_ALIASES: Record<string, Locale> = { no: "nb", nn: "nb" };

/** localStorage copy of the setting, read before the first paint. */
export const LANGUAGE_STORAGE_KEY = "rav-language";

export function isLocale(value: unknown): value is Locale {
  return typeof value === "string" && (LOCALES as readonly string[]).includes(value);
}

export function isLanguagePref(value: unknown): value is LanguagePref {
  return value === "auto" || isLocale(value);
}

/** The browser's preferred languages (empty on the server). */
export function browserLanguages(): readonly string[] {
  if (typeof navigator === "undefined") return [];
  if (navigator.languages?.length) return navigator.languages;
  return navigator.language ? [navigator.language] : [];
}

const primary = (tag: string) => {
  const code = tag.toLowerCase().split(/[-_]/)[0];
  return LOCALE_ALIASES[code] ?? code;
};

/** The first of the browser's languages that Rave has, else English. */
export function detectLocale(languages: readonly string[] = browserLanguages()): Locale {
  for (const tag of languages) {
    const code = primary(tag);
    if (isLocale(code)) return code;
  }
  return DEFAULT_LOCALE;
}

/** The language to show for a setting ("auto", a locale, or junk = auto). */
export function resolveLocale(pref: string | null | undefined, languages?: readonly string[]): Locale {
  return isLocale(pref) ? pref : detectLocale(languages);
}

/**
 * The locale dates and numbers are formatted with: the browser's own tag when
 * it is in the shown language (en-GB keeps its day/month order), else the
 * language's default (sv-SE: 24-hour clock, decimal comma).
 */
export function formatTagFor(locale: Locale, languages: readonly string[] = browserLanguages()): string {
  const own = languages.find((tag) => primary(tag) === locale);
  if (own) {
    try {
      return Intl.getCanonicalLocales(own)[0] ?? LANGUAGES[locale].formatTag;
    } catch {
      // A malformed tag: use the language's default.
    }
  }
  return LANGUAGES[locale].formatTag;
}

export function getStoredLanguagePref(): LanguagePref {
  try {
    const v = localStorage.getItem(LANGUAGE_STORAGE_KEY);
    return isLanguagePref(v) ? v : "auto";
  } catch {
    return "auto";
  }
}

export function storeLanguagePref(pref: LanguagePref): void {
  try {
    if (pref === "auto") localStorage.removeItem(LANGUAGE_STORAGE_KEY);
    else localStorage.setItem(LANGUAGE_STORAGE_KEY, pref);
  } catch {
    // Not remembered on this device; the account's setting still applies.
  }
}

/**
 * Inline script for <head>: sets <html lang> from the saved setting (or the
 * browser) before the first paint. Kept in step with resolveLocale.
 */
export const LANGUAGE_BOOT_SCRIPT = `(function(){try{var s=${JSON.stringify(LOCALES)};var a=${JSON.stringify(LOCALE_ALIASES)};var p=localStorage.getItem("${LANGUAGE_STORAGE_KEY}");var l=s.indexOf(p)>=0?p:null;if(!l){var n=navigator.languages&&navigator.languages.length?navigator.languages:[navigator.language||""];for(var i=0;i<n.length&&!l;i++){var c=String(n[i]).toLowerCase().split(/[-_]/)[0];c=a[c]||c;if(s.indexOf(c)>=0)l=c;}}document.documentElement.lang=l||"${DEFAULT_LOCALE}";}catch(e){}})();`;

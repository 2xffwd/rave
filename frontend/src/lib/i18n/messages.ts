import en from "@/messages/en.json";
import type { Locale } from "./languages";

/** The shape of every messages file: English is the source. */
export type Messages = typeof en;

export const EN_MESSAGES: Messages = en;

/**
 * Loaders for the other languages: each is its own chunk, fetched only when
 * that language is shown. English is in the main bundle as the fallback.
 */
const LOADERS: Record<Exclude<Locale, "en">, () => Promise<{ default: unknown }>> = {
  sv: () => import("@/messages/sv.json"),
  da: () => import("@/messages/da.json"),
  de: () => import("@/messages/de.json"),
  es: () => import("@/messages/es.json"),
  fi: () => import("@/messages/fi.json"),
  fr: () => import("@/messages/fr.json"),
  it: () => import("@/messages/it.json"),
  nb: () => import("@/messages/nb.json"),
  nl: () => import("@/messages/nl.json"),
  pt: () => import("@/messages/pt.json"),
  ru: () => import("@/messages/ru.json"),
};

type Tree = { [key: string]: string | Tree };

/** `over` on top of `base`: a message missing from a translation stays English. */
export function withFallback(base: Tree, over: Tree): Tree {
  const out: Tree = { ...base };
  for (const [key, value] of Object.entries(over)) {
    const b = base[key];
    out[key] = typeof value === "object" && typeof b === "object" ? withFallback(b, value) : value;
  }
  return out;
}

const cache = new Map<Locale, Messages>([["en", en]]);

export function cachedMessages(locale: Locale): Messages | undefined {
  return cache.get(locale);
}

export async function loadMessages(locale: Locale): Promise<Messages> {
  const hit = cache.get(locale);
  if (hit) return hit;
  const mod = await LOADERS[locale as Exclude<Locale, "en">]();
  const messages = withFallback(en as unknown as Tree, mod.default as Tree) as unknown as Messages;
  cache.set(locale, messages);
  return messages;
}

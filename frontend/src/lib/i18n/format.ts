/**
 * Dates, times, numbers and sizes in the language shown. Dates and times also
 * follow the date format setting. Plain functions, so they work in helpers and
 * hooks too; a component that uses them re-renders on a language change as
 * long as it also calls useTranslations/useLocale (or a parent passes new props).
 */
import { appLocale } from "@/lib/dateLocale";
import { formatTag, translate } from "./runtime";

/** 1234.5 → "1,234.5" / "1 234,5". */
export function formatNumber(n: number, options?: Intl.NumberFormatOptions): string {
  return new Intl.NumberFormat(formatTag("browser"), options).format(n);
}

const UNITS = ["kilobyte", "megabyte", "gigabyte", "terabyte"] as const;

/**
 * Bytes as "512 B", "3.4 kB", "1.2 GB" ("3,4 kB" in Swedish). `digits` is
 * the number of decimals (always shown), or one per unit: [kB, MB, GB, TB].
 */
export function formatFileSize(bytes: number, digits: number | readonly number[] = 1): string {
  if (!Number.isFinite(bytes) || bytes < 1024) return `${formatNumber(Math.max(0, Math.round(bytes || 0)))} B`;
  let value = bytes / 1024;
  let unit = 0;
  while (value >= 1024 && unit < UNITS.length - 1) {
    value /= 1024;
    unit++;
  }
  const d = typeof digits === "number" ? digits : (digits[unit] ?? 1);
  return formatNumber(value, {
    style: "unit",
    unit: UNITS[unit],
    unitDisplay: "short",
    minimumFractionDigits: d,
    maximumFractionDigits: d,
  });
}

const sameDay = (a: Date, b: Date) =>
  a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate();

/** The clock time: "2:05 PM" / "14:05". */
export function formatTime(date: Date): string {
  return date.toLocaleTimeString(appLocale(), { hour: "numeric", minute: "2-digit" });
}

/**
 * A message's date in a list: the time today, weekday and time this week,
 * day and month this year, else the full short date.
 */
export function formatListDate(value: string | Date, now: Date = new Date()): string {
  const date = typeof value === "string" ? new Date(value) : value;
  if (isNaN(date.getTime())) return typeof value === "string" ? value : "";
  const time = formatTime(date);
  if (sameDay(date, now)) return time;
  const daysDiff = Math.floor((now.getTime() - date.getTime()) / 86_400_000);
  const locale = appLocale();
  if (daysDiff < 7 && daysDiff >= 0) return `${date.toLocaleDateString(locale, { weekday: "short" })} ${time}`;
  if (date.getFullYear() === now.getFullYear()) {
    return `${date.toLocaleDateString(locale, { month: "short", day: "numeric" })} ${time}`;
  }
  return `${date.toLocaleDateString(locale, { month: "2-digit", day: "2-digit", year: "2-digit" })} ${time}`;
}

/**
 * A message's date in the compact list, one short form per row so the column
 * stays even: the time today, day and month this year, else the short date.
 */
export function formatCompactListDate(value: string | Date, now: Date = new Date()): string {
  const date = typeof value === "string" ? new Date(value) : value;
  if (isNaN(date.getTime())) return typeof value === "string" ? value : "";
  if (sameDay(date, now)) return formatTime(date);
  const locale = appLocale();
  if (date.getFullYear() === now.getFullYear()) {
    return date.toLocaleDateString(locale, { month: "short", day: "numeric" });
  }
  return date.toLocaleDateString(locale, { month: "2-digit", day: "2-digit", year: "2-digit" });
}

/** "Today", "Yesterday", "Tomorrow", or the date (weekday, day, month). */
export function formatDayLabel(date: Date, now: Date = new Date()): string {
  const t = translate("time");
  if (sameDay(date, now)) return t("today");
  const y = new Date(now);
  y.setDate(y.getDate() - 1);
  if (sameDay(date, y)) return t("yesterday");
  const tm = new Date(now);
  tm.setDate(tm.getDate() + 1);
  if (sameDay(date, tm)) return t("tomorrow");
  return date.toLocaleDateString(appLocale(), {
    weekday: "long",
    day: "numeric",
    month: "long",
    ...(date.getFullYear() !== now.getFullYear() && { year: "numeric" }),
  });
}

/**
 * "Just now", "5 minutes ago", "3 hours ago", "Yesterday", else the date and
 * time. `style: "short"` gives "5 min ago".
 */
export function formatRelative(
  value: string | Date | number,
  { now = new Date(), style = "long" }: { now?: Date; style?: "long" | "short" } = {},
): string {
  const date = value instanceof Date ? value : new Date(value);
  if (isNaN(date.getTime())) return typeof value === "string" ? value : "";
  const locale = appLocale();
  const rtf = new Intl.RelativeTimeFormat(locale, { numeric: "auto" });
  const minutes = Math.floor((now.getTime() - date.getTime()) / 60_000);
  if (minutes < 1) return translate("time")("justNow");
  const hours = Math.floor(minutes / 60);
  if (style === "short" && hours < 24) {
    const t = translate("time");
    return minutes < 60 ? t("minutesAgoShort", { count: minutes }) : t("hoursAgoShort", { count: hours });
  }
  if (minutes < 60) return rtf.format(-minutes, "minute");
  if (hours < 24) return rtf.format(-hours, "hour");
  const y = new Date(now);
  y.setDate(y.getDate() - 1);
  if (sameDay(date, y)) return translate("time")("yesterday");
  return formatDateTime(date);
}

/** A date and time: "Dec 3, 2026, 2:05 PM" / "3 dec. 2026 14:05" / ISO. */
export function formatDateTime(value: string | Date | number): string {
  const date = value instanceof Date ? value : new Date(value);
  return date.toLocaleString(appLocale(), { dateStyle: "medium", timeStyle: "short" });
}

/** A date: "Dec 3, 2026" / "3 dec. 2026" / "2026-12-03". */
export function formatDate(value: string | Date | number): string {
  const date = value instanceof Date ? value : new Date(value);
  return date.toLocaleDateString(appLocale(), { dateStyle: "medium" });
}

/** The first letter in upper case, for a date that starts a heading ("december 2026" → "December 2026"). */
export function capitalizeFirst(text: string): string {
  return text ? text.charAt(0).toLocaleUpperCase(appLocale()) + text.slice(1) : text;
}

/**
 * The clock time of a calendar event: "2:05 PM" / "14:05". `hour24` forces a
 * 24-hour clock (the calendar's time format setting); otherwise the language
 * (and region) decides.
 */
export function formatClock(date: Date, hour24 = false): string {
  return date.toLocaleTimeString(appLocale(), {
    hour: "numeric",
    minute: "2-digit",
    ...(hour24 && { hourCycle: "h23" }),
  });
}

/** Ways the calendar writes a date. */
export type CalendarDateStyle =
  /** "December 2026" / "december 2026" */
  | "monthYear"
  /** "Dec 4" / "4 dec." */
  | "dayMonth"
  /** "December 4" / "4 december" */
  | "dayMonthLong"
  /** "Fri, Dec 4" / "fre 4 dec." */
  | "weekdayDayMonth"
  /** "Friday, December 4" / "fredag 4 december" */
  | "weekdayDayMonthLong"
  /** "Friday, December 4, 2026" / "fredag 4 december 2026" */
  | "full";

const CALENDAR_DATE: Record<CalendarDateStyle, Intl.DateTimeFormatOptions> = {
  monthYear: { month: "long", year: "numeric" },
  dayMonth: { month: "short", day: "numeric" },
  dayMonthLong: { month: "long", day: "numeric" },
  weekdayDayMonth: { weekday: "short", month: "short", day: "numeric" },
  weekdayDayMonthLong: { weekday: "long", month: "long", day: "numeric" },
  full: { weekday: "long", month: "long", day: "numeric", year: "numeric" },
};

/** A date in the calendar, in the language shown (see CalendarDateStyle). */
export function formatCalendarDate(date: Date, style: CalendarDateStyle): string {
  return date.toLocaleDateString(appLocale(), CALENDAR_DATE[style]);
}

/**
 * Two dates as a range, the shared parts written once: "Dec 4 – 6" /
 * "4–6 dec.", "Dec 30, 2026 – Jan 1, 2027" / "30 dec. 2026–1 jan. 2027".
 */
export function formatDateRange(start: Date, end: Date, style: "dayMonth" | "weekdayDayMonth" = "dayMonth"): string {
  return new Intl.DateTimeFormat(appLocale(), CALENDAR_DATE[style]).formatRange(start, end);
}

/** A weekday by number (0 = Sunday … 6 = Saturday): "Mon" / "mån", "Monday" / "måndag". */
export function formatWeekday(day: number, width: "short" | "long" = "short"): string {
  // 2026-01-04 is a Sunday.
  return new Date(2026, 0, 4 + (((day % 7) + 7) % 7)).toLocaleDateString(appLocale(), { weekday: width });
}

/** "Monday, Tuesday and Friday" / "måndag, tisdag och fredag". */
export function formatList(items: readonly string[], type: "conjunction" | "disjunction" = "conjunction"): string {
  return new Intl.ListFormat(appLocale(), { style: "long", type }).format(items);
}

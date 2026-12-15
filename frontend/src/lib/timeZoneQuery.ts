/**
 * The browser's IANA time zone as a `time_zone` query parameter, for the
 * requests whose "fetched today" counts start at local midnight (backend
 * routes/fetch_accounts.rs `start_of_day`). Empty when the browser names
 * none; the server then uses the calendar's saved zone or its own.
 */
export function timeZoneQuery(zone: string | undefined = browserTimeZone()): string {
  return zone ? `?time_zone=${encodeURIComponent(zone)}` : "";
}

function browserTimeZone(): string | undefined {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || undefined;
  } catch {
    return undefined;
  }
}

import { afterEach, describe, expect, it } from "vitest";

import { formatCompactListDate, formatTime } from "@/lib/i18n/format";
import { setTestLocale } from "@/test/intl";

describe("formatCompactListDate", () => {
  const now = new Date(2026, 11, 16, 15, 0);

  afterEach(() => setTestLocale("en"));

  it("shows the time for today", () => {
    const today = new Date(2026, 11, 16, 9, 41);
    expect(formatCompactListDate(today, now)).toBe(formatTime(today));
  });

  it("shows day and month, without the time, for earlier this year", () => {
    setTestLocale("en");
    // Yesterday and earlier this week too: one short form keeps the column even.
    expect(formatCompactListDate(new Date(2026, 11, 15, 23, 59), now)).toBe("Dec 15");
    expect(formatCompactListDate(new Date(2026, 2, 3, 8, 0), now)).toBe("Mar 3");
  });

  it("shows the short date for other years", () => {
    setTestLocale("en");
    expect(formatCompactListDate(new Date(2025, 11, 31, 12, 0), now)).toBe("12/31/25");
  });

  it("leaves an unreadable date as it came", () => {
    expect(formatCompactListDate("not a date", now)).toBe("not a date");
  });
});

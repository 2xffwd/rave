import { afterEach, describe, expect, it, vi } from "vitest";
import { timeZoneQuery } from "../timeZoneQuery";

describe("timeZoneQuery", () => {
  afterEach(() => vi.restoreAllMocks());

  it("encodes the zone", () => {
    expect(timeZoneQuery("America/New_York")).toBe("?time_zone=America%2FNew_York");
    expect(timeZoneQuery("America/Argentina/Buenos_Aires")).toBe("?time_zone=America%2FArgentina%2FBuenos_Aires");
  });

  it("is empty without a zone", () => {
    expect(timeZoneQuery("")).toBe("");
  });

  it("uses the browser's zone by default", () => {
    vi.spyOn(Intl.DateTimeFormat.prototype, "resolvedOptions").mockReturnValue({
      timeZone: "Asia/Tokyo",
    } as Intl.ResolvedDateTimeFormatOptions);
    expect(timeZoneQuery()).toBe("?time_zone=Asia%2FTokyo");
  });
});

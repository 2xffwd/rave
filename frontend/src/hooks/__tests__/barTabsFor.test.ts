import { describe, expect, it } from "vitest";
import { barTabsFor, MAX_BAR_TABS } from "../useDisplayPreferences";

describe("barTabsFor", () => {
  it("keeps five places on a phone", () => {
    expect(barTabsFor(390)).toBe(MAX_BAR_TABS);
    expect(barTabsFor(599)).toBe(5);
  });
  it("gives an unfolded phone or small tablet seven", () => {
    expect(barTabsFor(600)).toBe(7);
    expect(barTabsFor(839)).toBe(7);
  });
  it("gives a wide tablet eight", () => {
    expect(barTabsFor(840)).toBe(8);
    expect(barTabsFor(1200)).toBe(8);
  });
});

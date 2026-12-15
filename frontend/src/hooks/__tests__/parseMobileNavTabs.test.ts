import { describe, expect, it } from "vitest";
import { orderedMobileTabs, parseMobileNavTabs, serializeMobileTabs } from "../useDisplayPreferences";

describe("parseMobileNavTabs", () => {
  it("shows Calendar next to Mail until the user chooses", () => {
    expect(parseMobileNavTabs(null)).toEqual(["calendar"]);
    expect(parseMobileNavTabs(undefined)).toEqual(["calendar"]);
  });

  it("keeps an explicit choice, also no tabs at all", () => {
    expect(parseMobileNavTabs("[]")).toEqual([]);
    expect(parseMobileNavTabs('["contacts"]')).toEqual(["contacts"]);
  });

  it("treats malformed input as no tabs", () => {
    expect(parseMobileNavTabs("{oops")).toEqual([]);
  });
});

describe("orderedMobileTabs", () => {
  const on = { compose: false, files: true };

  it("keeps the products' order for a choice saved before tabs could be ordered", () => {
    expect(orderedMobileTabs('["search","tasks","calendar"]', on)).toEqual(["calendar", "tasks", "search"]);
    expect(orderedMobileTabs(null, on)).toEqual(["calendar"]);
  });

  it("follows an ordered choice (starting with mail), unknown and repeated entries left out", () => {
    expect(orderedMobileTabs('["mail","files","search","calendar","files","nope"]', on)).toEqual(["files", "search", "calendar"]);
  });

  it("puts Compose at its place when it is a tab, otherwise last, and only then", () => {
    expect(orderedMobileTabs('["mail","compose","calendar"]', { compose: true, files: true })).toEqual(["compose", "calendar"]);
    expect(orderedMobileTabs('["mail","calendar"]', { compose: true, files: true })).toEqual(["calendar", "compose"]);
    expect(orderedMobileTabs('["mail","compose","calendar"]', on)).toEqual(["calendar"]);
  });

  it("leaves Files out without Files on the server", () => {
    expect(orderedMobileTabs('["mail","files","compose"]', { compose: true, files: false })).toEqual(["compose"]);
  });

  it("round-trips through serializeMobileTabs", () => {
    const tabs = ["search", "contacts", "calendar"] as const;
    expect(orderedMobileTabs(serializeMobileTabs(tabs), on)).toEqual([...tabs]);
    expect(orderedMobileTabs("{oops", on)).toEqual([]);
    expect(orderedMobileTabs('{"a":1}', on)).toEqual([]);
  });
});

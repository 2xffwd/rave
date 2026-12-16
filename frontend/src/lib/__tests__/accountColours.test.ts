import { describe, expect, it } from "vitest";
import { ACCOUNT_COLOURS, assignAccountColours, colourSetting } from "../accountColours";

const auto = (key: string) => ({ key, colour: "auto" });

describe("account colours", () => {
  it("hands out the palette in order, one colour per account", () => {
    const c = assignAccountColours([auto("a"), auto("b"), auto("direct")]);
    expect([...c.values()]).toEqual(["blue", "green", "purple"]);
  });

  it("is stable: the same accounts get the same colours", () => {
    const sources = [auto("a"), { key: "b", colour: null }, auto("direct")];
    expect([...assignAccountColours(sources)]).toEqual([...assignAccountColours(sources)]);
  });

  it("skips colours picked for other accounts", () => {
    const c = assignAccountColours([auto("a"), { key: "b", colour: "blue" }, auto("direct")]);
    expect(c.get("b")).toBe("blue");
    expect(c.get("a")).toBe("green");
    expect(c.get("direct")).toBe("purple");
  });

  it("picking a colour for one account leaves the others' automatic colours alone", () => {
    const before = assignAccountColours([auto("a"), auto("b"), auto("direct")]);
    const after = assignAccountColours([{ key: "a", colour: "pink" }, auto("b"), auto("direct")]);
    expect(after.get("a")).toBe("pink");
    expect(after.get("b")).toBe(before.get("b"));
    expect(after.get("direct")).toBe(before.get("direct"));
  });

  it("no dot for an account set to none, and it takes no colour", () => {
    const c = assignAccountColours([{ key: "a", colour: "none" }, auto("b")]);
    expect(c.get("a")).toBeNull();
    expect(c.get("b")).toBe("green");
  });

  it("with more accounts than colours, the rest get the colour at their place again", () => {
    const many = Array.from({ length: ACCOUNT_COLOURS.length + 2 }, (_, i) => auto(`a${i}`));
    const c = assignAccountColours(many);
    expect(new Set(c.values()).size).toBe(ACCOUNT_COLOURS.length);
    expect(c.get(`a${ACCOUNT_COLOURS.length}`)).toBe("blue");
  });

  it("reads an unknown or missing setting as automatic", () => {
    expect(colourSetting(undefined)).toBe("auto");
    expect(colourSetting("mauve")).toBe("auto");
    expect(colourSetting("none")).toBe("none");
    expect(colourSetting("teal")).toBe("teal");
  });
});

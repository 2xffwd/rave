import { describe, expect, it } from "vitest";
import { swipeColumn } from "../boardUtils";


describe("swipeColumn", () => {
  const cols = [{ id: "a" }, { id: "b" }, { id: "c" }];
  it("goes to the next column on a left swipe and the previous on a right one", () => {
    expect(swipeColumn(cols, "b", -80, 5)).toBe("c");
    expect(swipeColumn(cols, "b", 80, -5)).toBe("a");
  });
  it("ignores short or mostly vertical moves and the board's ends", () => {
    expect(swipeColumn(cols, "b", -30, 0)).toBeNull();
    expect(swipeColumn(cols, "b", -80, 70)).toBeNull();
    expect(swipeColumn(cols, "c", -80, 0)).toBeNull();
    expect(swipeColumn(cols, "a", 80, 0)).toBeNull();
  });
});

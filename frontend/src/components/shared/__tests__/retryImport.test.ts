import { afterEach, describe, expect, it, vi } from "vitest";
import { retryImport } from "../LazyPanels";

describe("retryImport", () => {
  afterEach(() => vi.useRealTimers());

  it("tries a failed load again after a while until it comes", async () => {
    vi.useFakeTimers();
    const load = vi
      .fn<() => Promise<string>>()
      .mockRejectedValueOnce(new Error("Failed to fetch dynamically imported module"))
      .mockRejectedValueOnce(new Error("502"))
      .mockResolvedValue("panel");
    const p = retryImport(load)();
    await vi.advanceTimersByTimeAsync(1000);
    expect(load).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(2000);
    await expect(p).resolves.toBe("panel");
    expect(load).toHaveBeenCalledTimes(3);
  });

  it("tries at once when the browser is back online", async () => {
    vi.useFakeTimers();
    const load = vi.fn<() => Promise<string>>().mockRejectedValueOnce(new Error("offline")).mockResolvedValue("panel");
    const p = retryImport(load)();
    await vi.advanceTimersByTimeAsync(0);
    window.dispatchEvent(new Event("online"));
    await expect(p).resolves.toBe("panel");
    expect(load).toHaveBeenCalledTimes(2);
  });
});

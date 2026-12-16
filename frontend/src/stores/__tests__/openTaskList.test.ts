import { beforeEach, describe, expect, it, vi } from "vitest";

describe("the open task list", () => {
  beforeEach(() => {
    localStorage.clear();
    vi.resetModules();
  });

  it("is opened again after a reload", async () => {
    const first = await import("@/stores/useUiStore");
    first.useUiStore.getState().setTaskSelection(7, null);
    vi.resetModules();
    const reloaded = await import("@/stores/useUiStore");
    expect(reloaded.useUiStore.getState().taskListId).toBe(7);
  });

  it("starts with none when nothing was open or the stored value is junk", async () => {
    localStorage.setItem("rave.tasks.openList", "nope");
    const { useUiStore } = await import("@/stores/useUiStore");
    expect(useUiStore.getState().taskListId).toBeNull();
  });

  it("is forgotten when the selection is cleared", async () => {
    const { useUiStore } = await import("@/stores/useUiStore");
    useUiStore.getState().setTaskSelection(3, null);
    useUiStore.getState().setTaskSelection(null, null);
    expect(localStorage.getItem("rave.tasks.openList")).toBeNull();
  });
});

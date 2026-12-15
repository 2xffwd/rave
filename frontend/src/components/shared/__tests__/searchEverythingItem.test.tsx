import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@testing-library/react";
import { SearchEverythingItem } from "@/components/shared/TabDrawer";
import { useUiStore } from "@/stores/useUiStore";

describe("SearchEverythingItem", () => {
  it("opens the global search from a phone's menu and closes the menu", () => {
    useUiStore.getState().setGlobalSearchOpen(false);
    const onDone = vi.fn();
    render(<SearchEverythingItem onDone={onDone} />);
    fireEvent.click(screen.getByRole("button", { name: "Search everything" }));
    expect(onDone).toHaveBeenCalledOnce();
    expect(useUiStore.getState().globalSearchOpen).toBe(true);
  });
});

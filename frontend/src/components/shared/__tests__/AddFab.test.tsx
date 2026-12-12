import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

const env = vi.hoisted(() => ({ mobile: true, tabs: ["mail", "contacts"] }));
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => env.mobile }));
vi.mock("../BottomTabBar", () => ({ useBottomTabs: () => env.tabs }));

import { AddFab, addFabVisible } from "../AddFab";

describe("the round ＋ (AddFab)", () => {
  beforeEach(() => {
    env.mobile = true;
    env.tabs = ["mail", "contacts"];
  });

  it("shows only on a phone with nothing over the list and no keyboard up", () => {
    expect(addFabVisible({ isMobile: true, covered: false, keyboardOpen: false })).toBe(true);
    expect(addFabVisible({ isMobile: false, covered: false, keyboardOpen: false })).toBe(false);
    expect(addFabVisible({ isMobile: true, covered: true, keyboardOpen: false })).toBe(false);
    expect(addFabVisible({ isMobile: true, covered: false, keyboardOpen: true })).toBe(false);
  });

  it("sits above the bottom tabs and the gesture bar, and hides while a text field has focus", () => {
    const onClick = vi.fn();
    render(
      <>
        <input aria-label="Name" />
        <input type="checkbox" aria-label="Pick" />
        <AddFab label="New contact" onClick={onClick} />
      </>,
    );
    const fab = screen.getByRole("button", { name: "New contact" });
    expect(fab.style.bottom).toContain("safe-area-inset-bottom");
    expect(fab.style.bottom).toContain("72px");
    fireEvent.click(fab);
    expect(onClick).toHaveBeenCalled();
    act(() => screen.getByLabelText("Name").focus());
    expect(screen.queryByRole("button", { name: "New contact" })).toBeNull();
    // A checkbox brings up no keyboard.
    act(() => screen.getByLabelText("Pick").focus());
    expect(screen.getByRole("button", { name: "New contact" })).toBeDefined();
  });

  it("without bottom tabs sits lower; on a wide screen or covered it is not there", () => {
    env.tabs = ["mail"];
    const { rerender } = render(<AddFab label="New task" onClick={() => {}} />);
    expect(screen.getByRole("button", { name: "New task" }).style.bottom).toContain("16px");
    rerender(<AddFab label="New task" onClick={() => {}} covered />);
    expect(screen.queryByRole("button", { name: "New task" })).toBeNull();
    env.mobile = false;
    rerender(<AddFab label="New task" onClick={() => {}} />);
    expect(screen.queryByRole("button", { name: "New task" })).toBeNull();
  });
});

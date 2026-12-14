import { fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { FilterSuggestionsSettings } from "../FilterSuggestionsSettings";
import type { FilterSuggestionSettings } from "@/types/generated/FilterSuggestionSettings";

const { state, setMutate, undismissMutate } = vi.hoisted(() => ({
  state: { data: undefined as FilterSuggestionSettings | undefined },
  setMutate: vi.fn(),
  undismissMutate: vi.fn(),
}));

vi.mock("@/hooks/useFilterSuggestions", () => ({
  useFilterSuggestionSettings: () => ({ data: state.data }),
  useSetFilterSuggestions: () => ({ mutate: setMutate, isPending: false }),
  useUndismissFilterSuggestion: () => ({ mutate: undismissMutate, isPending: false }),
}));
vi.mock("sonner", () => ({ toast: { error: vi.fn(), success: vi.fn() } }));

describe("FilterSuggestionsSettings", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    state.data = undefined;
  });

  it("waits for the settings", () => {
    const { container } = render(<FilterSuggestionsSettings />);
    expect(container.textContent).toBe("");
  });

  it("turns suggestions off and on", () => {
    state.data = { enabled: true, dismissed: [] };
    const { rerender } = render(<FilterSuggestionsSettings />);
    const toggle = screen.getByRole("switch", { name: "Suggest filters" });
    expect(toggle.getAttribute("aria-checked")).toBe("true");
    expect(screen.getByText("None.")).toBeTruthy();
    fireEvent.click(toggle);
    expect(setMutate).toHaveBeenCalledWith(false, expect.anything());

    state.data = { enabled: false, dismissed: [] };
    rerender(<FilterSuggestionsSettings />);
    fireEvent.click(screen.getByRole("switch", { name: "Suggest filters" }));
    expect(setMutate).toHaveBeenLastCalledWith(true, expect.anything());
  });

  it("lists the senders and domains turned down, each with Undo", () => {
    state.data = {
      enabled: true,
      dismissed: [
        { key: "news@shop.example", at: 1_800_000_000 },
        { key: "corp.example", at: 1_799_000_000 },
      ],
    };
    render(<FilterSuggestionsSettings />);
    const list = screen.getByRole("list", { name: "Not suggested for" });
    const items = within(list).getAllByRole("listitem");
    expect(items).toHaveLength(2);
    expect(within(items[0]).getByText("news@shop.example")).toBeTruthy();
    expect(within(items[1]).getByText("corp.example")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Suggest filters for corp.example again" }));
    expect(undismissMutate).toHaveBeenCalledWith("corp.example", expect.anything());
  });
});

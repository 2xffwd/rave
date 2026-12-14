import { act, fireEvent, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { FilterSuggestionPrompt, FilterSuggestionToast } from "../FilterSuggestionPrompt";
import { offerFilterSuggestion, useFilterSuggestionStore } from "@/stores/useFilterSuggestionStore";
import type { FilterSuggestion } from "@/types/generated/FilterSuggestion";
import type { FilterSource } from "@/lib/filterFromSearch";

const { toasts, toast, dismissMutate, undismissMutate, enableMutate, dialogs } = vi.hoisted(() => {
  const toasts: { render: (id: string) => ReactNode; opts: { id?: string; duration?: number } }[] = [];
  const toast = Object.assign(vi.fn(), {
    custom: vi.fn((render: (id: string) => ReactNode, opts: { id?: string; duration?: number }) => {
      toasts.push({ render, opts });
      return opts.id;
    }),
    dismiss: vi.fn(),
    success: vi.fn(),
    error: vi.fn(),
  });
  return { toasts, toast, dismissMutate: vi.fn(), undismissMutate: vi.fn(), enableMutate: vi.fn(), dialogs: [] as FilterSource[] };
});

vi.mock("sonner", () => ({ toast }));
vi.mock("@/hooks/useTags", () => ({ useTags: () => ({ data: { tags: [{ id: "tag-1", name: "Bills" }] } }) }));
vi.mock("@/hooks/useFilterSuggestions", () => ({
  useDismissFilterSuggestion: () => ({ mutate: dismissMutate }),
  useUndismissFilterSuggestion: () => ({ mutate: undismissMutate }),
  useSetFilterSuggestions: () => ({ mutate: enableMutate }),
}));
vi.mock("../CreateFilterDialog", () => ({
  CreateFilterDialog: ({ source }: { source: FilterSource }) => {
    dialogs.push(source);
    return <div data-testid="filter-dialog">{source.name}</div>;
  },
}));

const SENDER: FilterSuggestion = { key: "news@shop.example", by_domain: false, sender: "news@shop.example", kind: "folder", target: "Receipts", count: 3 };
const DOMAIN: FilterSuggestion = { key: "corp.example", by_domain: true, sender: "b@corp.example", kind: "folder", target: "Work/Kunder &AOQ-", count: 4 };
const TAG: FilterSuggestion = { key: "news@shop.example", by_domain: false, sender: "news@shop.example", kind: "tag", target: "tag-1", count: 3 };

/** Offers the suggestion as a move would, and shows the toast it made. */
function offer(s: FilterSuggestion) {
  render(<FilterSuggestionPrompt />);
  act(() => offerFilterSuggestion(s));
  const shown = toasts.at(-1)!;
  render(<>{shown.render("t1")}</>);
  return shown;
}

describe("FilterSuggestionToast", () => {
  it("says what the user keeps doing: a folder, a tag, a domain", () => {
    const noop = () => {};
    const { rerender } = render(
      <FilterSuggestionToast suggestion={SENDER} onCreate={noop} onNotForSender={noop} onNeverAsk={noop} onClose={noop} />,
    );
    expect(screen.getByText("You often move mail from news@shop.example to Receipts. Create a filter?")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Not for this sender" })).toBeTruthy();
    rerender(<FilterSuggestionToast suggestion={TAG} tagName="Bills" onCreate={noop} onNotForSender={noop} onNeverAsk={noop} onClose={noop} />);
    expect(screen.getByText("You often tag mail from news@shop.example as Bills. Create a filter?")).toBeTruthy();
    rerender(<FilterSuggestionToast suggestion={DOMAIN} onCreate={noop} onNotForSender={noop} onNeverAsk={noop} onClose={noop} />);
    expect(screen.getByText("You often move mail from anyone at corp.example to Work/Kunder ä. Create a filter?")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Not for this domain" })).toBeTruthy();
  });
});

describe("FilterSuggestionPrompt", () => {
  beforeEach(() => {
    toasts.length = 0;
    dialogs.length = 0;
    vi.clearAllMocks();
    useFilterSuggestionStore.setState({ suggestion: null });
  });

  it("shows an answer's suggestion once, as a toast that does not stop the user", () => {
    render(<FilterSuggestionPrompt />);
    act(() => offerFilterSuggestion(undefined));
    expect(toast.custom).not.toHaveBeenCalled();
    act(() => offerFilterSuggestion(SENDER));
    expect(toast.custom).toHaveBeenCalledTimes(1);
    expect(toasts[0].opts.id).toBe("filter-suggestion-news@shop.example");
    expect(toasts[0].opts.duration).toBeGreaterThan(5000);
    expect(useFilterSuggestionStore.getState().suggestion).toBeNull();
  });

  it("Create filter opens the editor with the sender and the move", () => {
    offer(SENDER);
    fireEvent.click(screen.getByRole("button", { name: "Create filter" }));
    expect(toast.dismiss).toHaveBeenCalledWith("t1");
    expect(screen.getByTestId("filter-dialog")).toBeTruthy();
    expect(dialogs.at(-1)).toMatchObject({
      name: "news@shop.example",
      sender: "news@shop.example",
      byDomain: false,
      conditions: [{ field: "from", op: "contains", value: "news@shop.example" }],
      actions: [{ action_type: "move", action_value: "Receipts" }],
    });
  });

  it("Create filter for a domain and a tag", () => {
    offer(DOMAIN);
    fireEvent.click(screen.getByRole("button", { name: "Create filter" }));
    expect(dialogs.at(-1)).toMatchObject({
      sender: "b@corp.example",
      byDomain: true,
      conditions: [{ field: "from", op: "domain_equals", value: "corp.example" }],
    });
    offer(TAG);
    fireEvent.click(screen.getAllByRole("button", { name: "Create filter" }).at(-1)!);
    expect(dialogs.at(-1)!.actions).toEqual([{ action_type: "tag", action_value: "tag-1" }]);
  });

  it("Not for this sender dismisses the sender, with Undo", () => {
    offer(SENDER);
    fireEvent.click(screen.getByRole("button", { name: "Not for this sender" }));
    expect(dismissMutate).toHaveBeenCalledWith("news@shop.example", expect.anything());
    dismissMutate.mock.calls[0][1].onSuccess();
    expect(toast.success).toHaveBeenCalledWith("No more filter suggestions for news@shop.example.", expect.anything());
    toast.success.mock.calls[0][1].action.onClick();
    expect(undismissMutate).toHaveBeenCalledWith("news@shop.example", expect.anything());
  });

  it("Never ask turns suggestions off, with Undo", () => {
    offer(SENDER);
    fireEvent.click(screen.getByRole("button", { name: "Never ask" }));
    expect(enableMutate).toHaveBeenCalledWith(false, expect.anything());
    enableMutate.mock.calls[0][1].onSuccess();
    toast.success.mock.calls[0][1].action.onClick();
    expect(enableMutate).toHaveBeenLastCalledWith(true, expect.anything());
  });
});

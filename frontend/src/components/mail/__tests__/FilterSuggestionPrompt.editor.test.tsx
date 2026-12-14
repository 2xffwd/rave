import { act, render, screen, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { FilterSuggestionPrompt } from "../FilterSuggestionPrompt";
import { offerFilterSuggestion, useFilterSuggestionStore } from "@/stores/useFilterSuggestionStore";
import type { FilterSuggestion } from "@/types/generated/FilterSuggestion";
import { closesOnEscape, expectFocusTrapped, expectNoAxeViolations, openDialog } from "@/test/dialog";

/*
 * Create filter in a suggestion's toast (#89) opens the real filter editor:
 * the shared modal Dialog, with the sender and the move filled in.
 */

const { toasts, toast } = vi.hoisted(() => {
  const toasts: ((id: string) => ReactNode)[] = [];
  const toast = Object.assign(vi.fn(), {
    custom: vi.fn((render: (id: string) => ReactNode) => {
      toasts.push(render);
    }),
    dismiss: vi.fn(),
    success: vi.fn(),
    error: vi.fn(),
    warning: vi.fn(),
  });
  return { toasts, toast };
});

vi.mock("sonner", () => ({ toast }));
vi.mock("@/hooks/useTags", () => ({ useTags: () => ({ data: { tags: [] } }) }));
vi.mock("@/hooks/useFolders", () => ({ useFolders: () => ({ data: { folders: [{ name: "INBOX" }, { name: "Receipts" }] } }) }));
vi.mock("@/hooks/useFilterSuggestions", () => ({
  useDismissFilterSuggestion: () => ({ mutate: vi.fn() }),
  useUndismissFilterSuggestion: () => ({ mutate: vi.fn() }),
  useSetFilterSuggestions: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/hooks/useFilters", () => ({
  useFilters: () => ({ data: { rules: [], source: "local", sieve_push: false }, isLoading: false }),
  useCreateFilter: () => ({ mutate: vi.fn(), isPending: false }),
  useUpdateFilter: () => ({ mutate: vi.fn(), isPending: false }),
}));
vi.mock("@/hooks/useBulkJobs", () => ({
  useMatchingCount: () => ({ data: { count: 3, capped: false }, isFetching: false }),
  useStartBulkJob: () => ({ mutate: vi.fn(), isPending: false }),
}));
vi.mock("@/hooks/useDebouncedValue", () => ({ useDebouncedValue: <T,>(v: T) => v }));

const SENDER: FilterSuggestion = { key: "news@shop.example", by_domain: false, sender: "news@shop.example", kind: "folder", target: "Receipts", count: 3 };

describe("FilterSuggestionPrompt → filter editor", () => {
  beforeEach(() => {
    toasts.length = 0;
    useFilterSuggestionStore.setState({ suggestion: null });
  });

  it("opens the editor as a modal dialog with the suggestion filled in, Also apply not ticked", async () => {
    render(<FilterSuggestionPrompt />);
    act(() => offerFilterSuggestion(SENDER));
    render(<>{toasts.at(-1)!("t1")}</>);
    const create = screen.getByRole("button", { name: "Create filter" });
    const dialog = await openDialog(create, "Create filter");
    expect((within(dialog).getByLabelText("Value") as HTMLInputElement).value).toBe("news@shop.example");
    expect((within(dialog).getByRole("combobox", { name: "Folder" }) as HTMLSelectElement).value).toBe("Receipts");
    expect((within(dialog).getByRole("checkbox", { name: /Stop processing/ }) as HTMLInputElement).checked).toBe(true);
    expect((within(dialog).getByRole("checkbox", { name: /that match now/ }) as HTMLInputElement).checked).toBe(false);
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    await closesOnEscape(dialog, create);
  });
});

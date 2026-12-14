import { useState } from "react";
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";

import { CreateFilterDialog } from "../CreateFilterDialog";
import { sourceFromSender, type FilterSource } from "@/lib/filterFromSearch";
import { closesOnEscape, expectFocusTrapped, expectNoAxeViolations, openDialog } from "@/test/dialog";

vi.mock("@/hooks/useFilters", () => ({
  useFilters: () => ({ data: { rules: [], source: "local", sieve_push: false }, isLoading: false }),
  useCreateFilter: () => ({ mutate: vi.fn(), isPending: false }),
  useUpdateFilter: () => ({ mutate: vi.fn(), isPending: false }),
}));
vi.mock("@/hooks/useFolders", () => ({ useFolders: () => ({ data: { folders: [{ name: "INBOX" }, { name: "Receipts" }] } }) }));
vi.mock("@/hooks/useTags", () => ({ useTags: () => ({ data: { tags: [{ id: "tag-1", name: "Bills" }] } }) }));
vi.mock("@/hooks/useBulkJobs", () => ({
  useMatchingCount: () => ({ data: { count: 4, capped: false }, isFetching: false }),
  useStartBulkJob: () => ({ mutate: vi.fn(), isPending: false }),
}));
vi.mock("@/hooks/useDebouncedValue", () => ({ useDebouncedValue: <T,>(v: T) => v }));
vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn(), warning: vi.fn() } }));

/** The mail view's "Filter messages like this": a button that opens the editor. */
function MailView({ source, onPageKey }: { source: FilterSource; onPageKey: (key: string) => void }) {
  const [open, setOpen] = useState(false);
  return (
    <div onKeyDown={(e) => onPageKey(e.key)}>
      <button type="button" onClick={() => setOpen(true)}>
        Filter messages like this
      </button>
      {open && <CreateFilterDialog source={source} onClose={() => setOpen(false)} />}
    </div>
  );
}

describe("CreateFilterDialog", () => {
  it("is the shared modal Dialog over the mail view: focus kept in, axe clean, Escape closes only it and gives focus back", async () => {
    const onPageKey = vi.fn();
    render(<MailView source={sourceFromSender("Alice <alice@example.com>")} onPageKey={onPageKey} />);
    const opener = screen.getByRole("button", { name: "Filter messages like this" });
    const dialog = await openDialog(opener, "Create filter");
    // On the page's body, not inside the mail view.
    expect(opener.parentElement!.contains(dialog)).toBe(false);
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    // "Also apply…" is offered but never ticked at first.
    expect((screen.getByRole("checkbox", { name: /that match now/ }) as HTMLInputElement).checked).toBe(false);
    await closesOnEscape(dialog, opener);
    expect(onPageKey).not.toHaveBeenCalledWith("Escape");
  });

  it("keeps the rule on a click outside", async () => {
    render(<MailView source={sourceFromSender("alice@example.com")} onPageKey={() => {}} />);
    const dialog = await openDialog(screen.getByRole("button", { name: "Filter messages like this" }), "Create filter");
    fireEvent.pointerDown(screen.getByTestId("dialog-overlay-transition"));
    expect(dialog.isConnected).toBe(true);
  });
});

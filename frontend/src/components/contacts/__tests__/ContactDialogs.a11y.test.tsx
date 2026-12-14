import { useState, type ReactNode } from "react";
import { render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";
import type { Contact, DuplicateGroup, MergeFields } from "@/types/contact";
import { closesOnEscape, expectFocusTrapped, expectModalDialog, expectNoAxeViolations, openDialog } from "@/test/dialog";

/* The contacts' dialogs are the shared Dialog: named, modal, focus kept in and given back, Escape closes. */

const api = vi.hoisted(() => ({
  apiGet: vi.fn(async () => ({ books: [] })),
  apiPost: vi.fn(async () => ({})),
  apiPostFormData: vi.fn(async () => ({})),
}));
vi.mock("@/lib/api", () => api);
vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn() }) }));

function contact(id: string, name: string, extra: Partial<Contact> = {}): Contact {
  return {
    id,
    email: `${id}@example.com`,
    name,
    company: "",
    notes: "",
    is_favorite: false,
    last_contacted: null,
    contact_count: 0,
    source: "manual",
    created_at: "2026-01-02T10:00:00Z",
    updated_at: "2026-01-02T10:00:00Z",
    ...extra,
  };
}
const people = [contact("a", "Anna Berg"), contact("b", "Bo Ek")];

vi.mock("@/hooks/useAllContacts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/hooks/useAllContacts")>();
  return { ...actual, useAllContacts: () => ({ data: people, isLoading: false, error: null }) };
});

import { ContactDialog } from "../ContactDialog";
import { GroupDialog } from "../GroupDialog";
import { MergeDialog } from "../MergeDialog";
import { MergeWithPicker } from "../ManualMerge";
import { SharedContactsDialog } from "../SharedContactsDialog";
import { sharedContactsOf } from "@/lib/vcardShare";
import { useUiStore } from "@/stores/useUiStore";

function wrapper({ children }: { children: ReactNode }) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

const fields = (extra: Partial<MergeFields> = {}): MergeFields => ({
  name: "Anna Berg",
  emails: [],
  phones: [],
  company: "",
  birthday: "",
  notes: "",
  addresses: [],
  photo_from: "",
  ...extra,
});
const group = (extra: Partial<DuplicateGroup> = {}): DuplicateGroup => ({
  members: [contact("a", "Anna Berg"), contact("b", "Anna Berg")],
  score: 100,
  likely: true,
  reasons: ["same_name"],
  token: "a-b",
  mergeable: true,
  defaults: fields(),
  conflicts: [],
  ...extra,
});

async function check(dialog: HTMLElement, name: string | RegExp) {
  await waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));
  expectModalDialog(dialog, { name });
  expectFocusTrapped(dialog);
  await expectNoAxeViolations(dialog);
}

describe("contacts dialogs", () => {
  it("group: opened by a button, focus on the name, given back on Escape", async () => {
    function Page() {
      const [open, setOpen] = useState(false);
      return (
        <>
          <button type="button" onClick={() => setOpen(true)}>
            New group
          </button>
          <GroupDialog open={open} onClose={() => setOpen(false)} onSubmit={() => {}} isPending={false} title="New group" />
        </>
      );
    }
    render(<Page />);
    const opener = screen.getByRole("button", { name: "New group" });
    const dialog = await openDialog(opener, "New group");
    expect(document.activeElement).toBe(screen.getByLabelText("Group name"));
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    await closesOnEscape(dialog, opener);
  });

  it("contact form", async () => {
    const onClose = vi.fn();
    render(<ContactDialog open onClose={onClose} onSubmit={() => {}} isPending={false} />, { wrapper });
    const dialog = await screen.findByRole("dialog", { name: "New contact" });
    await check(dialog, "New contact");
  });

  it("merge fields and link", async () => {
    const { unmount } = render(<MergeDialog group={group()} onClose={() => {}} onMerge={() => {}} isPending={false} />, { wrapper });
    const merge = await screen.findByRole("dialog");
    // On phones a sheet sized to its content, not the whole screen.
    expect(merge.className).toContain("max-h-[85dvh]");
    await check(merge, /Anna Berg|Merge/);
    unmount();
    render(<MergeDialog group={group({ mergeable: false, linkable: true })} onClose={() => {}} onMerge={() => {}} isPending={false} />, { wrapper });
    await check(await screen.findByRole("dialog"), /Anna Berg|Link/);
  });

  it("merge with…: starts on the search", async () => {
    render(<MergeWithPicker contact={people[0]} onPick={() => {}} onClose={() => {}} />, { wrapper });
    const dialog = await screen.findByRole("dialog", { name: "Merge Anna Berg with…" });
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("searchbox")));
    await check(dialog, "Merge Anna Berg with…");
  });

  it("shared contacts", async () => {
    useUiStore.getState().setSharedContacts(
      sharedContactsOf(["BEGIN:VCARD", "VERSION:3.0", "FN:Bo Ek", "END:VCARD", "BEGIN:VCARD", "VERSION:3.0", "FN:Cy Ek", "END:VCARD"].join("\r\n")),
    );
    render(<SharedContactsDialog />, { wrapper });
    const dialog = await screen.findByTestId("shared-contacts-dialog");
    await check(dialog, /2/);
    useUiStore.getState().setSharedContacts(null);
  });
});

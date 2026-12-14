import { fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import { FilterRuleDialog } from "../FilterRuleDialog";
import { sourceFromSearch, sourceFromSender, sourceFromSuggestion } from "@/lib/filterFromSearch";
import type { AnyMatchingSet, StartBulkJob } from "@/hooks/useBulkJobs";

const { createMutate, startMutate, counted, count } = vi.hoisted(() => ({
  createMutate: vi.fn(),
  startMutate: vi.fn(),
  counted: [] as (AnyMatchingSet | null)[],
  count: { value: 12 as number | null, capped: false, fetching: false },
}));

vi.mock("@/hooks/useFilters", () => ({
  useCreateFilter: () => ({ mutate: createMutate, isPending: false }),
  useUpdateFilter: () => ({ mutate: vi.fn(), isPending: false }),
}));
vi.mock("@/hooks/useBulkJobs", () => ({
  useMatchingCount: (set: AnyMatchingSet | null, enabled: boolean) => {
    counted.push(enabled ? set : null);
    return { data: enabled && count.value !== null ? { count: count.value, capped: count.capped } : undefined, isFetching: enabled && count.fetching };
  },
  useStartBulkJob: () => ({ mutate: startMutate, isPending: false }),
}));
// Count at once (the dialog waits for typing to stop).
vi.mock("@/hooks/useDebouncedValue", () => ({ useDebouncedValue: <T,>(v: T) => v }));
vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn(), warning: vi.fn() } }));

const FOLDERS = ["INBOX", "Receipts"];
const TAGS = [{ id: "tag-1", name: "Bills" }];

function open(
  source: Parameters<typeof FilterRuleDialog>[0]["mode"],
  props: { sievePush?: boolean; sieveMode?: boolean; rules?: Parameters<typeof FilterRuleDialog>[0]["rules"] } = {},
) {
  const onClose = vi.fn();
  render(<FilterRuleDialog mode={source} folders={FOLDERS} tags={TAGS} sieveMode={props.sieveMode ?? false} sievePush={props.sievePush} rules={props.rules} onClose={onClose} />);
  return { dialog: screen.getByRole("dialog", { name: "Create filter" }), onClose };
}

/** The value inputs of the condition rows, in order. */
function values(dialog: HTMLElement): string[] {
  return within(dialog).getAllByLabelText("Value").map((i) => (i as HTMLInputElement).value);
}

describe("FilterRuleDialog from a search", () => {
  beforeEach(() => {
    createMutate.mockReset();
    startMutate.mockReset();
    counted.length = 0;
    count.value = 12;
    count.capped = false;
    count.fetching = false;
  });

  it("starts with the search's conditions and lists what it does not use", () => {
    const { dialog } = open({ type: "create", source: sourceFromSearch("from:shop@example.com invoice in:Archive is:unread") });
    expect(values(dialog)).toEqual(["shop@example.com", "invoice"]);
    // Named after what it does (no folder chosen yet).
    expect((within(dialog).getByLabelText("Name") as HTMLInputElement).value).toBe("From shop@example.com, “invoice”");
    const unused = within(dialog).getByTestId("filter-unused");
    expect(within(unused).getByText("folder: Archive")).toBeTruthy();
    expect(within(unused).getByText("unread")).toBeTruthy();
    // Free text went to subject or body, and the dialog says so.
    expect((within(dialog).getAllByLabelText("Field")[1] as HTMLSelectElement).value).toBe("subject_or_body");
    expect(within(dialog).getByText(/Words from the search become “Subject or body \(preview\) contains”/)).toBeTruthy();
  });

  it("says when the rule runs in Rave only (the server's Sieve gets the others)", () => {
    const { dialog } = open({ type: "create", source: sourceFromSearch("from:bob invoice") }, { sievePush: true });
    expect(within(dialog).getByRole("note").textContent).toMatch(/runs in Rave only/);
    fireEvent.click(within(dialog).getAllByLabelText("Remove condition")[1]);
    expect(within(dialog).queryByRole("note")).toBeNull();
  });

  it("with ManageSieve push, warns that a filing rule the server runs takes the mail before this Rave-only rule", () => {
    const shop = {
      id: "r1", name: "Shop", enabled: true, priority: 0, match_mode: "all" as const, stop_processing: false,
      conditions: [{ field: "from" as const, op: "contains" as const, value: "bob" }],
      actions: [{ action_type: "move" as const, action_value: "Receipts" }], created_at: "", updated_at: "",
    };
    // The new rule goes first in the list, yet the server's rule runs before it.
    const { dialog } = open({ type: "create", source: sourceFromSearch("from:bob invoice") }, { sievePush: true, rules: [shop] });
    expect(within(dialog).getByRole("alert").textContent).toMatch(/Rule “Shop” runs on the mail server/);
    // Without the text condition the server runs this rule too: no warning.
    fireEvent.click(within(dialog).getAllByLabelText("Remove condition")[1]);
    expect(within(dialog).queryByRole("alert")).toBeNull();
  });

  it("says when stop processing hides the mail from a forwarding rule below", () => {
    const fwd = {
      id: "r1", name: "Forward all", enabled: true, priority: 0, match_mode: "all" as const, stop_processing: false,
      conditions: [], actions: [{ action_type: "forward" as const, action_value: "carol@example.com" }], created_at: "", updated_at: "",
    };
    const { dialog } = open({ type: "create", source: sourceFromSearch("from:bob") }, { rules: [fwd] });
    expect(within(dialog).getByTestId("stop-hides").textContent).toMatch(/Rule “Forward all” below forwards or answers mail/);
    fireEvent.click(within(dialog).getByRole("checkbox", { name: /Stop processing/ }));
    expect(within(dialog).queryByTestId("stop-hides")).toBeNull();
  });

  it("does not save while the ticked Also apply is still being counted", () => {
    createMutate.mockImplementation((_payload, opts: { onSuccess: () => void }) => opts.onSuccess());
    const { dialog } = open({ type: "create", source: sourceFromSearch("from:shop@example.com") });
    fireEvent.change(within(dialog).getByDisplayValue("Select folder..."), { target: { value: "Receipts" } });
    fireEvent.click(within(dialog).getByLabelText("Also apply to the 12 messages that match now"));
    // An edit right before Save: the count for it is on its way.
    count.fetching = true;
    fireEvent.change(within(dialog).getByLabelText("Value"), { target: { value: "shop@example.org" } });
    const save = within(dialog).getByRole("button", { name: "Save rule" }) as HTMLButtonElement;
    expect(save.disabled).toBe(true);
    fireEvent.click(save);
    expect(createMutate).not.toHaveBeenCalled();
    // The count is in: Save applies it, the tick kept.
    count.fetching = false;
    fireEvent.change(within(dialog).getByLabelText("Value"), { target: { value: "shop@example.net" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Save rule" }));
    expect(createMutate).toHaveBeenCalledTimes(1);
    expect(startMutate).toHaveBeenCalledTimes(1);
  });

  it("no note without Sieve: every rule runs in Rave then", () => {
    const { dialog } = open({ type: "create", source: sourceFromSearch("invoice") }, { sievePush: false });
    expect(within(dialog).queryByRole("note")).toBeNull();
  });

  it("counts the search's results, and the edited conditions' matches once they change", () => {
    const { dialog } = open({ type: "create", source: sourceFromSearch("from:bob in:Sent") });
    expect(counted.at(-1)).toEqual({ asFilter: true, query: "from:bob in:Sent" });
    expect(within(dialog).getByLabelText("Also apply to the 12 messages that match now")).toBeTruthy();
    fireEvent.change(within(dialog).getByLabelText("Value"), { target: { value: "carol" } });
    expect(counted.at(-1)).toEqual({
      asFilter: true,
      query: "in:Sent",
      rule: { conditions: [{ field: "from", op: "contains", value: "carol" }], match_mode: "all" },
    });
  });

  it("saves, then runs the filter over the messages that match now as a bulk job", () => {
    createMutate.mockImplementation((_payload, opts: { onSuccess: () => void }) => opts.onSuccess());
    const { dialog, onClose } = open({ type: "create", source: sourceFromSearch("from:shop@example.com") });
    // The action: move to Receipts.
    fireEvent.change(within(dialog).getByDisplayValue("Select folder..."), { target: { value: "Receipts" } });
    fireEvent.click(within(dialog).getByLabelText("Also apply to the 12 messages that match now"));
    fireEvent.click(within(dialog).getByRole("button", { name: "Save rule" }));

    expect(createMutate).toHaveBeenCalledTimes(1);
    expect(createMutate.mock.calls[0][0]).toMatchObject({
      name: "From shop@example.com → Receipts",
      conditions: [{ field: "from", op: "contains", value: "shop@example.com" }],
      actions: [{ action_type: "move", action_value: "Receipts" }],
      first: true,
    });
    expect(startMutate).toHaveBeenCalledTimes(1);
    const job = startMutate.mock.calls[0][0] as StartBulkJob;
    expect(job).toEqual({
      set: { asFilter: true, query: "from:shop@example.com" },
      action: "filter",
      actions: [{ action_type: "move", action_value: "Receipts" }],
      filterName: "From shop@example.com → Receipts",
      expected: 12,
    });
    // Closed once the job has started (or failed to).
    expect(onClose).not.toHaveBeenCalled();
    (startMutate.mock.calls[0][1] as { onSettled: () => void }).onSettled();
    expect(onClose).toHaveBeenCalled();
  });

  it("never starts with Also apply ticked, also when opened again after it was ticked", () => {
    const box = () => screen.getByRole("checkbox", { name: /that match now/ }) as HTMLInputElement;
    const first = render(
      <FilterRuleDialog mode={{ type: "create", source: sourceFromSearch("from:bob") }} folders={FOLDERS} tags={TAGS} sieveMode={false} onClose={vi.fn()} />,
    );
    expect(box().disabled).toBe(false);
    expect(box().checked).toBe(false);
    fireEvent.click(box());
    expect(box().checked).toBe(true);
    // Closing unmounts the dialog; the next one starts over.
    first.unmount();
    render(<FilterRuleDialog mode={{ type: "create", source: sourceFromSender("bob@example.com") }} folders={FOLDERS} tags={TAGS} sieveMode={false} onClose={vi.fn()} />);
    expect(box().checked).toBe(false);
    // Nothing to apply: unticked.
    count.value = 0;
    fireEvent.change(screen.getByLabelText("Value"), { target: { value: "carol@example.com" } });
    expect(box().checked).toBe(false);
  });

  it("without the box ticked only the rule is saved", () => {
    createMutate.mockImplementation((_payload, opts: { onSuccess: () => void }) => opts.onSuccess());
    const { dialog, onClose } = open({ type: "create", source: sourceFromSearch("from:bob") });
    fireEvent.change(within(dialog).getByDisplayValue("Move to folder"), { target: { value: "mark_read" } });
    fireEvent.click(within(dialog).getByRole("button", { name: "Save rule" }));
    expect(startMutate).not.toHaveBeenCalled();
    expect(onClose).toHaveBeenCalled();
  });

  it("no matches, or only forwarding: nothing to apply", () => {
    count.value = 0;
    const { dialog } = open({ type: "create", source: sourceFromSearch("from:bob") });
    expect((within(dialog).getByRole("checkbox", { name: /that match now/ }) as HTMLInputElement).disabled).toBe(true);
  });

  it("forwarding only: old mail is not sent on", () => {
    const { dialog } = open({ type: "create", source: sourceFromSearch("from:bob") });
    fireEvent.change(within(dialog).getByDisplayValue("Move to folder"), { target: { value: "forward" } });
    expect((within(dialog).getByRole("checkbox", { name: /that match now/ }) as HTMLInputElement).disabled).toBe(true);
    expect(within(dialog).getByText(/Forwarding is for new mail only/)).toBeTruthy();
  });
});

describe("Stop processing more rules", () => {
  const stopBox = (dialog: HTMLElement) => within(dialog).getByRole("checkbox", { name: /Stop processing/ }) as HTMLInputElement;

  it("is on for a rule from a search that moves or deletes, off for one that only marks or tags", () => {
    const { dialog } = open({ type: "create", source: sourceFromSearch("from:bob") });
    expect(stopBox(dialog).checked).toBe(true);
    const action = within(dialog).getByDisplayValue("Move to folder");
    fireEvent.change(action, { target: { value: "mark_read" } });
    expect(stopBox(dialog).checked).toBe(false);
    fireEvent.change(action, { target: { value: "delete" } });
    expect(stopBox(dialog).checked).toBe(true);
  });

  it("keeps the user's choice and sends it", () => {
    createMutate.mockReset();
    const { dialog } = open({ type: "create", source: sourceFromSearch("from:bob") });
    fireEvent.click(stopBox(dialog));
    expect(stopBox(dialog).checked).toBe(false);
    fireEvent.change(within(dialog).getByDisplayValue("Select folder..."), { target: { value: "Receipts" } });
    expect(stopBox(dialog).checked).toBe(false);
    fireEvent.click(within(dialog).getByRole("button", { name: "Save rule" }));
    expect(createMutate.mock.calls[0][0]).toMatchObject({ stop_processing: false });
  });

  it("stays off by default for a new rule in Settings", () => {
    render(<FilterRuleDialog mode={{ type: "create" }} folders={FOLDERS} tags={TAGS} sieveMode={false} onClose={vi.fn()} />);
    expect((screen.getByRole("checkbox", { name: /Stop processing/ }) as HTMLInputElement).checked).toBe(false);
  });
});

describe("FilterRuleDialog from a message", () => {
  beforeEach(() => {
    counted.length = 0;
    count.value = 3;
  });

  it("offers the sender or anyone at the sender's domain", () => {
    const { dialog } = open({ type: "create", source: sourceFromSender("Alice <alice@example.com>") });
    expect(values(dialog)).toEqual(["alice@example.com"]);
    expect(counted.at(-1)).toEqual({ asFilter: true, rule: { conditions: [{ field: "from", op: "contains", value: "alice@example.com" }], match_mode: "all" } });
    fireEvent.click(within(dialog).getByRole("radio", { name: "Anyone at example.com" }));
    expect(values(dialog)).toEqual(["example.com"]);
    expect((within(dialog).getAllByRole("combobox")[1] as HTMLSelectElement).value).toBe("domain_equals");
    expect(counted.at(-1)).toEqual({ asFilter: true, rule: { conditions: [{ field: "from", op: "domain_equals", value: "example.com" }], match_mode: "all" } });
    expect(within(dialog).getByLabelText("Also apply to the 3 messages that match now")).toBeTruthy();
    // No search: nothing listed as unused.
    expect(within(dialog).queryByTestId("filter-unused")).toBeNull();
  });

  it("anyone at the user's own domain → Work: Also apply takes the inbox only, never the user's own mail", () => {
    createMutate.mockReset();
    startMutate.mockReset();
    createMutate.mockImplementation((_payload, opts: { onSuccess: () => void }) => opts.onSuccess());
    const { dialog } = open({ type: "create", source: sourceFromSender("Bob <bob@example.com>") });
    fireEvent.click(within(dialog).getByRole("radio", { name: "Anyone at example.com" }));
    fireEvent.change(within(dialog).getByDisplayValue("Select folder..."), { target: { value: "Receipts" } });
    // The dialog says which mail it takes; the count is the server's for that set.
    expect(within(dialog).getByTestId("apply-scope").textContent).toMatch(/Only messages in the inbox .* none from your own addresses/);
    fireEvent.click(within(dialog).getByLabelText("Also apply to the 3 messages that match now"));
    fireEvent.click(within(dialog).getByRole("button", { name: "Save rule" }));
    const job = startMutate.mock.calls[0][0] as StartBulkJob;
    // The counted set and the job's set are the same, marked as a filter's.
    expect(job.set).toEqual(counted.at(-1));
    expect(job.set).toEqual({ asFilter: true, rule: { conditions: [{ field: "from", op: "domain_equals", value: "example.com" }], match_mode: "all" } });
    expect(job.expected).toBe(3);
  });

  it("names the search's folder besides the inbox", () => {
    const { dialog } = open({ type: "create", source: sourceFromSearch("from:bob in:R&AOQ-kningar") });
    expect(within(dialog).getByTestId("apply-scope").textContent).toMatch(/inbox and in Räkningar/);
  });
});

describe("FilterRuleDialog in Settings", () => {
  it("has no apply box for a rule made there (its progress shows in the mail view)", () => {
    render(<FilterRuleDialog mode={{ type: "create" }} folders={FOLDERS} tags={TAGS} sieveMode={false} onClose={vi.fn()} />);
    expect(screen.getByRole("dialog", { name: "New filter rule" })).toBeTruthy();
    expect(screen.queryByRole("checkbox", { name: /that match now/ })).toBeNull();
  });

  it("offers Subject or body, but not for a server-side Sieve script", () => {
    const { unmount } = render(<FilterRuleDialog mode={{ type: "create" }} folders={FOLDERS} tags={TAGS} sieveMode={false} onClose={vi.fn()} />);
    const field = screen.getByLabelText("Field") as HTMLSelectElement;
    expect([...field.options].map((o) => o.value)).toContain("subject_or_body");
    unmount();
    render(<FilterRuleDialog mode={{ type: "create" }} folders={FOLDERS} tags={TAGS} sieveMode onClose={vi.fn()} />);
    const sieveField = screen.getByLabelText("Field") as HTMLSelectElement;
    expect([...sieveField.options].map((o) => o.value)).not.toContain("subject_or_body");
  });

  it("warns when a rule above already moves the same messages", () => {
    const home = {
      id: "r1", name: "Home", enabled: true, priority: 0, match_mode: "all" as const, stop_processing: true,
      conditions: [{ field: "from" as const, op: "domain_equals" as const, value: "example.com" }],
      actions: [{ action_type: "move" as const, action_value: "INBOX" }], created_at: "", updated_at: "",
    };
    render(<FilterRuleDialog mode={{ type: "create" }} folders={FOLDERS} tags={TAGS} sieveMode={false} rules={[home]} onClose={vi.fn()} />);
    expect(screen.queryByRole("alert")).toBeNull();
    fireEvent.change(screen.getByLabelText("Value"), { target: { value: "shop@example.com" } });
    expect(screen.getByRole("alert").textContent).toMatch(/Rule “Home” above already moves these messages/);
  });

  it("names a rule from a message after what it does, until a name is typed", () => {
    open({ type: "create", source: sourceFromSender("news@example.com") });
    const dialog = screen.getByRole("dialog", { name: "Create filter" });
    const name = () => (within(dialog).getByLabelText("Name") as HTMLInputElement).value;
    expect(name()).toBe("From news@example.com");
    fireEvent.click(within(dialog).getByRole("radio", { name: "Anyone at example.com" }));
    const action = within(dialog).getByDisplayValue("Move to folder");
    fireEvent.change(action, { target: { value: "tag" } });
    fireEvent.change(within(dialog).getByDisplayValue("Select tag..."), { target: { value: "tag-1" } });
    expect(name()).toBe("From @example.com → tag Bills");
    fireEvent.change(within(dialog).getByLabelText("Name"), { target: { value: "My rule" } });
    fireEvent.change(action, { target: { value: "mark_read" } });
    expect(name()).toBe("My rule");
  });
});

describe("FilterRuleDialog from a filter suggestion (#89)", () => {
  beforeEach(() => {
    createMutate.mockReset();
    startMutate.mockReset();
    counted.length = 0;
    count.value = 5;
    count.capped = false;
  });

  it("starts with the domain and the tag, and offers the mail already there", () => {
    const source = sourceFromSuggestion({ key: "corp.example", by_domain: true, sender: "b@corp.example", kind: "tag", target: "tag-1" });
    const { dialog } = open({ type: "create", source });
    expect((within(dialog).getByRole("radio", { name: "Anyone at corp.example" }) as HTMLInputElement).checked).toBe(true);
    expect(values(dialog)).toEqual(["corp.example"]);
    const selects = within(dialog).getAllByRole("combobox") as HTMLSelectElement[];
    expect(selects.some((s) => s.value === "tag")).toBe(true);
    expect(selects.some((s) => s.value === "tag-1")).toBe(true);
    // Also apply to existing messages: offered, not ticked.
    const apply = within(dialog).getByRole("checkbox", { name: /Also apply/ }) as HTMLInputElement;
    expect(apply.disabled).toBe(false);
    expect(apply.checked).toBe(false);

    // Narrowed to the sender.
    fireEvent.click(within(dialog).getByRole("radio", { name: "This sender (b@corp.example)" }));
    expect(values(dialog)).toEqual(["b@corp.example"]);

    fireEvent.click(within(dialog).getByRole("button", { name: "Save rule" }));
    expect(createMutate.mock.calls[0][0]).toMatchObject({
      // Named after what it does, which follows the narrowing.
      name: "From b@corp.example → tag Bills",
      first: true,
      stop_processing: false,
      conditions: [{ field: "from", op: "contains", value: "b@corp.example" }],
      actions: [{ action_type: "tag", action_value: "tag-1" }],
    });
  });

  it("starts with the sender and the move", () => {
    const source = sourceFromSuggestion({ key: "news@shop.example", by_domain: false, sender: "news@shop.example", kind: "folder", target: "Receipts" });
    const { dialog } = open({ type: "create", source });
    expect((within(dialog).getByRole("radio", { name: "This sender (news@shop.example)" }) as HTMLInputElement).checked).toBe(true);
    expect(values(dialog)).toEqual(["news@shop.example"]);
    const selects = within(dialog).getAllByRole("combobox") as HTMLSelectElement[];
    expect(selects.some((s) => s.value === "Receipts")).toBe(true);
  });
});

describe("FilterRuleDialog from a filter suggestion: place, stop and name", () => {
  it("goes first, stops further rules for a move, and is named after what it does", () => {
    createMutate.mockReset();
    const source = sourceFromSuggestion({ key: "example.com", by_domain: true, sender: "news@example.com", kind: "folder", target: "Receipts" });
    open({ type: "create", source });
    const dialog = screen.getByRole("dialog", { name: "Create filter" });
    expect((within(dialog).getByLabelText("Name") as HTMLInputElement).value).toBe("From @example.com → Receipts");
    expect((within(dialog).getByRole("checkbox", { name: /Stop processing/ }) as HTMLInputElement).checked).toBe(true);
    expect((within(dialog).getByRole("checkbox", { name: /that match now/ }) as HTMLInputElement).checked).toBe(false);
    fireEvent.click(within(dialog).getByRole("button", { name: "Save rule" }));
    expect(createMutate.mock.calls[0][0]).toMatchObject({
      name: "From @example.com → Receipts",
      first: true,
      stop_processing: true,
      conditions: [{ field: "from", op: "domain_equals", value: "example.com" }],
      actions: [{ action_type: "move", action_value: "Receipts" }],
    });
  });

  it("a tag suggestion does not stop further rules", () => {
    const source = sourceFromSuggestion({ key: "bob@example.com", by_domain: false, sender: "bob@example.com", kind: "tag", target: "tag-1" });
    open({ type: "create", source });
    const dialog = screen.getByRole("dialog", { name: "Create filter" });
    expect((within(dialog).getByLabelText("Name") as HTMLInputElement).value).toBe("From bob@example.com → tag Bills");
    expect((within(dialog).getByRole("checkbox", { name: /Stop processing/ }) as HTMLInputElement).checked).toBe(false);
  });
});

import { fireEvent, screen, waitFor } from "@testing-library/react";
import { expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import { renderWithIntl } from "@/test/intl";
import type { Contact, ContactGroup, CsvMapping, CsvMappingNeeded } from "@/types/contact";

const { apiDownload, importMutate, groups } = vi.hoisted(() => ({
  apiDownload: vi.fn(async () => {}),
  importMutate: vi.fn(),
  groups: { list: [] as ContactGroup[] },
}));

vi.mock("framer-motion", async (importOriginal) => {
  const actual = await importOriginal<typeof import("framer-motion")>();
  return { ...actual, AnimatePresence: ({ children }: { children: ReactNode }) => <>{children}</> };
});

const contact: Contact = {
  id: "c1",
  email: "alice@example.com",
  name: "Alice Example",
  company: "",
  notes: "",
  is_favorite: false,
  last_contacted: null,
  contact_count: 0,
  source: "manual",
  created_at: "2026-01-02T10:00:00Z",
  updated_at: "2026-01-02T10:00:00Z",
};
const mutation = { mutate: vi.fn(), isPending: false, isSuccess: false, isError: false, data: undefined };
vi.mock("@/hooks/useAllContacts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/hooks/useAllContacts")>();
  return { ...actual, useAllContacts: () => ({ data: [contact], isLoading: false, error: null }) };
});
vi.mock("@/hooks/useContacts", () => ({
  useCreateContact: () => mutation,
  useDeleteContact: () => mutation,
  useImportContacts: () => ({ ...mutation, mutate: importMutate }),
  useUpdateContact: () => mutation,
  useSetFavorite: () => mutation,
  useContactBooks: () => ({ data: [] }),
}));
vi.mock("@/hooks/useContactGroups", () => ({
  useContactGroups: () => ({ data: { groups: groups.list } }),
  useCreateGroup: () => mutation,
  useUpdateGroup: () => mutation,
  useDeleteGroup: () => mutation,
  useGroupMembers: () => ({ data: undefined }),
  useGroupsMembers: () => new Map(),
  useAddGroupMember: () => mutation,
  useRemoveGroupMember: () => mutation,
}));
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => false }));
vi.mock("@/lib/api", () => ({ apiGet: vi.fn(async () => ({ members: [] })), apiDownload }));

import { CsvMappingDialog, ExportMenu, canImport, exportPath, previewRows } from "../ContactsImportExport";
import { ContactsPanel } from "../ContactsPanel";

const needed: CsvMappingNeeded = {
  needs_mapping: true,
  columns: ["Kontakt", "Adress", "Tfn"],
  preview: [
    ["Carol Example", "carol@example.com", "555-0100"],
    ["Dan Example", "dan@example.com", ""],
  ],
  rows: 2,
  suggested: { columns: ["ignore", "ignore", "ignore"], header: true },
};

function wrapper({ children }: { children: ReactNode }) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

beforeAll(() => {
  globalThis.ResizeObserver ??= class {
    observe() {}
    disconnect() {}
    unobserve() {}
  } as unknown as typeof ResizeObserver;
  Element.prototype.scrollIntoView ??= function () {};
});

beforeEach(() => {
  apiDownload.mockClear();
  importMutate.mockReset();
  groups.list = [];
});

describe("helpers", () => {
  it("imports only with a column to know a contact by", () => {
    expect(canImport(["ignore", "company", "notes"])).toBe(false);
    expect(canImport(["ignore", "email"])).toBe(true);
    expect(canImport(["last_name"])).toBe(true);
    expect(canImport(["phone"])).toBe(true);
  });

  it("shows the header row as a contact when it is none", () => {
    expect(previewRows(needed, true)).toEqual(needed.preview);
    expect(previewRows(needed, false)[0]).toEqual(["Kontakt", "Adress", "Tfn"]);
    expect(previewRows(needed, false)).toHaveLength(3);
  });

  it("exports all contacts or a group, as vCard or CSV", () => {
    expect(exportPath("vcf")).toBe("/contacts/export");
    expect(exportPath("csv")).toBe("/contacts/export?format=csv");
    expect(exportPath("csv", "g 1")).toBe("/contacts/export?format=csv&group=g+1");
    expect(exportPath("vcf", "g1")).toBe("/contacts/export?group=g1");
  });
});

describe("the mapping step", () => {
  it("previews the rows, picks a field per column and sends the mapping", () => {
    const onImport = vi.fn<(m: CsvMapping) => void>();
    renderWithIntl(<CsvMappingDialog needed={needed} fileName="export.csv" pending={false} onImport={onImport} onClose={() => {}} />);
    expect(screen.getByText("carol@example.com")).toBeTruthy();
    expect(screen.getByText(/export\.csv/)).toBeTruthy();
    expect(screen.getByText("2 contacts in the file")).toBeTruthy();
    const importButton = screen.getByRole("button", { name: "Import" }) as HTMLButtonElement;
    // Nothing to know a contact by yet.
    expect(importButton.disabled).toBe(true);
    expect(screen.getByText(/Choose a column with a name/)).toBeTruthy();

    fireEvent.change(screen.getByLabelText("Kontakt"), { target: { value: "name" } });
    fireEvent.change(screen.getByLabelText("Adress"), { target: { value: "email" } });
    expect(importButton.disabled).toBe(false);
    fireEvent.click(importButton);
    expect(onImport).toHaveBeenCalledWith({ columns: ["name", "email", "ignore"], header: true });
  });

  it("starts from the columns Rave recognised; without a header row the columns are numbered", () => {
    const onImport = vi.fn<(m: CsvMapping) => void>();
    const known = { ...needed, suggested: { columns: ["name", "ignore", "phone"], header: true } } as CsvMappingNeeded;
    renderWithIntl(<CsvMappingDialog needed={known} fileName="x.csv" pending={false} onImport={onImport} onClose={() => {}} />);
    expect((screen.getByLabelText("Kontakt") as HTMLSelectElement).value).toBe("name");
    fireEvent.click(screen.getByLabelText("The first row holds the column names"));
    expect(screen.getByLabelText("Column 1")).toBeTruthy();
    expect(screen.getByText("Kontakt")).toBeTruthy();
    expect(screen.getByText("3 contacts in the file")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Import" }));
    expect(onImport).toHaveBeenCalledWith({ columns: ["name", "ignore", "phone"], header: false });
  });

  it("is in the language shown", () => {
    renderWithIntl(<CsvMappingDialog needed={needed} fileName="x.csv" pending={false} onImport={() => {}} onClose={() => {}} />, { locale: "sv" });
    expect(screen.getByText("Vilken kolumn är vad?")).toBeTruthy();
    expect(screen.getAllByRole("option", { name: "E-post" })).toHaveLength(3);
  });

  it("is a modal dialog that traps focus and closes with Cancel and Escape", async () => {
    const onClose = vi.fn();
    renderWithIntl(<CsvMappingDialog needed={needed} fileName="x.csv" pending={false} onImport={() => {}} onClose={onClose} />);
    const dialog = await screen.findByRole("dialog", { name: "Which column is what?" });
    await waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));
    expectModalDialog(dialog, { name: "Which column is what?" });
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(2);
  });
});

describe("the export menu", () => {
  it("offers vCard and CSV for all contacts, and for the group chosen", () => {
    renderWithIntl(<ExportMenu group={{ id: "g1", name: "Friends" }} />);
    fireEvent.click(screen.getByRole("button", { name: "Export contacts" }));
    expect(screen.getByRole("group", { name: "All contacts" })).toBeTruthy();
    expect(screen.getByRole("group", { name: "Group Friends" })).toBeTruthy();
    fireEvent.click(screen.getAllByRole("menuitem", { name: "CSV, Google layout (.csv)" })[1]);
    expect(apiDownload).toHaveBeenCalledWith("/contacts/export?format=csv&group=g1", "contacts.csv");
    expect(screen.queryByRole("menu")).toBeNull();
  });

  it("has only all contacts without a group", () => {
    renderWithIntl(<ExportMenu />);
    fireEvent.click(screen.getByRole("button", { name: "Export contacts" }));
    expect(screen.getAllByRole("menuitem")).toHaveLength(2);
    fireEvent.click(screen.getByRole("menuitem", { name: "vCard (.vcf)" }));
    expect(apiDownload).toHaveBeenCalledWith("/contacts/export", "contacts.vcf");
  });
});

describe("importing a CSV file from the contacts panel", () => {
  it("opens the mapping step for an unknown layout and sends the file again with the mapping", () => {
    importMutate.mockImplementationOnce((_v: unknown, opts?: { onSuccess?: (r: unknown) => void }) => opts?.onSuccess?.(needed));
    const { container } = renderWithIntl(<ContactsPanel />, { wrapper });
    const input = container.querySelector('input[type="file"]') as HTMLInputElement;
    expect(input.accept).toContain(".csv");
    const file = new File(["Kontakt,Adress,Tfn\n"], "export.csv", { type: "text/csv" });
    fireEvent.change(input, { target: { files: [file] } });
    expect(importMutate).toHaveBeenCalledWith({ file }, expect.anything());

    fireEvent.change(screen.getByLabelText("Kontakt"), { target: { value: "name" } });
    fireEvent.click(screen.getByRole("button", { name: "Import" }));
    expect(importMutate).toHaveBeenLastCalledWith({ file, mapping: { columns: ["name", "ignore", "ignore"], header: true } }, expect.anything());
  });

  it("exports the group chosen in the chips", () => {
    groups.list = [{ id: "g1", name: "Friends", member_count: 1, created_at: "", updated_at: "" }];
    renderWithIntl(<ContactsPanel />, { wrapper });
    fireEvent.click(screen.getByRole("button", { name: /Friends/ }));
    fireEvent.click(screen.getByRole("button", { name: "Export contacts" }));
    fireEvent.click(screen.getAllByRole("menuitem", { name: "vCard (.vcf)" })[1]);
    expect(apiDownload).toHaveBeenCalledWith("/contacts/export?group=g1", "contacts.vcf");
  });
});

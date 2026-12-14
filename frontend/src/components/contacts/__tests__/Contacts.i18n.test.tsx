import { fireEvent, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeAll, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import { renderWithIntl } from "@/test/intl";
import type { Contact, ContactGroup } from "@/types/contact";

const contact: Contact = {
  id: "c1",
  email: "anna@example.com",
  name: "Anna Andersson",
  company: "",
  notes: "",
  is_favorite: false,
  last_contacted: null,
  contact_count: 3,
  source: "imported",
  created_at: "2026-01-02T10:00:00Z",
  updated_at: "2026-01-02T10:00:00Z",
};
const group: ContactGroup = { id: "g1", name: "Jobb", member_count: 1, created_at: "", updated_at: "" };

// No exit animations: the detail pane swaps at once.
vi.mock("framer-motion", async (importOriginal) => {
  const actual = await importOriginal<typeof import("framer-motion")>();
  return { ...actual, AnimatePresence: ({ children }: { children: ReactNode }) => <>{children}</> };
});

const mutation = { mutate: vi.fn(), isPending: false, isSuccess: false, data: undefined };

const bookList = vi.hoisted(() => ({ list: [{ id: 21, name: "Jobbet", account: "Nextcloud", can_write: true }] }));
vi.mock("@/hooks/useAllContacts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/hooks/useAllContacts")>();
  return { ...actual, useAllContacts: () => ({ data: [contact], isLoading: false, error: null }) };
});
vi.mock("@/hooks/useContacts", () => ({
  useCreateContact: () => mutation,
  useDeleteContact: () => mutation,
  useImportContacts: () => mutation,
  useUpdateContact: () => mutation,
  useSetFavorite: () => mutation,
  useContactBooks: () => ({ data: bookList.list }),
}));

vi.mock("@/hooks/useContactGroups", () => ({
  useContactGroups: () => ({ data: { groups: [group] } }),
  useCreateGroup: () => mutation,
  useUpdateGroup: () => mutation,
  useDeleteGroup: () => mutation,
  useGroupMembers: () => ({ data: undefined }),
  useGroupsMembers: () => new Map(),
  useAddGroupMember: () => mutation,
  useRemoveGroupMember: () => mutation,
}));

vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => false }));
vi.mock("@/lib/api", () => ({ apiGet: vi.fn(async () => ({ members: [] })), apiDownload: vi.fn() }));

import { ContactsPanel } from "../ContactsPanel";
import { ContactCard } from "../ContactCard";
import { ContactDialog } from "../ContactDialog";
import { GroupDialog } from "../GroupDialog";

function wrapper({ children }: { children: ReactNode }) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

beforeAll(() => {
  // jsdom has no ResizeObserver (the cards fill the pane) nor scrollIntoView.
  globalThis.ResizeObserver ??= class {
    observe() {}
    disconnect() {}
    unobserve() {}
  } as unknown as typeof ResizeObserver;
  Element.prototype.scrollIntoView ??= function () {};
});

describe("Contacts in Swedish", () => {
  it("shows the panel, the index and the cards", () => {
    renderWithIntl(<ContactsPanel />, { locale: "sv", wrapper });
    expect(screen.getByRole("heading", { name: "Kontakter" })).toBeTruthy();
    expect(screen.getByPlaceholderText("Sök kontakter…")).toBeTruthy();
    expect(screen.getByLabelText("Importera kontakter (.vcf, .csv)")).toBeTruthy();
    expect(screen.getByLabelText("Ny grupp")).toBeTruthy();
    // One chip row: All once, the address book, the group; the search help.
    const filter = screen.getByRole("group", { name: "Filter" });
    expect(Array.from(filter.querySelectorAll("button")).map((b) => b.textContent).filter(Boolean)).toEqual(["Alla (1)", "Rave(1)", "Jobbet · Nextcloud(0)", "Jobb(1)"]);
    fireEvent.click(screen.getByRole("button", { name: "Sökhjälp" }));
    expect(screen.getByRole("dialog", { name: "Sökoperatorer" }).textContent).toContain("Medlemmar i en grupp");
    const rail = screen.getByRole("toolbar", { name: "Alfabetiskt register" });
    expect(rail.querySelector("[aria-label='Gå till bokstaven Å']")).toBeTruthy();
    expect(rail.querySelector("[aria-label='Gå till siffror och symboler']")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Visa Anna Andersson" })).toBeTruthy();
  });

  it("shows a contact's card", () => {
    renderWithIntl(<ContactsPanel />, { locale: "sv", wrapper });
    fireEvent.click(screen.getByRole("button", { name: "Visa Anna Andersson" }));
    expect(screen.getByLabelText("Redigera kontakt")).toBeTruthy();
    expect(screen.getByLabelText("Lägg till i favoriter")).toBeTruthy();
    expect(screen.getByText("3 interaktioner")).toBeTruthy();
    expect(screen.getByText("Importerad")).toBeTruthy();
    expect(screen.getByText(/^Skapad /)).toBeTruthy();
    fireEvent.click(screen.getByLabelText("Ta bort kontakt"));
    expect(screen.getByText("Vill du ta bort den här kontakten?")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Ta bort" })).toBeTruthy();
  });

  it("names the address book and account a contact comes from, with its phones and addresses", () => {
    const linked: Contact = {
      ...contact,
      source: "carddav",
      book_id: 21,
      email_kind: { types: ["work"] },
      phones: [
        { value: "+46 70 1", types: ["cell"] },
        { value: "+46 8 2", types: ["work", "fax"] },
        { value: "+46 8 3", types: [] },
        { value: "+46 8 4", types: [], label: "Mormor" },
      ],
      emails: [{ value: "anna@home.example", types: ["home"] }],
    };
    renderWithIntl(<ContactCard contact={linked} onDelete={vi.fn()} isDeleting={false} />, { locale: "sv", wrapper });
    // The book alone, the full text as its tooltip.
    expect(screen.getByTestId("contact-source").textContent).toBe("Jobbet · Nextcloud");
    expect(screen.queryByTestId("contact-source-readonly")).toBeNull();
    expect(screen.getByTestId("contact-source").parentElement!.getAttribute("title")).toBe("Från adressboken Jobbet (Nextcloud)");
    expect(screen.getByRole("link", { name: "Ring +46 70 1 (Mobil)" }).getAttribute("href")).toBe("tel:+46701");
    expect(screen.getByRole("link", { name: "Ring +46 8 2 (Fax arbete)" })).toBeTruthy();
    expect(screen.getByRole("link", { name: "Ring +46 8 3" })).toBeTruthy();
    expect(screen.getByRole("link", { name: "Ring +46 8 4 (Mormor)" })).toBeTruthy();
    // Each number has the icon of its kind: a mobile, a fax, a phone.
    const icon = (n: string) => screen.getByRole("link", { name: new RegExp(`^Ring \\${n}`) }).closest("div")!.querySelector("svg")!.getAttribute("class");
    expect(icon("+46 70 1")).toContain("lucide-smartphone");
    expect(icon("+46 8 2")).toContain("lucide-printer");
    expect(icon("+46 8 3")).toContain("lucide-phone");
    // Each kind its own icon: home and work addresses too, a number without a kind a phone.
    const iconOf = (text: string) => screen.getByText(text).closest("div")!.querySelector("svg")!.getAttribute("class");
    expect(iconOf("anna@home.example")).toContain("lucide-house");
    expect(iconOf(contact.email)).toContain("lucide-briefcase");
    expect(screen.getByText("anna@home.example")).toBeTruthy();
    expect(screen.getByText("Hem")).toBeTruthy();
    expect(screen.getByText("Arbete")).toBeTruthy();
  });

  it("shows the new-contact dialog", () => {
    renderWithIntl(<ContactDialog open onClose={vi.fn()} onSubmit={vi.fn()} isPending={false} />, { locale: "sv" });
    expect(screen.getByRole("heading", { name: "Ny kontakt" })).toBeTruthy();
    expect(screen.getByLabelText("Namn")).toBeTruthy();
    expect(screen.getByLabelText(/E-postadress/)).toBeTruthy();
    expect(screen.getByLabelText("Företag")).toBeTruthy();
    expect(screen.getByLabelText("Anteckningar")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Skapa kontakt" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Avbryt" })).toBeTruthy();
  });

  it("shows the group dialog", () => {
    renderWithIntl(<GroupDialog open onClose={vi.fn()} onSubmit={vi.fn()} isPending={false} title="Ny grupp" />, {
      locale: "sv",
    });
    expect(screen.getByLabelText("Gruppnamn")).toBeTruthy();
    expect(screen.getByPlaceholderText("t.ex. Jobb, Familj, Vänner")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Spara" })).toBeTruthy();
  });

  it("names the account too when two accounts have a book of that name; shows birthday and postal addresses", () => {
    bookList.list = [
      { id: 21, name: "Jobbet", account: "Nextcloud", can_write: true },
      { id: 31, name: "Jobbet", account: "iCloud", can_write: true },
    ];
    const linked: Contact = {
      ...contact,
      source: "carddav",
      book_id: 21,
      birthday: "--04-12",
      addresses: [{ street: "Storgatan 1\nLgh 1102", city: "Stockholm", region: "", postal_code: "111 22", country: "Sverige", types: ["home"] }],
    };
    renderWithIntl(<ContactCard contact={linked} onDelete={vi.fn()} isDeleting={false} />, { locale: "sv", wrapper });
    expect(screen.getByTestId("contact-source").textContent).toBe("Jobbet · Nextcloud");
    expect(screen.getByTestId("contact-birthday").textContent).toMatch(/^12 april$/i);
    const address = screen.getByTestId("contact-address");
    expect(Array.from(address.querySelectorAll("span.block")).map((l) => l.textContent)).toEqual(["Lgh 1102", "111 22 Stockholm", "Sverige"]);
    expect(address.textContent).toContain("Storgatan 1Hem");
    bookList.list = [{ id: 21, name: "Jobbet", account: "Nextcloud", can_write: true }];
  });
});

import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterAll, beforeAll, beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import type { Contact, ContactBook, ContactGroup } from "@/types/contact";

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

const state = vi.hoisted(() => ({
  contacts: [] as Contact[],
  groups: [] as ContactGroup[],
  books: [] as ContactBook[],
  members: undefined as { members: { id: string }[] } | undefined,
  mobile: false,
  networks: new Map<string, Set<string>>(),
}));

// No exit animations: panes swap at once.
vi.mock("framer-motion", async (importOriginal) => {
  const actual = await importOriginal<typeof import("framer-motion")>();
  return { ...actual, AnimatePresence: ({ children }: { children: ReactNode }) => <>{children}</> };
});

vi.mock("@/hooks/useAllContacts", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/hooks/useAllContacts")>();
  return { ...actual, useAllContacts: () => ({ data: state.contacts, isLoading: false, error: null }) };
});

const deleteMutate = vi.fn((_id: string, opts?: { onSuccess?: () => void }) => opts?.onSuccess?.());
const mutation = { mutate: vi.fn(), mutateAsync: vi.fn(async () => ({ created: 2, updated: 0, skipped: 0 })), isPending: false, isSuccess: false, data: undefined };
vi.mock("@/hooks/useContacts", () => ({
  useCreateContact: () => mutation,
  useDeleteContact: () => ({ ...mutation, mutate: deleteMutate }),
  useImportContacts: () => mutation,
  useUpdateContact: () => mutation,
  useSetFavorite: () => mutation,
  useContactBooks: () => ({ data: state.books }),
}));

vi.mock("@/hooks/useContactGroups", () => ({
  useContactGroups: () => ({ data: { groups: state.groups } }),
  useCreateGroup: () => mutation,
  useUpdateGroup: () => mutation,
  useDeleteGroup: () => mutation,
  useGroupMembers: (id: string | null) => ({ data: id ? state.members : undefined }),
  useGroupsMembers: (ids: string[]) =>
    new Map(state.members ? ids.map((id) => [id, new Set(state.members!.members.map((m) => m.id))]) : []),
  useAddGroupMember: () => mutation,
  useRemoveGroupMember: () => mutation,
}));

vi.mock("@/hooks/useContactNetworks", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/hooks/useContactNetworks")>();
  return { ...actual, useContactNetworks: () => state.networks };
});
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => state.mobile }));
vi.mock("@/lib/api", () => ({
  apiGet: vi.fn(async () => ({ groups: [] })),
  apiPost: vi.fn(async () => ({})),
  apiDelete: vi.fn(async () => ({})),
  apiPut: vi.fn(async () => ({})),
  apiDownload: vi.fn(),
  apiLinkUrl: (p: string) => `/api${p}`,
}));
vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn() }) }));

import { ContactsPanel } from "../ContactsPanel";
import { useUiStore } from "@/stores/useUiStore";
import { ContactMasonry } from "../ContactMasonry";

function wrapper({ children }: { children: ReactNode }) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

const jsdomOffsets = {
  offsetHeight: Object.getOwnPropertyDescriptor(HTMLElement.prototype, "offsetHeight"),
  offsetWidth: Object.getOwnPropertyDescriptor(HTMLElement.prototype, "offsetWidth"),
};

beforeAll(() => {
  globalThis.ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver;
  Element.prototype.scrollIntoView ??= function () {};
  // jsdom lays nothing out: give the list a height, so the virtual list has rows.
  for (const [prop, px] of [["offsetHeight", 600], ["offsetWidth", 360]] as const) {
    Object.defineProperty(HTMLElement.prototype, prop, {
      configurable: true,
      get(this: HTMLElement) {
        return this.dataset.testid === "contacts-list" ? px : 0;
      },
    });
  }
});

afterAll(() => {
  for (const [prop, d] of Object.entries(jsdomOffsets)) Object.defineProperty(HTMLElement.prototype, prop, d!);
});

const people = [
  contact("o", "Örjan Ek"),
  contact("b", "Bertil Berg", { company: "Acme" }),
  contact("a", "Anna Andersson"),
  contact("c", "Cecilia Carlsson", { phones: [{ value: "+46 70 123", types: ["cell"] }] }),
  contact("n", "", { email: "42@example.com" }),
];

beforeEach(() => {
  state.contacts = people;
  state.groups = [];
  state.books = [];
  state.members = undefined;
  state.networks = new Map();
  localStorage.clear();
  state.mobile = false;
  deleteMutate.mockClear();
  useUiStore.setState({ contactId: null, sharedContacts: null });
});

/** The names in the list, in its order. */
function listNames() {
  const list = screen.getByTestId("contacts-list");
  return Array.from(list.querySelectorAll("button span.truncate")).map((s) => s.textContent);
}

describe("ContactsPanel", () => {
  it("offers the duplicates only when there are some, with how many", async () => {
    const { apiGet } = await import("@/lib/api");
    vi.mocked(apiGet).mockImplementation(async (path: string) =>
      path === "/contacts/duplicates?count=1" ? { likely: 2, possible: 1 } : path === "/contacts/duplicates" ? { groups: [], dismissed: [], phone_country: { chosen: null, guessed: null } } : path === "/health" ? { capabilities: [] } : path === "/contacts/chat-suggestions" ? { available: false, suggestions: [], dismissed: [], links: [] } : { groups: [] },
    );
    render(<ContactsPanel />, { wrapper });
    const button = await screen.findByRole("button", { name: "3 possible duplicates" });
    fireEvent.click(button);
    expect(await screen.findByText("No duplicates found.")).toBeTruthy();
    expect(screen.queryByTestId("contacts-list")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Back to contacts" }));
    expect(screen.getByTestId("contacts-list")).toBeTruthy();
    vi.mocked(apiGet).mockImplementation(async () => ({ groups: [] }));
  });

  it("has no duplicates button without duplicates", async () => {
    render(<ContactsPanel />, { wrapper });
    await act(async () => {});
    expect(screen.queryByRole("button", { name: /possible duplicate/ })).toBeNull();
  });

  it("lists everyone in index order with letter headers and the rail", () => {
    render(<ContactsPanel />, { wrapper });
    expect(listNames()).toEqual(["42@example.com", "Anna Andersson", "Bertil Berg", "Cecilia Carlsson", "Örjan Ek"]);
    const list = screen.getByTestId("contacts-list");
    const headers = Array.from(list.querySelectorAll("div.bg-muted\\/50")).map((h) => h.textContent);
    expect(headers).toEqual(["#", "A", "B", "C", "Ö"]);
    const rail = screen.getByRole("toolbar", { name: "Alphabet index" });
    expect(within(rail).getByRole("button", { name: "Jump to letter D" }).getAttribute("aria-disabled")).toBe("true");
    expect(within(rail).getByRole("button", { name: "Jump to letter Ö" }).getAttribute("aria-disabled")).toBeNull();
  });

  it("jumps from the rail with the keyboard, the letter shown large", () => {
    render(<ContactsPanel />, { wrapper });
    const bubble = screen.getByTestId("letter-bubble");
    expect(bubble.getAttribute("aria-hidden")).toBe("true");
    expect(bubble.textContent).toBe("");
    const rail = screen.getByRole("toolbar", { name: "Alphabet index" });
    within(rail).getByRole("button", { name: "Jump to numbers and symbols" }).focus();
    fireEvent.keyDown(rail, { key: "End" });
    expect(document.activeElement?.textContent).toBe("Ö");
    fireEvent.click(document.activeElement!);
    expect(bubble.textContent).toBe("Ö");
  });

  it("filters by name, company and phone; says so when nothing matches", () => {
    render(<ContactsPanel />, { wrapper });
    const search = screen.getByRole("textbox", { name: "Search contacts…" });
    fireEvent.change(search, { target: { value: "acme" } });
    expect(listNames()).toEqual(["Bertil Berg"]);
    fireEvent.change(search, { target: { value: "70 12" } });
    expect(listNames()).toEqual(["Cecilia Carlsson"]);
    fireEvent.change(search, { target: { value: "nobody" } });
    expect(screen.getByText("No contacts found")).toBeTruthy();
    expect(screen.queryByRole("toolbar")).toBeNull();
    expect(screen.queryByText("Add your first contact")).toBeNull();
  });

  it("offers to add the first contact to an empty address book", () => {
    state.contacts = [];
    render(<ContactsPanel />, { wrapper });
    expect(screen.getByText("No contacts yet")).toBeTruthy();
    expect(screen.getByRole("button", { name: /Add your first contact/ })).toBeTruthy();
    expect(screen.queryByRole("toolbar")).toBeNull();
    expect(screen.queryAllByTestId("contact-mini-card")).toHaveLength(0);
  });

  it("shows a group's members only", () => {
    state.groups = [{ id: "g1", name: "Work", member_count: 2, created_at: "", updated_at: "" }];
    state.members = { members: [{ id: "c" }, { id: "a" }] };
    render(<ContactsPanel />, { wrapper });
    fireEvent.click(screen.getByText("Work"));
    expect(listNames()).toEqual(["Anna Andersson", "Cecilia Carlsson"]);
    state.members = { members: [] };
    fireEvent.click(screen.getByText("Work"));
    fireEvent.click(screen.getByText("Work"));
    expect(screen.getByText("No contacts in this group")).toBeTruthy();
  });

  it("shows cards from the list's top, the selected one in full (never cut off); a card selects", () => {
    render(<ContactsPanel />, { wrapper });
    const minis = screen.getAllByTestId("contact-mini-card");
    expect(minis[0].textContent).toContain("42@example.com");
    expect(screen.queryByTestId("contact-selected-card")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Show Bertil Berg" }));
    const full = screen.getByTestId("contact-selected-card");
    expect(within(full).getByRole("heading", { name: "Bertil Berg" })).toBeTruthy();
    expect(within(full).getByLabelText("Edit contact")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Show Bertil Berg" })).toBeNull();
  });

  it("lists contacts without an address by name or phone, their card without a compose button", () => {
    state.contacts = [
      ...people,
      contact("p", "Plumber", { email: "", phones: [{ value: "+46 8 555", types: ["work"] }] }),
      contact("x", "", { email: "", phones: [{ value: "070-2", types: [] }] }),
    ];
    render(<ContactsPanel />, { wrapper });
    expect(listNames()).toEqual(["42@example.com", "070-2", "Anna Andersson", "Bertil Berg", "Cecilia Carlsson", "Plumber", "Örjan Ek"]);
    expect(screen.getByTestId("contacts-list").textContent).toContain("+46 8 555");
    fireEvent.click(screen.getByRole("button", { name: "Show Plumber" }));
    const full = screen.getByTestId("contact-selected-card");
    expect(within(full).getByTestId("contact-lead-phone").textContent).toContain("+46 8 555");
    expect(within(full).queryByLabelText("Compose email")).toBeNull();
    expect(within(full).getAllByRole("link").filter((a) => a.getAttribute("href") === "tel:+468555")).toHaveLength(1);
  });

  it("keeps the selection while a search hides it", () => {
    render(<ContactsPanel />, { wrapper });
    fireEvent.click(screen.getByRole("button", { name: "Show Anna Andersson" }));
    const search = screen.getByRole("textbox", { name: "Search contacts…" });
    fireEvent.change(search, { target: { value: "bertil" } });
    expect(screen.queryByTestId("contact-selected-card")).toBeNull();
    fireEvent.change(search, { target: { value: "" } });
    expect(within(screen.getByTestId("contact-selected-card")).getByRole("heading", { name: "Anna Andersson" })).toBeTruthy();
  });

  it("drops the selection when the selected contact is deleted", () => {
    render(<ContactsPanel />, { wrapper });
    fireEvent.click(screen.getByRole("button", { name: "Show Anna Andersson" }));
    fireEvent.click(screen.getByLabelText("Delete contact"));
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    expect(deleteMutate).toHaveBeenCalledWith("a", expect.anything());
    expect(screen.queryByTestId("contact-selected-card")).toBeNull();
  });

  describe("on a phone", () => {
    beforeEach(() => {
      state.mobile = true;
    });

    it("shows the list, then a contact's card, then the list again", () => {
      render(<ContactsPanel />, { wrapper });
      expect(screen.queryAllByTestId("contact-mini-card")).toHaveLength(0);
      expect(screen.getByRole("toolbar", { name: "Alphabet index" })).toBeTruthy();
      fireEvent.click(within(screen.getByTestId("contacts-list")).getByText("Cecilia Carlsson"));
      expect(screen.queryByTestId("contacts-list")).toBeNull();
      expect(screen.getByTestId("contacts-detail-transition")).toBeTruthy();
      expect(screen.getByRole("heading", { name: "Cecilia Carlsson" })).toBeTruthy();
      fireEvent.click(screen.getByLabelText("Back to contacts"));
      expect(screen.getByTestId("contacts-list")).toBeTruthy();
    });

    it("keeps the open contact in the store (the URL): opening one is a step Back undoes, a link opens it", () => {
      render(<ContactsPanel />, { wrapper });
      fireEvent.click(within(screen.getByTestId("contacts-list")).getByText("Cecilia Carlsson"));
      expect(useUiStore.getState().contactId).toBe("c");
      // Back (the URL without the contact): the list.
      act(() => useUiStore.getState().setContact(null));
      expect(screen.getByTestId("contacts-list")).toBeTruthy();
      // A link to a contact (#/contacts/b): its card.
      act(() => useUiStore.getState().setContact("b"));
      expect(screen.getByRole("heading", { name: "Bertil Berg" })).toBeTruthy();
      // A link to one that is not there: the list.
      act(() => useUiStore.getState().setContact("gone"));
      expect(screen.getByTestId("contacts-list")).toBeTruthy();
    });

    it("has the round ＋ instead of New, hidden while a contact or the form is open", () => {
      render(<ContactsPanel />, { wrapper });
      expect(screen.queryByTestId("contacts-new")).toBeNull();
      fireEvent.click(screen.getByTestId("contacts-fab"));
      expect(screen.getByTestId("contact-dialog-content-transition")).toBeTruthy();
      expect(screen.queryByTestId("contacts-fab")).toBeNull();
      fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
      expect(screen.getByTestId("contacts-fab")).toBeTruthy();
      fireEvent.click(within(screen.getByTestId("contacts-list")).getByText("Cecilia Carlsson"));
      expect(screen.queryByTestId("contacts-fab")).toBeNull();
    });

    it("goes back to the list when the open contact disappears (deleted in its address book)", () => {
      const { rerender } = render(<ContactsPanel />, { wrapper });
      fireEvent.click(within(screen.getByTestId("contacts-list")).getByText("Cecilia Carlsson"));
      expect(screen.getByTestId("contacts-detail-transition")).toBeTruthy();
      state.contacts = people.filter((c) => c.id !== "c");
      rerender(<ContactsPanel />);
      expect(screen.queryByTestId("contacts-detail-transition")).toBeNull();
      expect(listNames()).not.toContain("Cecilia Carlsson");
    });
  });
});

describe("ContactsPanel search", () => {
  it("clears the search with the × button and with Escape", () => {
    render(<ContactsPanel />, { wrapper });
    const search = screen.getByRole("textbox", { name: "Search contacts…" }) as HTMLInputElement;
    expect(screen.queryByRole("button", { name: "Clear search" })).toBeNull();
    fireEvent.change(search, { target: { value: "acme" } });
    expect(listNames()).toEqual(["Bertil Berg"]);
    fireEvent.click(screen.getByRole("button", { name: "Clear search" }));
    expect(search.value).toBe("");
    expect(document.activeElement).toBe(search);
    expect(listNames()).toHaveLength(5);
    fireEvent.change(search, { target: { value: "anna" } });
    const escape = new KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
    act(() => {
      search.dispatchEvent(escape);
    });
    expect(escape.defaultPrevented).toBe(true);
    expect(search.value).toBe("");
    expect(screen.queryByRole("button", { name: "Clear search" })).toBeNull();
  });
});

describe("ContactsPanel filter chips", () => {
  const work: ContactBook = { id: 1, name: "Work", account: "Nextcloud", can_write: true, kind: "carddav" };
  const google: ContactBook = { id: 2, name: "Contacts", account: "me@example.com", can_write: false, kind: "google" };
  const linked = [
    contact("o", "Örjan Ek", { book_id: 1, source: "carddav", is_favorite: true }),
    contact("b", "Bertil Berg", { company: "Acme", book_id: 2, source: "google" }),
    contact("a", "Anna Andersson", { is_favorite: true }),
    contact("c", "Cecilia Carlsson", { book_id: 1, source: "carddav", company: "Acme" }),
  ];
  const row = () => screen.getByRole("group", { name: "Filter" });
  const chips = () => within(row()).getAllByRole("button").map((b) => b.textContent).filter(Boolean);

  beforeEach(() => {
    state.contacts = linked;
    state.books = [work, google];
  });

  it("is one row with All once: favourites, sources, chat networks, groups", () => {
    state.groups = [{ id: "g1", name: "Team", member_count: 3, created_at: "", updated_at: "" }];
    state.networks = new Map([
      ["a", new Set(["whatsapp", "signal"])],
      ["b", new Set(["whatsapp"])],
      // Linked, but without a direct chat to name the network: no chip of its own.
      ["c", new Set([""])],
    ]);
    render(<ContactsPanel />, { wrapper });
    expect(screen.getAllByTestId("contacts-filter")).toHaveLength(1);
    expect(chips()).toEqual([
      "All (4)",
      "Favourites (2)",
      "Rave(1)",
      "Work · Nextcloud(2)",
      "Google · me@example.com(1)",
      "Signal(1)",
      "WhatsApp(2)",
      "Team(3)",
    ]);
    expect(within(row()).getAllByRole("button", { name: /^All/ })).toHaveLength(1);
    expect(within(row()).getAllByTestId("network-icon").map((i) => i.dataset.network)).toEqual(["signal", "whatsapp"]);
    // Scrolls sideways rather than taking several lines, on a computer too.
    expect(row().className).toContain("overflow-x-auto");
    expect(row().className).not.toContain("flex-wrap");
  });

  it("is hidden with nothing to choose; no network chips while chat is off", () => {
    state.books = [];
    state.contacts = people;
    render(<ContactsPanel />, { wrapper });
    expect(screen.queryByTestId("contacts-filter")).toBeNull();
    expect(screen.queryAllByTestId("contact-source-icon")).toHaveLength(0);
  });

  it("chooses one chip at a time, combined with the search, and remembers it", () => {
    state.groups = [{ id: "g1", name: "Team", member_count: 3, created_at: "", updated_at: "" }];
    state.members = { members: [{ id: "a" }, { id: "c" }, { id: "o" }] };
    const { unmount } = render(<ContactsPanel />, { wrapper });
    fireEvent.click(within(row()).getByRole("button", { name: /Rave/ }));
    expect(listNames()).toEqual(["Anna Andersson"]);
    fireEvent.click(within(row()).getByRole("button", { name: /Work · Nextcloud/ }));
    expect(listNames()).toEqual(["Cecilia Carlsson", "Örjan Ek"]);
    expect(within(row()).getByRole("button", { name: /Work · Nextcloud/ }).className).toContain("bg-primary");
    expect(within(row()).getByRole("button", { name: /Rave/ }).className).not.toContain("bg-primary");
    fireEvent.change(screen.getByRole("textbox", { name: "Search contacts…" }), { target: { value: "acme" } });
    expect(listNames()).toEqual(["Cecilia Carlsson"]);
    expect(localStorage.getItem("rave-contacts-filter")).toBe("book:1");
    // A group: its members only.
    fireEvent.click(screen.getByText("Team"));
    expect(localStorage.getItem("rave-contacts-filter")).toBe("group:g1");
    unmount();
    render(<ContactsPanel />, { wrapper });
    expect(listNames()).toEqual(["Anna Andersson", "Cecilia Carlsson", "Örjan Ek"]);
    // Clicked again: everyone.
    fireEvent.click(screen.getByText("Team"));
    expect(listNames()).toHaveLength(4);
    expect(localStorage.getItem("rave-contacts-filter")).toBe("all");
    fireEvent.click(within(row()).getByRole("button", { name: /Favourites/ }));
    expect(listNames()).toEqual(["Anna Andersson", "Örjan Ek"]);
    fireEvent.click(within(row()).getByRole("button", { name: /^All/ }));
    expect(listNames()).toHaveLength(4);
  });

  it("filters by a chat network", () => {
    state.networks = new Map([
      ["a", new Set(["whatsapp"])],
      ["c", new Set(["whatsapp", "signal"])],
    ]);
    render(<ContactsPanel />, { wrapper });
    fireEvent.click(within(row()).getByRole("button", { name: /WhatsApp/ }));
    expect(listNames()).toEqual(["Anna Andersson", "Cecilia Carlsson"]);
    expect(localStorage.getItem("rave-contacts-filter")).toBe("net:whatsapp");
    fireEvent.click(within(row()).getByRole("button", { name: /Signal/ }));
    expect(listNames()).toEqual(["Cecilia Carlsson"]);
  });

  it("carries over the old rows' choice once, the group row's first", () => {
    localStorage.setItem("rave-contacts-source", "book:1");
    localStorage.setItem("rave-contacts-group", "favorites");
    const first = render(<ContactsPanel />, { wrapper });
    expect(listNames()).toEqual(["Anna Andersson", "Örjan Ek"]);
    expect(localStorage.getItem("rave-contacts-filter")).toBe("favorites");
    expect(localStorage.getItem("rave-contacts-source")).toBeNull();
    expect(localStorage.getItem("rave-contacts-group")).toBeNull();
    first.unmount();
    localStorage.clear();
    localStorage.setItem("rave-contacts-source", "rave");
    render(<ContactsPanel />, { wrapper });
    expect(listNames()).toEqual(["Anna Andersson"]);
  });

  it("shows everyone when the remembered chip is gone", () => {
    for (const gone of ["book:99", "group:gone", "net:telegram"]) {
      localStorage.setItem("rave-contacts-filter", gone);
      const r = render(<ContactsPanel />, { wrapper });
      expect(listNames(), gone).toHaveLength(4);
      expect(within(row()).getByRole("button", { name: /^All/ }).className).toContain("bg-primary");
      r.unmount();
    }
    localStorage.setItem("rave-contacts-filter", "favorites");
    state.contacts = linked.map((c) => ({ ...c, is_favorite: false }));
    render(<ContactsPanel />, { wrapper });
    expect(listNames()).toHaveLength(4);
    expect(chips()).not.toContain("Favourites (2)");
  });

  it("marks where each contact is kept, in the list and on the cards", () => {
    render(<ContactsPanel />, { wrapper });
    const list = screen.getByTestId("contacts-list");
    const row = (name: string) => within(list).getByText(name).closest("button")!;
    expect(row("Anna Andersson").querySelector("[data-testid='contact-source-icon']")).toBeNull();
    const g = within(row("Bertil Berg")).getByRole("img", { name: "From Google (me@example.com) · read-only" });
    expect(g.getAttribute("title")).toBe("From Google (me@example.com) · read-only");
    expect(g.querySelector("svg[data-icon='google']")).toBeTruthy();
    const book = within(row("Örjan Ek")).getByRole("img", { name: "From address book Work (Nextcloud)" });
    expect(book.querySelector("svg")!.getAttribute("class")).toContain("lucide-book-user");
    const mini = screen.getByRole("button", { name: "Show Bertil Berg" });
    expect(within(mini).getByTestId("contact-source-icon").getAttribute("data-kind")).toBe("google");
    expect(within(screen.getByRole("button", { name: "Show Anna Andersson" })).queryByTestId("contact-source-icon")).toBeNull();
    // The full card: the book under the name; a read-only one says so.
    fireEvent.click(mini);
    const full = screen.getByTestId("contact-selected-card");
    expect(within(full).getByTestId("contact-source").textContent).toBe("Google · me@example.com");
    expect(within(full).getByTestId("contact-source-readonly").textContent).toBe("read-only");
  });

  it("stars a read-only book's contact from its card (the star is Rave's)", () => {
    state.books = [{ id: 1, name: "Shared", account: "Server", can_write: false, kind: "carddav" }];
    state.contacts = [contact("r", "Rut Read", { book_id: 1, source: "carddav" })];
    mutation.mutate.mockClear();
    render(<ContactsPanel />, { wrapper });
    fireEvent.click(screen.getByRole("button", { name: "Show Rut Read" }));
    const card = screen.getByTestId("contact-selected-card");
    expect(within(card).getByTestId("contact-source-readonly")).toBeTruthy();
    const star = within(card).getByRole("button", { name: "Add to favourites" });
    fireEvent.click(star);
    expect(mutation.mutate).toHaveBeenCalledWith({ id: "r", is_favorite: true }, expect.anything());
    expect(within(card).getByRole("button", { name: "Remove from favourites" }).getAttribute("aria-pressed")).toBe("true");
  });
});

describe("ContactsPanel search operators", () => {
  const search = () => screen.getByRole("textbox", { name: "Search contacts…" }) as HTMLInputElement;
  const type = (q: string) => fireEvent.change(search(), { target: { value: q } });

  beforeEach(() => {
    state.books = [{ id: 2, name: "Contacts", account: "me@example.com", can_write: false, kind: "google" }];
    state.contacts = [
      contact("a", "Anna Andersson", { is_favorite: true, phones: [{ value: "+46 70 1", types: [] }] }),
      contact("b", "Bertil Berg", { book_id: 2, source: "google", notes: "Book club" }),
      contact("c", "Cecilia Carlsson", { email: "", phones: [{ value: "+46 70 2", types: [] }] }),
    ];
    state.groups = [{ id: "g1", name: "Book club", member_count: 1, created_at: "", updated_at: "" }];
    state.members = { members: [{ id: "b" }] };
    state.networks = new Map([["c", new Set(["signal"])]]);
  });

  it("narrows by operators, with words and the chip", () => {
    render(<ContactsPanel />, { wrapper });
    type("is:starred");
    expect(listNames()).toEqual(["Anna Andersson"]);
    type("has:phone");
    expect(listNames()).toEqual(["Anna Andersson", "Cecilia Carlsson"]);
    type("has:phone -has:email");
    expect(listNames()).toEqual(["Cecilia Carlsson"]);
    type("in:google");
    expect(listNames()).toEqual(["Bertil Berg"]);
    type('group:"Book club"');
    expect(listNames()).toEqual(["Bertil Berg"]);
    type("network:signal");
    expect(listNames()).toEqual(["Cecilia Carlsson"]);
    type("has:phone anna");
    expect(listNames()).toEqual(["Anna Andersson"]);
    fireEvent.click(within(screen.getByRole("group", { name: "Filter" })).getByRole("button", { name: /Signal/ }));
    expect(screen.getByText("No contacts found")).toBeTruthy();
  });

  it("lists the operators in a help panel; one clicked goes into the field", () => {
    render(<ContactsPanel />, { wrapper });
    type("anna");
    fireEvent.click(screen.getByRole("button", { name: "Search help" }));
    const tips = screen.getByRole("dialog", { name: "Search operators" });
    expect(within(tips).getAllByRole("button").map((b) => b.querySelector("code")!.textContent)).toEqual([
      "is:favourite",
      "in:",
      "network:",
      "group:",
      "has:",
      "-operator:",
    ]);
    fireEvent.click(within(tips).getByText("has:"));
    expect(search().value).toBe("anna has:phone");
    expect(screen.queryByRole("dialog", { name: "Search operators" })).toBeNull();
  });

  it("leaves network: out of the help while no contact is linked in chat", () => {
    state.networks = new Map();
    render(<ContactsPanel />, { wrapper });
    fireEvent.click(screen.getByRole("button", { name: "Search help" }));
    expect(within(screen.getByRole("dialog", { name: "Search operators" })).queryByText("network:")).toBeNull();
  });
});

describe("ContactMasonry", () => {
  const many = Array.from({ length: 12 }, (_, i) => contact(`m${i}`, `Person ${String(i).padStart(2, "0")}`));
  const props = {
    contacts: many,
    onDelete: vi.fn(),
    isDeleting: false,
    groups: [],
    animationMode: "off" as const,
  };
  const shownNames = () => screen.getAllByTestId("contact-mini-card").map((c) => c.querySelector("span.truncate")!.textContent);

  it("starts at the given index", () => {
    const onSelect = vi.fn();
    render(<ContactMasonry {...props} start={3} selectedId={null} onSelect={onSelect} />, { wrapper });
    const names = shownNames();
    expect(names[0]).toBe("Person 03");
    expect(names).not.toContain("Person 02");
    fireEvent.click(screen.getByRole("button", { name: "Show Person 04" }));
    expect(onSelect).toHaveBeenCalledWith(many[4]);
  });

  it("shows the selected contact as the full card", () => {
    render(<ContactMasonry {...props} start={3} selectedId="m4" onSelect={vi.fn()} />, { wrapper });
    expect(shownNames()[0]).toBe("Person 03");
    const full = screen.getByTestId("contact-selected-card");
    expect(within(full).getByRole("heading", { name: "Person 04" })).toBeTruthy();
    expect(within(full).getByLabelText("Edit contact")).toBeTruthy();
  });

  it("follows a new start once the list rests", () => {
    vi.useFakeTimers();
    try {
      const { rerender } = render(<ContactMasonry {...props} start={0} selectedId={null} onSelect={vi.fn()} />, { wrapper });
      expect(shownNames()[0]).toBe("Person 00");
      rerender(<ContactMasonry {...props} start={5} selectedId={null} onSelect={vi.fn()} />);
      expect(shownNames()[0]).toBe("Person 00");
      act(() => {
        vi.advanceTimersByTime(150);
      });
      expect(shownNames()[0]).toBe("Person 05");
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("ContactsPanel: merging two contacts chosen by hand", () => {
  const row = (name: string) => screen.getAllByTestId("contact-row").find((r) => r.textContent?.includes(name))!;
  const dataTransfer = () => ({ setData: vi.fn(), getData: vi.fn(), effectAllowed: "", dropEffect: "" });
  // The preview of two contacts: the first kept.
  // Two contacts of different address books: linked, not merged.
  const crossBooks = (a: Contact, b: Contact) => a.book_id != null && b.book_id != null && a.book_id !== b.book_id;
  const preview = (survivor: Contact, other: Contact) => ({
    members: [survivor, other],
    score: 0,
    likely: false,
    reasons: [],
    token: "tok",
    mergeable: !crossBooks(survivor, other),
    linkable: crossBooks(survivor, other),
    blocked: crossBooks(survivor, other) ? "books" : undefined,
    defaults: { name: survivor.name, emails: [{ value: survivor.email, types: [] }, { value: other.email, types: [] }], phones: [], company: "", birthday: "", notes: "", addresses: [], photo_from: "" },
    conflicts: ["name"],
  });

  beforeEach(async () => {
    const { apiGet, apiPost } = await import("@/lib/api");
    vi.mocked(apiGet).mockClear();
    vi.mocked(apiPost).mockClear();
    vi.mocked(apiGet).mockImplementation(async (path: string) => {
      const m = /^\/contacts\/merge\/preview\?survivor=(\w+)&other=(\w+)$/.exec(path);
      if (m) return preview([...people, ...state.contacts].find((p) => p.id === m[1])!, [...people, ...state.contacts].find((p) => p.id === m[2])!);
      if (path === "/health") return { capabilities: [] };
      return { groups: [] };
    });
    vi.mocked(apiPost).mockImplementation(async () => ({ id: 5, survivor: people[1], removed: ["a"] }));
  });

  it("merges a contact dragged onto another, the one dropped on kept", async () => {
    const { apiGet, apiPost } = await import("@/lib/api");
    render(<ContactsPanel />, { wrapper });
    const dt = dataTransfer();
    fireEvent.dragStart(row("Anna Andersson"), { dataTransfer: dt });
    expect(dt.setData).toHaveBeenCalledWith("application/x-rave-contact", "a");
    fireEvent.dragOver(row("Bertil Berg"), { dataTransfer: dt });
    expect(row("Bertil Berg").className).toContain("ring-primary");
    // Not onto itself.
    fireEvent.dragOver(row("Anna Andersson"), { dataTransfer: dt });
    expect(row("Anna Andersson").className).not.toContain("ring-primary");
    fireEvent.drop(row("Bertil Berg"), { dataTransfer: dt });
    expect(row("Bertil Berg").className).not.toContain("ring-primary");
    await waitFor(() => expect(apiGet).toHaveBeenCalledWith("/contacts/merge/preview?survivor=b&other=a"));
    const dialog = await screen.findByRole("dialog");
    expect(within(dialog).getByText("Will be deleted: Anna Andersson")).toBeTruthy();
    fireEvent.click(within(dialog).getByText("Merge"));
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith("/contacts/merge", expect.objectContaining({ members: ["b", "a"], survivor: "b", token: "tok" })));
  });

  it("drops the highlight when the drag is cancelled with Escape", async () => {
    const { apiGet } = await import("@/lib/api");
    render(<ContactsPanel />, { wrapper });
    const dt = dataTransfer();
    fireEvent.dragStart(row("Anna Andersson"), { dataTransfer: dt });
    fireEvent.dragOver(row("Bertil Berg"), { dataTransfer: dt });
    expect(row("Bertil Berg").className).toContain("ring-primary");
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    expect(row("Bertil Berg").className).not.toContain("ring-primary");
    expect(row("Anna Andersson").className).not.toContain("opacity-50");
    expect(vi.mocked(apiGet).mock.calls.some(([p]) => String(p).startsWith("/contacts/merge/preview"))).toBe(false);
  });

  it("merges with a contact picked in the menu's search, by keyboard", async () => {
    const { apiGet } = await import("@/lib/api");
    render(<ContactsPanel />, { wrapper });
    fireEvent.contextMenu(row("Anna Andersson"), { clientX: 10, clientY: 10 });
    fireEvent.click(screen.getByRole("menuitem", { name: "Merge with…" }));
    const picker = screen.getByRole("dialog", { name: "Merge Anna Andersson with…" });
    const search = within(picker).getByLabelText("Search contacts");
    // Not the contact itself.
    fireEvent.change(search, { target: { value: "anna" } });
    expect(within(picker).getByText("No contacts found.")).toBeTruthy();
    fireEvent.change(search, { target: { value: "cecilia" } });
    fireEvent.keyDown(search, { key: "Enter" });
    await waitFor(() => expect(apiGet).toHaveBeenCalledWith("/contacts/merge/preview?survivor=c&other=a"));
    expect(await screen.findByText("Will be deleted: Anna Andersson")).toBeTruthy();
  });

  it("opens Merge with… from a contact's card on a phone", () => {
    state.mobile = true;
    render(<ContactsPanel />, { wrapper });
    fireEvent.click(row("Bertil Berg"));
    fireEvent.click(screen.getByRole("button", { name: "Merge with…" }));
    expect(screen.getByRole("dialog", { name: "Merge Bertil Berg with…" })).toBeTruthy();
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("folds a contact into an address book's card either way; two cards of one book are not merged, said why", async () => {
    const { apiGet } = await import("@/lib/api");
    state.books = [{ id: 3, account_id: 1, name: "Work", remote_id: "w", enabled: true, kind: "carddav" } as unknown as ContactBook];
    state.contacts = [...people, contact("k", "Kim Lind", { book_id: 3, source: "carddav" }), contact("l", "Lo Lind", { book_id: 3, source: "carddav" })];
    render(<ContactsPanel />, { wrapper });
    expect(row("Kim Lind").getAttribute("draggable")).toBe("true");
    // Anna onto Kim's card: allowed.
    let dt = dataTransfer();
    fireEvent.dragStart(row("Anna Andersson"), { dataTransfer: dt });
    fireEvent.dragOver(row("Kim Lind"), { dataTransfer: dt });
    expect(row("Kim Lind").className).toContain("ring-primary");
    fireEvent.drop(row("Kim Lind"), { dataTransfer: dt });
    await waitFor(() => expect(apiGet).toHaveBeenCalledWith("/contacts/merge/preview?survivor=k&other=a"));
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "Escape" });
    // Kim's card onto Lo's card: no drop, and why.
    dt = dataTransfer();
    fireEvent.dragStart(row("Kim Lind"), { dataTransfer: dt });
    fireEvent.dragOver(row("Lo Lind"), { dataTransfer: dt });
    expect(row("Lo Lind").className).not.toContain("ring-primary");
    expect(within(row("Lo Lind")).getByText("Two contacts of one address book cannot be merged in Rave yet.")).toBeTruthy();
    fireEvent.dragEnd(row("Kim Lind"), { dataTransfer: dt });
    expect(screen.queryByText("Two contacts of one address book cannot be merged in Rave yet.")).toBeNull();
    // Merge with… on a card: Rave's own contacts only.
    fireEvent.contextMenu(row("Kim Lind"), { clientX: 10, clientY: 10 });
    const item = screen.getByRole("menuitem");
    expect((item as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(item);
    const picker = screen.getByRole("dialog", { name: "Merge Kim Lind with…" });
    const search = within(picker).getByLabelText("Search contacts");
    fireEvent.change(search, { target: { value: "lo lind" } });
    expect(within(picker).getByText("No contacts found.")).toBeTruthy();
    fireEvent.change(search, { target: { value: "bertil" } });
    expect(within(picker).getByText("Bertil Berg")).toBeTruthy();
  });

  it("links a card dropped on a card of another address book as one person, writing nothing to either", async () => {
    const { apiGet, apiPost } = await import("@/lib/api");
    state.books = [
      { id: 3, account: "anna@example.com", name: "Contacts", can_write: true, kind: "google" },
      { id: 4, account: "Family", name: "Shared", can_write: false, kind: "carddav" },
    ];
    state.contacts = [...people, contact("k", "Kim Lind", { book_id: 3, source: "carddav" }), contact("l", "Kim Lind", { email: "kim@example.org", book_id: 4, source: "carddav" })];
    vi.mocked(apiPost).mockImplementation(async () => ({ id: 9, person: "p1", primary: state.contacts[5], members: ["k", "l"] }));
    render(<ContactsPanel />, { wrapper });
    const dt = dataTransfer();
    const [kim, lo] = screen.getAllByTestId("contact-row").filter((r) => r.textContent?.includes("Kim Lind"));
    fireEvent.dragStart(lo, { dataTransfer: dt });
    fireEvent.dragOver(kim, { dataTransfer: dt });
    expect(kim.className).toContain("ring-primary");
    fireEvent.drop(kim, { dataTransfer: dt });
    await waitFor(() => expect(apiGet).toHaveBeenCalledWith("/contacts/merge/preview?survivor=k&other=l"));
    const dialog = await screen.findByRole("dialog", { name: "Link as one person" });
    expect(within(dialog).getByText(/nothing is changed in or deleted from any address book/)).toBeTruthy();
    expect(within(dialog).getByText("(read-only)")).toBeTruthy();
    // Shown as the read-only one: fine, nothing is written to it.
    fireEvent.click(within(dialog).getAllByRole("radio")[1]);
    fireEvent.click(within(dialog).getByRole("button", { name: "Link" }));
    await waitFor(() => expect(apiPost).toHaveBeenCalledWith("/contacts/link", { members: ["k", "l"], primary: "l", token: "tok" }));
    expect(vi.mocked(apiPost).mock.calls.some(([p]) => p === "/contacts/merge")).toBe(false);
  });
});

describe("ContactsPanel: contacts linked as one person", () => {
  const books: ContactBook[] = [
    { id: 3, account: "anna@example.com", name: "Contacts", can_write: true, kind: "google" },
    { id: 4, account: "Family", name: "Shared", can_write: false, kind: "carddav" },
  ];
  const linkedPair = () => [
    ...people,
    contact("g", "Anna Berg", { book_id: 3, source: "carddav", person: { id: "p1", primary: true } }),
    contact("i", "Anna B.", { email: "anna@example.org", book_id: 4, source: "carddav", phones: [{ value: "+46 70 000 00 02", types: [] }], person: { id: "p1", primary: false } }),
  ];

  it("lists the person once, finds it by any of its contacts and filters by either book", () => {
    state.books = books;
    state.contacts = linkedPair();
    render(<ContactsPanel />, { wrapper });
    expect(listNames().filter((n) => n?.startsWith("Anna B"))).toEqual(["Anna Berg"]);
    fireEvent.change(screen.getByPlaceholderText(/search/i), { target: { value: "anna@example.org" } });
    expect(listNames()).toEqual(["Anna Berg"]);
    fireEvent.change(screen.getByPlaceholderText(/search/i), { target: { value: "in:shared" } });
    expect(listNames()).toEqual(["Anna Berg"]);
  });

  it("shows the other contact on the card, with its book, and unlinks", async () => {
    const { apiDelete, apiPut } = await import("@/lib/api");
    state.mobile = true;
    state.books = books;
    state.contacts = linkedPair();
    render(<ContactsPanel />, { wrapper });
    fireEvent.click(screen.getAllByTestId("contact-row").find((r) => r.textContent?.includes("Anna Berg"))!);
    const linked = screen.getByTestId("contact-linked");
    expect(within(linked).getByText("Also in another address book (linked)")).toBeTruthy();
    const member = within(linked).getByTestId("contact-linked-member");
    expect(within(member).getByText("Shared · Family")).toBeTruthy();
    expect(within(member).getByText("read-only")).toBeTruthy();
    expect(within(member).getByText("anna@example.org")).toBeTruthy();
    // Addresses wrap after the @ and before a dot, never mid-word.
    const mail = within(member).getByRole("link", { name: "anna@example.org" });
    expect(mail.getAttribute("href")).toBe("mailto:anna@example.org");
    expect(mail.querySelectorAll("wbr")).toHaveLength(2);
    expect(mail.outerHTML).not.toContain("break-all");
    expect(within(member).getByText("+46 70 000 00 02")).toBeTruthy();
    // A read-only book's contact is not edited here.
    expect(within(member).queryByRole("button", { name: /^Edit in/ })).toBeNull();
    fireEvent.click(within(member).getByRole("button", { name: "Show as this" }));
    await waitFor(() => expect(apiPut).toHaveBeenCalledWith("/contacts/people/p1/primary", { member: "i" }));
    fireEvent.click(within(linked).getByRole("button", { name: "Unlink" }));
    await waitFor(() => expect(apiDelete).toHaveBeenCalledWith("/contacts/people/p1"));
  });
});

describe("ContactsPanel: contacts shared to Rave", () => {
  const card = (name: string, email: string) => ({ name, emails: [{ types: [], value: email }], phones: [], company: "" });

  it("a desktop has a New contact button and no round ＋", () => {
    render(<ContactsPanel />, { wrapper });
    expect(screen.getByTestId("contacts-new").textContent).toContain("New contact");
    expect(screen.queryByTestId("contacts-fab")).toBeNull();
  });

  it("the New contact button leaves the room to the title: named by aria-label and tooltip, its label only in a wide header", () => {
    render(<ContactsPanel />, { wrapper });
    const header = screen.getByTestId("contacts-header");
    expect(header.className).toContain("@container/contacts-header");
    expect(within(header).getByRole("heading", { level: 1 }).textContent).toBe("Contacts");
    const button = screen.getByRole("button", { name: "New contact" });
    expect(button.getAttribute("title")).toBe("New contact");
    const label = screen.getByTestId("contacts-new-label");
    expect(label.className).toMatch(/(^| )hidden( |$)/);
    expect(label.className).toContain("@[26rem]/contacts-header:inline");
  });

  it("one shared card opens the contact form filled in", () => {
    act(() => useUiStore.getState().setSharedContacts({ cards: [{ ...card("Alice Example", "alice@example.com"), notes: "From the fair" }], vcf: "" }));
    render(<ContactsPanel />, { wrapper });
    const dialog = screen.getByTestId("contact-dialog-content-transition");
    expect((within(dialog).getByDisplayValue("Alice Example") as HTMLInputElement).value).toBe("Alice Example");
    expect(within(dialog).getByDisplayValue("alice@example.com")).toBeTruthy();
    expect(within(dialog).getByDisplayValue("From the fair")).toBeTruthy();
    fireEvent.click(within(dialog).getByRole("button", { name: "Cancel" }));
    expect(useUiStore.getState().sharedContacts).toBeNull();
  });

  it("several shared cards: a preview to choose from; into Rave the chosen cards go to the card import", async () => {
    const { apiPost } = await import("@/lib/api");
    vi.mocked(apiPost).mockClear();
    vi.mocked(apiPost).mockImplementation(async () => ({ created: 2, updated: 0, skipped: 0 }));
    mutation.mutateAsync.mockClear();
    act(() => useUiStore.getState().setSharedContacts({ cards: [card("Alice Example", "alice@example.com"), card("Bob Example", "bob@example.com")], vcf: "BEGIN:VCARD..." }));
    render(<ContactsPanel />, { wrapper });
    const dialog = screen.getByTestId("shared-contacts-dialog");
    expect(within(dialog).getByRole("heading").textContent).toBe("2 shared contacts");
    fireEvent.click(within(dialog).getByTestId("shared-contacts-save"));
    await waitFor(() => expect(apiPost).toHaveBeenCalledTimes(1));
    expect(apiPost).toHaveBeenCalledWith(
      "/contacts/import-cards",
      { cards: [expect.objectContaining({ name: "Alice Example", email: "alice@example.com" }), expect.objectContaining({ name: "Bob Example", email: "bob@example.com" })] },
    );
    // The raw file is not uploaded.
    expect(mutation.mutateAsync).not.toHaveBeenCalled();
    await waitFor(() => expect(useUiStore.getState().sharedContacts).toBeNull());
    vi.mocked(apiPost).mockImplementation(async () => ({}));
  });

  it("several shared cards into an address book: the chosen ones are created there", async () => {
    const { apiPost } = await import("@/lib/api");
    vi.mocked(apiPost).mockClear();
    state.books = [{ id: 1, name: "Work", account: "Nextcloud", can_write: true, kind: "carddav" }];
    act(() => useUiStore.getState().setSharedContacts({ cards: [card("Alice Example", "alice@example.com"), card("Bob Example", "bob@example.com")], vcf: "" }));
    render(<ContactsPanel />, { wrapper });
    const dialog = screen.getByTestId("shared-contacts-dialog");
    fireEvent.click(within(dialog).getByRole("checkbox", { name: "Bob Example" }));
    expect(within(dialog).getByTestId("shared-contacts-save").textContent).toBe("Add 1 contact");
    fireEvent.click(within(dialog).getByTestId("shared-contacts-save"));
    await waitFor(() => expect(apiPost).toHaveBeenCalledTimes(1));
    expect(apiPost).toHaveBeenCalledWith("/contacts", expect.objectContaining({ name: "Alice Example", email: "alice@example.com", book_id: 1 }));
  });
});

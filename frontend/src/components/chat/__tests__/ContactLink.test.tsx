
import { expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { RoomList } from "../RoomList";
import { contactLabel, startQuery } from "../ContactLink";
import { chatOfLinks } from "@/components/contacts/ContactChatButton";
import { CHAT_ROOMS_KEY } from "@/hooks/useChat";
import { CHAT_LINKS_KEY } from "@/hooks/useChatLinks";
import { callsTo, json, stubChatServer } from "@/test/chatServer";
import type { ChatLink, ChatRoom } from "@/types/chat";
import type { Contact } from "@/types/contact";

vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn() }) }));

const PERSON = "@whatsapp_lid-1001:chat.example.com";

const room = (over: Partial<ChatRoom> = {}): ChatRoom => ({
  id: "!dm:chat.example.com",
  name: "+46 70 000 00 01",
  network: "whatsapp",
  is_group: false,
  direct: true,
  partner: PERSON,
  unread: 0,
  notifications: 0,
  ts: Date.now(),
  last: null,
  avatar: null,
  notify: "all",
  notify_custom: false,
  snoozed_until: null,
  ...over,
});

const contact = (over: Partial<Contact>): Contact => ({
  id: "c1",
  email: "",
  name: "",
  company: "",
  notes: "",
  is_favorite: false,
  last_contacted: null,
  contact_count: 0,
  source: "manual",
  created_at: "",
  updated_at: "",
  ...over,
});

const ANNA: ChatLink = { user_id: PERSON, contact_id: "c1", name: "Anna Lind", email: "anna@example.com" };

function setup(r: ChatRoom, links: ChatLink[], contacts: Contact[] = []) {
  const fetchMock = stubChatServer({
    "GET /chat/links": () => json(200, { links }),
    "PUT /chat/links": (body) => {
      const b = body as { user_id: string; contact_id: string | null };
      return json(200, { links: b.contact_id ? [{ ...ANNA, contact_id: b.contact_id }] : [] });
    },
    [`GET /contacts?limit=20&q=`]: () => json(200, { contacts, total_count: contacts.length }),
    [`GET /contacts?limit=20&q=Anna`]: () => json(200, { contacts, total_count: contacts.length }),
    [`GET /contacts?limit=20&q=Anna%20Lind`]: () => json(200, { contacts, total_count: contacts.length }),
    "POST /contacts": (body) => json(200, contact({ id: "new1", name: (body as { name: string }).name })),
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  client.setQueryData(CHAT_ROOMS_KEY, { rooms: [r], invites: 0 });
  render(
    <QueryClientProvider client={client}>
      <RoomList rooms={[r]} loading={false} error={false} activeId={null} onOpen={vi.fn()} />
    </QueryClientProvider>,
  );
  const puts = () => callsTo(fetchMock, "PUT", "/chat/links").map((c) => JSON.parse(String(c[1]?.body)));
  return { fetchMock, client, puts };
}

const openMenu = () => {
  fireEvent.contextMenu(screen.getByTestId("chat-room-row"), { clientX: 20, clientY: 20 });
  return screen.getByRole("menu");
};

afterEach(() => vi.unstubAllGlobals());

describe("Link to contact", () => {
  it("a chat with one person offers it; picking a contact links them", async () => {
    const { puts, client } = setup(room(), [], [contact({ id: "c1", name: "Anna Lind", email: "anna@example.com" })]);
    const menu = openMenu();
    const item = await within(menu).findByRole("menuitem", { name: "Link to contact…" });
    fireEvent.click(item);
    const dialog = await screen.findByTestId("chat-link-contact");
    expectModalDialog(dialog, { name: /^Link .* to a contact$/ });
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    // A phone-number name is no search to start with.
    expect((within(dialog).getByTestId("chat-link-search") as HTMLInputElement).value).toBe("");
    fireEvent.click(await within(dialog).findByText("Anna Lind"));
    await waitFor(() => expect(puts()).toEqual([{ user_id: PERSON, contact_id: "c1" }]));
    await waitFor(() => expect(screen.queryByTestId("chat-link-contact")).toBeNull());
    expect(client.getQueryData<ChatLink[]>(CHAT_LINKS_KEY)?.[0]?.contact_id).toBe("c1");
  });

  it("a typed name makes a new contact and links it", async () => {
    const { puts, fetchMock } = setup(room({ name: "Anna" }), []);
    fireEvent.click(await within(openMenu()).findByRole("menuitem", { name: "Link to contact…" }));
    const dialog = await screen.findByTestId("chat-link-contact");
    fireEvent.click(within(dialog).getByTestId("chat-link-create"));
    await waitFor(() => expect(puts()).toEqual([{ user_id: PERSON, contact_id: "new1" }]));
    expect(JSON.parse(String(callsTo(fetchMock, "POST", "/contacts")[0][1]?.body))).toEqual({ name: "Anna", email: "" });
  });

  it("no New contact for a name a listed contact has", async () => {
    setup(room({ name: "Anna Lind" }), [], [contact({ id: "c1", name: "Anna Lind" })]);
    fireEvent.click(await within(openMenu()).findByRole("menuitem", { name: "Link to contact…" }));
    const dialog = await screen.findByTestId("chat-link-contact");
    await within(dialog).findByText("Anna Lind", { selector: "span" });
    expect(within(dialog).queryByTestId("chat-link-create")).toBeNull();
  });

  it("when linked: the contact's name, Send mail and Unlink", async () => {
    const { puts } = setup(room(), [ANNA]);
    const menu = openMenu();
    await within(menu).findByRole("menuitem", { name: "Linked to Anna Lind…" });
    expect(within(menu).getByRole("menuitem", { name: "Send mail to Anna Lind" })).toBeTruthy();
    fireEvent.click(within(menu).getByRole("menuitem", { name: "Unlink contact" }));
    await waitFor(() => expect(puts()).toEqual([{ user_id: PERSON, contact_id: null }]));
  });

  it("groups have no link items", () => {
    const { fetchMock } = setup(room({ is_group: true, direct: false, partner: null, name: "Club" }), [ANNA]);
    const menu = openMenu();
    expect(within(menu).queryByRole("menuitem", { name: /contact/i })).toBeNull();
    expect(callsTo(fetchMock, "GET", "/chat/links")).toHaveLength(0);
  });
});

describe("helpers", () => {
  it("startQuery skips numbers and Matrix IDs", () => {
    expect(startQuery("+46 70 000 00 01")).toBe("");
    expect(startQuery("@whatsapp_lid-1:chat.example.com")).toBe("");
    expect(startQuery(" Anna ")).toBe("Anna");
  });

  it("contactLabel: name, else address, else phone", () => {
    expect(contactLabel({ name: "Anna", email: "a@example.com", phones: [] })).toBe("Anna");
    expect(contactLabel({ name: " ", email: "a@example.com", phones: [] })).toBe("a@example.com");
    expect(contactLabel({ name: "", email: "", phones: [{ value: "+46 70 000 00 02", types: [], label: "" }] })).toBe("+46 70 000 00 02");
  });

  it("chatOfLinks: the most recent chat with one of the linked people", () => {
    const rooms = {
      rooms: [
        room({ id: "!old", ts: 1 }),
        room({ id: "!new", ts: 5 }),
        room({ id: "!group", ts: 9, is_group: true }),
        room({ id: "!other", ts: 9, partner: "@signal_x:chat.example.com" }),
      ],
      invites: 0,
    };
    expect(chatOfLinks(rooms, [ANNA])).toBe("!new");
    expect(chatOfLinks(rooms, [])).toBeNull();
    expect(chatOfLinks(undefined, [ANNA])).toBeNull();
  });
});

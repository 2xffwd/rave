import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { GlobalSearch } from "../GlobalSearch";
import type { GlobalSearchGroup, GlobalSearchResponse } from "@/lib/globalSearch";
import { useUiStore } from "@/stores/useUiStore";
import { CHAT_ON, json, notFound } from "@/test/chatServer";
import type { ChatRoom } from "@/types/chat";

// Global search (issue #116): the overlay, its keys, opening a hit, "Show
// all in …", the quick jumps (chats and folders) and the way on to the
// command palette. The server side: backend routes/search_all.rs.

const mail = (uid: number, subject: string) => ({
  uid,
  folder_id: "inbox-id",
  folder_name: "INBOX",
  score: 1,
  subject,
  from_address: "bob@example.com",
  from_name: "Bob",
  to_addresses: "",
  date: "2026-03-14T00:00:00Z",
  date_epoch: 1_773_446_400 - uid,
  flags: "\\Seen",
  has_attachments: false,
  snippet: "",
  tags: [],
  attachment_match: null,
  highlights: { subject: [], from_name: [], from_address: [], snippet: [] },
});

const groups = (over: Partial<Record<GlobalSearchGroup["kind"], Partial<GlobalSearchGroup>>> = {}): GlobalSearchGroup[] =>
  (
    [
      { kind: "mail", status: "ok", total: null, items: [mail(1, "Picnic on Saturday"), mail(2, "Picnic photos")] },
      { kind: "chat", status: "off", total: null, items: [] },
      {
        kind: "files",
        status: "ok",
        total: 2,
        items: [
          { id: 7, parent_id: null, name: "Picnic plans", kind: "folder", file_type: "folder", size: 0, mime: "", created_at: 0, modified_at: 0, trashed_at: null, etag: "", version_id: null, source: "upload", source_message: null, source_chat: null, tags: [], path: "" },
          { id: 8, parent_id: 7, name: "picnic-list.pdf", kind: "file", file_type: "pdf", size: 10, mime: "application/pdf", created_at: 0, modified_at: 1_773_446_400, trashed_at: null, etag: "e", version_id: 1, source: "upload", source_message: null, source_chat: null, tags: [], path: "Picnic plans" },
        ],
      },
      { kind: "contacts", status: "ok", total: 1, items: [{ id: "c1", email: "carol@example.com", name: "Carol Picnic", company: "", notes: "", is_favorite: false, last_contacted: null, contact_count: 0, source: "manual", created_at: "", updated_at: "" }] },
      { kind: "calendar", status: "ok", total: 0, items: [] },
      { kind: "tasks", status: "ok", total: 1, items: [{ id: "t1", list_id: 3, uid: "u1", title: "Pack the picnic basket", notes: "", due: null, due_all_day: false, due_zone: null, priority: 0, completed: false, completed_at: null, parent_id: null, reminder_minutes: null, mail: null, created_at: null, updated_at: null, can_write: true, position: 0, assignees: [], assigned_to_me: false, list_name: "Garden party" }] },
    ] as GlobalSearchGroup[]
  ).map((g) => ({ ...g, ...(over[g.kind] ?? {}) }) as GlobalSearchGroup);

const ROOMS: ChatRoom[] = [
  { id: "!carol:example.com", name: "Carol Picnic", network: "signal", is_group: false, direct: true, unread: 0, notifications: 0, ts: Date.now(), last: null, avatar: null },
  { id: "!work:example.com", name: "Work", network: null, is_group: true, direct: false, unread: 0, notifications: 0, ts: Date.now(), last: null, avatar: null },
];

function stubServer(answer: (q: string) => GlobalSearchResponse = (q) => ({ query: q, groups: groups() }), chat = false) {
  const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
    const url = new URL(String(input), "http://localhost");
    const path = url.pathname.replace(/^.*\/api/, "");
    if (path === "/search/all") return json(200, answer(url.searchParams.get("q") ?? ""));
    if (path === "/chat/state") return chat ? json(200, CHAT_ON) : notFound();
    if (path === "/chat/rooms") return json(200, { rooms: ROOMS });
    return notFound();
  });
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

const searches = (fetchMock: ReturnType<typeof vi.fn>) =>
  fetchMock.mock.calls.map(([u]) => new URL(String(u), "http://localhost")).filter((u) => u.pathname.endsWith("/search/all"));

function show() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <GlobalSearch />
    </QueryClientProvider>,
  );
  act(() => useUiStore.getState().setGlobalSearchOpen(true));
  return screen.getByTestId("global-search-input") as HTMLInputElement;
}

async function typeQuery(input: HTMLInputElement, q: string) {
  fireEvent.change(input, { target: { value: q } });
  await screen.findAllByTestId("global-search-hit-mail");
}

const activeOption = (input: HTMLInputElement) => document.getElementById(input.getAttribute("aria-activedescendant") ?? "");

beforeEach(() => {
  useUiStore.setState({
    globalSearchOpen: false,
    viewMode: "mail",
    activeFolder: "Archive",
    selectedMessageUid: null,
    searchQuery: "",
    searchActive: false,
    searchSeed: null,
    filesFocus: null,
    filesPlace: null,
    contactId: null,
    chatRoomId: null,
    taskListId: null,
    taskId: null,
  });
});

afterEach(() => vi.unstubAllGlobals());

describe("global search", () => {
  it("is a combobox over a listbox, grouped by product, asked once the typing settles", async () => {
    const fetchMock = stubServer();
    const input = show();
    await waitFor(() => expect(document.activeElement).toBe(input));
    expect(input.getAttribute("role")).toBe("combobox");
    await typeQuery(input, "picnic");
    expect(searches(fetchMock).map((u) => u.searchParams.get("q"))).toEqual(["picnic"]);
    const listbox = screen.getByRole("listbox");
    expect(input.getAttribute("aria-controls")).toBe(listbox.id);
    const labels = within(listbox).getAllByRole("group").map((g) => g.getAttribute("data-testid"));
    // Chat is off, calendar found nothing: no group for them. The folder is a quick jump.
    expect(labels).toEqual(["global-search-group-jumps", "global-search-group-mail", "global-search-group-files", "global-search-group-contacts", "global-search-group-tasks"]);
    expect(within(screen.getByTestId("global-search-group-jumps")).getByTestId("global-search-folder").textContent).toContain("Picnic plans");
    expect(within(screen.getByTestId("global-search-group-files")).getAllByTestId("global-search-hit-files")).toHaveLength(1);
    expect(screen.getByTestId("global-search-show-all-mail").textContent).toBe("Show all in Mail");
  });

  it("shows the words around a match in a file's text", async () => {
    const files = groups().find((g) => g.kind === "files")!;
    const file = { ...files.items[1], name: "minutes.pdf", snippet: "Bring blankets to the picnic on Saturday.", snippet_highlights: [[22, 28]] };
    stubServer((q) => ({ query: q, groups: groups({ files: { items: [files.items[0], file] } as Partial<GlobalSearchGroup> }) }));
    const input = show();
    await typeQuery(input, "picnic");
    const hit = within(screen.getByTestId("global-search-group-files")).getByTestId("global-search-hit-files");
    expect(hit.textContent).toContain("Bring blankets to the picnic on Saturday.");
    expect(hit.querySelector("mark.search-hit")?.textContent).toBe("picnic");
  });

  it("moves through every result with the arrow keys and opens the active one with Enter", async () => {
    stubServer();
    const input = show();
    await typeQuery(input, "picnic");
    const options = screen.getAllByRole("option");
    expect(activeOption(input)).toBe(options[0]);
    expect(options[0].getAttribute("aria-selected")).toBe("true");
    fireEvent.keyDown(input, { key: "ArrowUp" });
    expect(activeOption(input)).toBe(options[options.length - 1]);
    fireEvent.keyDown(input, { key: "ArrowDown" });
    fireEvent.keyDown(input, { key: "ArrowDown" });
    expect(activeOption(input)).toBe(options[1]);
    expect(options[1].getAttribute("data-testid")).toBe("global-search-hit-mail");
    fireEvent.keyDown(input, { key: "Enter" });
    expect(useUiStore.getState()).toMatchObject({ globalSearchOpen: false, viewMode: "mail", activeFolder: "INBOX", selectedMessageUid: 1 });
  });

  it("opens a hit in its product: a contact, a task, a file in its folder", async () => {
    stubServer();
    let input = show();
    await typeQuery(input, "picnic");
    fireEvent.click(screen.getByTestId("global-search-hit-contacts"));
    expect(useUiStore.getState()).toMatchObject({ globalSearchOpen: false, viewMode: "contacts", contactId: "c1" });

    act(() => useUiStore.getState().setGlobalSearchOpen(true));
    input = screen.getByTestId("global-search-input") as HTMLInputElement;
    await typeQuery(input, "picnic");
    expect(screen.getByTestId("global-search-hit-tasks").textContent).toContain("Garden party");
    fireEvent.click(screen.getByTestId("global-search-hit-tasks"));
    expect(useUiStore.getState()).toMatchObject({ viewMode: "tasks", taskListId: 3, taskId: "t1" });

    act(() => useUiStore.getState().setGlobalSearchOpen(true));
    input = screen.getByTestId("global-search-input") as HTMLInputElement;
    await typeQuery(input, "picnic");
    fireEvent.click(screen.getByTestId("global-search-hit-files"));
    expect(useUiStore.getState()).toMatchObject({ viewMode: "files", filesPlace: "7", filesFocus: 8 });
  });

  it("Ctrl+Enter opens the active hit in a new window", async () => {
    stubServer();
    const open = vi.fn();
    vi.stubGlobal("open", open);
    const input = show();
    await typeQuery(input, "picnic");
    fireEvent.keyDown(input, { key: "ArrowDown" });
    fireEvent.keyDown(input, { key: "Enter", ctrlKey: true });
    expect(open).toHaveBeenCalledWith("/mail#/mail/INBOX/1", "_blank", "noopener");
    expect(useUiStore.getState().viewMode).toBe("mail");
    expect(useUiStore.getState().selectedMessageUid).toBeNull();
  });

  it("'Show all in …' goes to the product's own search with the query", async () => {
    stubServer();
    let input = show();
    await typeQuery(input, "picnic");
    fireEvent.click(screen.getByTestId("global-search-show-all-mail"));
    expect(useUiStore.getState()).toMatchObject({ viewMode: "mail", searchQuery: "picnic", searchActive: true, globalSearchOpen: false });

    act(() => useUiStore.getState().setGlobalSearchOpen(true));
    input = screen.getByTestId("global-search-input") as HTMLInputElement;
    await typeQuery(input, "picnic");
    fireEvent.click(screen.getByTestId("global-search-show-all-tasks"));
    expect(useUiStore.getState()).toMatchObject({ viewMode: "tasks", searchSeed: { view: "tasks", query: "picnic" } });

    act(() => useUiStore.getState().setGlobalSearchOpen(true));
    input = screen.getByTestId("global-search-input") as HTMLInputElement;
    await typeQuery(input, "picnic");
    fireEvent.click(screen.getByTestId("global-search-show-all-files"));
    expect(useUiStore.getState()).toMatchObject({ viewMode: "files", filesPlace: "search:picnic" });
  });

  it("says when a product took too long, and still offers its own search", async () => {
    stubServer((q) => ({ query: q, groups: groups({ contacts: { status: "timeout", items: [], total: null } }) }));
    const input = show();
    await typeQuery(input, "picnic");
    const group = screen.getByTestId("global-search-group-contacts");
    expect(group.textContent).toContain("took too long");
    expect(within(group).queryByTestId("global-search-hit-contacts")).toBeNull();
    expect(within(group).getByTestId("global-search-show-all-contacts")).toBeTruthy();
  });

  it("offers chats by name from one letter, without the server; no actions or settings", async () => {
    const fetchMock = stubServer(undefined, true);
    const input = show();
    // Empty: no quick jumps (New mail and Settings are commands now, Ctrl+P).
    expect(screen.queryByTestId("global-search-group-jumps")).toBeNull();
    fireEvent.change(input, { target: { value: "c" } });
    const room = await screen.findByTestId("global-search-room");
    expect(searches(fetchMock)).toHaveLength(0);
    expect(room.textContent).toContain("Carol Picnic");

    fireEvent.change(input, { target: { value: "accounts" } });
    await new Promise((r) => setTimeout(r, 300));
    expect(screen.queryByText("Settings › Accounts")).toBeNull();
    fireEvent.change(input, { target: { value: "new" } });
    await new Promise((r) => setTimeout(r, 300));
    expect(screen.queryByText("New mail")).toBeNull();

    fireEvent.change(input, { target: { value: "carol" } });
    fireEvent.click(await screen.findByTestId("global-search-room"));
    expect(useUiStore.getState()).toMatchObject({ viewMode: "chat", chatRoomId: "!carol:example.com" });
  });

  it("the footer's Commands link (and Ctrl+P) close the search and open the command palette", () => {
    stubServer();
    show();
    const link = screen.getByTestId("global-search-commands");
    expect(link.textContent).toBe("Commands: Ctrl+P");
    fireEvent.click(link);
    expect(useUiStore.getState()).toMatchObject({ globalSearchOpen: false, commandPaletteOpen: true });

    act(() => useUiStore.setState({ commandPaletteOpen: false, globalSearchOpen: true }));
    const input = screen.getByTestId("global-search-input");
    const event = new KeyboardEvent("keydown", { key: "p", ctrlKey: true, bubbles: true, cancelable: true });
    act(() => {
      input.dispatchEvent(event);
    });
    expect(event.defaultPrevented).toBe(true);
    expect(useUiStore.getState()).toMatchObject({ globalSearchOpen: false, commandPaletteOpen: true });
    act(() => useUiStore.setState({ commandPaletteOpen: false }));
  });

  it("without shortcuts the link says only Commands", () => {
    stubServer();
    act(() => useUiStore.setState({ shortcutPreset: "off" }));
    try {
      show();
      expect(screen.getByTestId("global-search-commands").textContent).toBe("Commands");
    } finally {
      act(() => useUiStore.setState({ shortcutPreset: "gmail" }));
    }
  });

  it("closes with Escape and with Ctrl+K", async () => {
    stubServer();
    let input = show();
    fireEvent.keyDown(input, { key: "Escape" });
    await waitFor(() => expect(useUiStore.getState().globalSearchOpen).toBe(false));
    act(() => useUiStore.getState().setGlobalSearchOpen(true));
    input = screen.getByTestId("global-search-input") as HTMLInputElement;
    expect(input.value).toBe("");
    fireEvent.keyDown(input, { key: "k", ctrlKey: true });
    expect(useUiStore.getState().globalSearchOpen).toBe(false);
  });
});

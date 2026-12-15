import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { useState, type ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { RoomList } from "../RoomList";
import { ChatSearchIndexSetting } from "@/components/settings/ChatSearchIndex";
import type { ChatSearchHit, ChatSearchResponse, ChatSearchStatus } from "@/lib/chatSearch";
import { useUiStore } from "@/stores/useUiStore";
import type { ChatRoom, ChatState } from "@/types/chat";
import { CHAT_ON, json, notFound } from "@/test/chatServer";

const hit = (over: Partial<ChatSearchHit>): ChatSearchHit => ({
  account: "main",
  room: "!bob:example.com",
  room_name: "Bob",
  network: "whatsapp",
  event_id: "$ev1",
  sender: "@bob:example.com",
  sender_name: "Bob",
  own: false,
  ts: Date.now(),
  msgtype: "m.text",
  snippet: "… the offer for the house …",
  snippet_highlights: [[6, 11]],
  sender_highlights: [],
  filename: null,
  filename_highlights: [],
  file_snippet: null,
  file_highlights: [],
  ...over,
});

const answer = (hits: ChatSearchHit[], over: Partial<ChatSearchResponse> = {}): ChatSearchResponse => ({
  hits,
  total: hits.length,
  offset: 0,
  limit: 20,
  mail_only: false,
  ...over,
});

const STATUS_DONE: ChatSearchStatus = { rooms_total: 2, rooms_done: 2, percent: 100, messages: 1234, pending_decrypt: 0, pending_files: 0, done: true };

/** A fake API: search answers come from `search` (with the request's parameters), the rest from `routes`. */
function stubServer({
  search = () => answer([]),
  status = () => STATUS_DONE,
  state = CHAT_ON,
}: {
  search?: (p: URLSearchParams) => ChatSearchResponse | Response;
  status?: () => ChatSearchStatus | Response;
  state?: ChatState;
}) {
  const fetchMock = vi.fn(async (input: RequestInfo | URL) => {
    const url = new URL(String(input), "http://localhost");
    const path = url.pathname.replace(/^.*\/api/, "");
    const out =
      path === "/chat/search" ? search(url.searchParams) : path === "/chat/search/status" ? status() : path === "/chat/state" ? state : null;
    if (out === null) return notFound();
    return out instanceof Response ? out : json(200, out);
  });
  vi.stubGlobal("fetch", fetchMock);
  return fetchMock;
}

const searchCalls = (fetchMock: ReturnType<typeof vi.fn>) =>
  fetchMock.mock.calls
    .map(([input]) => new URL(String(input), "http://localhost"))
    .filter((u) => u.pathname.endsWith("/chat/search"))
    .map((u) => u.searchParams);

function wrap(ui: ReactNode) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const view = render(<QueryClientProvider client={client}>{ui}</QueryClientProvider>);
  return { ...view, rerender: (next: ReactNode) => view.rerender(<QueryClientProvider client={client}>{next}</QueryClientProvider>) };
}

const ROOMS: ChatRoom[] = [
  { id: "!bob:example.com", name: "Bob", network: "whatsapp", is_group: false, direct: true, unread: 0, notifications: 0, ts: Date.now(), last: null, avatar: null },
  { id: "!house:example.com", name: "House hunt", network: "signal", is_group: true, direct: false, unread: 0, notifications: 0, ts: Date.now(), last: null, avatar: null },
];

/** The chat list with message search, its query kept outside as ChatPanel does. */
function SearchList() {
  const [query, setQuery] = useState("");
  return <RoomList rooms={ROOMS} loading={false} error={false} activeId={null} onOpen={vi.fn()} messageSearch query={query} onQueryChange={setQuery} />;
}

const field = () => screen.getByLabelText("Search chats and messages");
const type = (value: string) => fireEvent.change(field(), { target: { value } });

beforeEach(() => {
  useUiStore.setState({ chatRoomId: null, chatFocusEventId: null, chatSearchQuery: "", viewMode: "mail" });
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("chat search in the chat list", () => {
  it("shows the hits with the search terms marked, the file's name and text, and opens a hit at its message", async () => {
    const fetchMock = stubServer({
      search: () =>
        answer([
          hit({}),
          hit({
            room: "!house:example.com",
            room_name: "House hunt",
            network: "signal",
            event_id: "$ev2",
            sender: "@alice:example.com",
            sender_name: "Alice",
            own: true,
            snippet: "",
            snippet_highlights: [],
            filename: "offer.pdf",
            filename_highlights: [[0, 5]],
            file_snippet: "The offer is valid until Friday",
            file_highlights: [[4, 9]],
          }),
        ]),
    });
    wrap(<SearchList />);
    type("offer");
    const list = await screen.findByTestId("chat-search-hits");
    const [first, second] = within(list).getAllByTestId("chat-search-hit");

    expect(within(first).getByTestId("chat-search-hit-room").textContent).toBe("Bob");
    expect(within(first).getByTestId("network-icon").getAttribute("data-network")).toBe("whatsapp");
    expect(within(first).getByTestId("chat-search-hit-text").textContent).toBe("Bob: … the offer for the house …");
    expect([...first.querySelectorAll("mark")].map((m) => m.textContent)).toEqual(["offer"]);

    expect(within(second).getByTestId("chat-search-hit-text").textContent).toBe("You");
    expect(within(second).getByTestId("chat-search-hit-file").textContent).toBe("offer.pdf");
    expect(within(second).getByTestId("chat-search-hit-file-text").textContent).toBe("The offer is valid until Friday");
    expect([...second.querySelectorAll("mark")].map((m) => m.textContent)).toEqual(["offer", "offer"]);

    const params = searchCalls(fetchMock).at(-1)!;
    expect(params.get("q")).toBe("offer");
    expect(params.get("offset")).toBe("0");

    fireEvent.click(second);
    expect(useUiStore.getState().chatRoomId).toBe("!house:example.com");
    expect(useUiStore.getState().chatFocusEventId).toBe("$ev2");
    expect(useUiStore.getState().viewMode).toBe("chat");
  });

  it("renders snippets as text, never as HTML", async () => {
    stubServer({ search: () => answer([hit({ snippet: "<img src=x onerror=alert(1)> offer", snippet_highlights: [[29, 34]] })]) });
    const { container } = wrap(<SearchList />);
    type("offer");
    await screen.findByTestId("chat-search-hits");
    expect(container.querySelector("img")).toBeNull();
    expect(screen.getByTestId("chat-search-hit-text").textContent).toContain("<img src=x onerror=alert(1)>");
  });

  it("marks a hit someone else deleted that the user keeps", async () => {
    stubServer({ search: () => answer([hit({ deleted: "disappeared" }), hit({ event_id: "$other" })]) });
    wrap(<SearchList />);
    type("offer");
    await screen.findByTestId("chat-search-hits");
    const marks = screen.getAllByTestId("chat-search-hit-deleted");
    expect(marks).toHaveLength(1);
    expect(marks[0].textContent).toBe("disappeared");
  });

  it("lists the chats whose name matches above the messages", async () => {
    stubServer({ search: () => answer([hit({})]) });
    wrap(<SearchList />);
    type("house");
    await screen.findByTestId("chat-search-hits");
    expect(within(screen.getByRole("region", { name: "Chats" })).getAllByTestId("chat-room-row")).toHaveLength(1);
    expect(screen.getByRole("region", { name: "Messages" })).toBeTruthy();
  });

  it("does not search for a single letter", async () => {
    const fetchMock = stubServer({});
    wrap(<SearchList />);
    type("o");
    await new Promise((r) => setTimeout(r, 400));
    expect(searchCalls(fetchMock)).toHaveLength(0);
    expect(screen.queryByTestId("chat-search-results")).toBeNull();
  });

  it("loads more hits from the next offset", async () => {
    const fetchMock = stubServer({
      search: (p) => {
        const offset = Number(p.get("offset"));
        const hits = Array.from({ length: offset === 0 ? 20 : 5 }, (_, i) => hit({ event_id: `$ev${offset + i}` }));
        return answer(hits, { total: 25, offset });
      },
    });
    wrap(<SearchList />);
    type("offer");
    await waitFor(() => expect(screen.getAllByTestId("chat-search-hit")).toHaveLength(20));
    expect(screen.getByTestId("chat-search-total").textContent).toBe("25 messages");
    fireEvent.click(screen.getByRole("button", { name: "Load more" }));
    await waitFor(() => expect(screen.getAllByTestId("chat-search-hit")).toHaveLength(25));
    expect(searchCalls(fetchMock).map((p) => p.get("offset"))).toEqual(["0", "20"]);
    expect(screen.queryByRole("button", { name: "Load more" })).toBeNull();
  });

  it("passes the network filter on", async () => {
    const fetchMock = stubServer({ search: () => answer([hit({})]) });
    wrap(<SearchList />);
    fireEvent.click(screen.getByRole("button", { name: "WhatsApp" }));
    type("offer");
    await screen.findByTestId("chat-search-hits");
    expect(searchCalls(fetchMock).at(-1)!.get("network")).toBe("whatsapp");
  });

  it("sends the message search only the words and search operators, with the network and chat filters as parameters", async () => {
    const fetchMock = stubServer({ search: () => answer([hit({})]) });
    wrap(<SearchList />);
    type('offer is:group network:signal in:"house" has:file');
    await screen.findByTestId("chat-search-hits");
    const p = searchCalls(fetchMock).at(-1)!;
    expect(p.get("q")).toBe("offer has:file");
    expect(p.get("network")).toBe("signal");
    expect(p.get("room")).toBe("!house:example.com");
    // A search operator alone searches too; a list filter alone does not.
    type("from:bob");
    await waitFor(() => expect(searchCalls(fetchMock).at(-1)!.get("q")).toBe("from:bob"));
    // ...and lists only the messages, not every chat.
    expect(screen.queryByRole("region", { name: "Chats" })).toBeNull();
    const before = searchCalls(fetchMock).length;
    type("is:unread");
    await waitFor(() => expect(screen.queryByTestId("chat-search-results")).toBeNull());
    expect(searchCalls(fetchMock)).toHaveLength(before);
  });

  it("says when nothing is found, and when the search fails", async () => {
    let fail = false;
    stubServer({ search: () => (fail ? json(503, { error: { code: "CHAT_UNAVAILABLE", message: "x" } }) : answer([])) });
    wrap(<SearchList />);
    type("nothing");
    expect(await screen.findByText("No messages found")).toBeTruthy();
    fail = true;
    type("broken");
    expect(await screen.findByText("Could not search the chats")).toBeTruthy();
  });

  it("goes back to the chats with the clear button and with Escape", async () => {
    stubServer({ search: () => answer([hit({})]) });
    wrap(<SearchList />);
    type("offer");
    await screen.findByTestId("chat-search-hits");
    fireEvent.click(screen.getByRole("button", { name: "Clear search" }));
    expect((field() as HTMLInputElement).value).toBe("");
    await waitFor(() => expect(screen.queryByTestId("chat-search-results")).toBeNull());
    expect(screen.getAllByTestId("chat-room-row")).toHaveLength(2);

    type("offer");
    await screen.findByTestId("chat-search-hits");
    fireEvent.keyDown(field(), { key: "Escape" });
    expect((field() as HTMLInputElement).value).toBe("");
    await waitFor(() => expect(screen.queryByTestId("chat-search-results")).toBeNull());
  });

  it("shows under the field how far older messages are indexed", async () => {
    stubServer({ status: () => ({ ...STATUS_DONE, percent: 40, done: false }) });
    wrap(<SearchList />);
    expect((await screen.findByTestId("chat-search-indexing")).textContent).toBe("Still indexing older messages… 40%");
  });

  it("shows no indexing line once the history is indexed", async () => {
    const fetchMock = stubServer({});
    wrap(<SearchList />);
    await waitFor(() => expect(fetchMock.mock.calls.some(([u]) => String(u).endsWith("/chat/search/status"))).toBe(true));
    await new Promise((r) => setTimeout(r, 10));
    expect(screen.queryByTestId("chat-search-indexing")).toBeNull();
  });
});

describe("Settings → Chat → Search index", () => {
  it("shows the progress while indexing, then the message count", async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true });
    let status: ChatSearchStatus = { ...STATUS_DONE, percent: 40, done: false };
    stubServer({ status: () => status });
    wrap(<ChatSearchIndexSetting />);
    await waitFor(() => expect(screen.getByTestId("chat-search-index-status").textContent).toBe("Indexing chat history… 40%"));
    expect(screen.getByText(/Rave keeps a search index of your chats on this server/)).toBeTruthy();
    status = STATUS_DONE;
    // Asked again every 5 s while not done.
    await act(async () => {
      vi.advanceTimersByTime(5_000);
    });
    await waitFor(() => expect(screen.getByTestId("chat-search-index-status").textContent).toBe("All chat history is searchable (1,234 messages)"));
  });

  it("is hidden when the server has no chat search", async () => {
    const fetchMock = stubServer({ status: () => notFound() });
    const { container } = wrap(<ChatSearchIndexSetting />);
    await waitFor(() => expect(fetchMock).toHaveBeenCalled());
    await waitFor(() => expect(container.childElementCount).toBe(0));
  });
});

import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { useUiStore } from "@/stores/useUiStore";
import { announceBoardJoined, applyBoardUpdate, resetBoardAnnouncements } from "@/hooks/useBoards";
import type { BoardInvite } from "@/types/task";
import { BoardInviteHint } from "../BoardInviteHint";

const api = vi.hoisted(() => ({ get: vi.fn(), post: vi.fn(), put: vi.fn(), patch: vi.fn(), del: vi.fn() }));
vi.mock("@/lib/api", () => ({ apiGet: api.get, apiPost: api.post, apiPut: api.put, apiPatch: api.patch, apiDelete: api.del }));
const toast = vi.hoisted(() => Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn(), warning: vi.fn(), info: vi.fn() }));
vi.mock("sonner", () => ({ toast }));

const invite = (room: string, name: string | null): BoardInvite => ({ room, name, inviter: "@bo:chat.example.com", inviter_name: "Bo", account: "main", homeserver: "chat.example.com" });

function setup(invites: BoardInvite[], chat = true) {
  api.get.mockImplementation((path: string) => {
    if (path === "/chat/state")
      return Promise.resolve(
        chat
          ? { mode: "internal", server_name: "chat.example.com", connected: true, user_id: "@ann:chat.example.com", bridges_available: false }
          : { mode: null, connected: false, bridges_available: false },
      );
    if (path === "/tasks/boards/invites") return Promise.resolve({ invites });
    return Promise.reject(new Error(`unexpected ${path}`));
  });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  renderWithIntl(
    <QueryClientProvider client={client}>
      <BoardInviteHint />
    </QueryClientProvider>,
  );
}

const settle = () => act(() => new Promise((r) => setTimeout(r, 20)));

describe("BoardInviteHint", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    act(() => useUiStore.setState({ viewMode: "chat", boardInviteFocus: null }));
  });

  it("says a pending board invite is under Tasks", async () => {
    setup([invite("!chores:chat.example.com", "Chores"), invite("!x:chat.example.com", null)]);
    const lines = await screen.findAllByTestId("chat-board-invite-hint");
    expect(lines.map((l) => l.textContent)).toEqual([
      expect.stringContaining("Board invite: Chores — boards are under Tasks"),
      expect.stringContaining("Board invite: Shared board — boards are under Tasks"),
    ]);
  });

  it("stays away without invites, and without chat does not ask", async () => {
    setup([]);
    await settle();
    expect(screen.queryByTestId("chat-board-invite-hints")).toBeNull();
    api.get.mockClear();
    setup([invite("!chores:chat.example.com", "Chores")], false);
    await settle();
    expect(screen.queryByTestId("chat-board-invite-hints")).toBeNull();
    expect(api.get).not.toHaveBeenCalledWith("/tasks/boards/invites");
  });

  it("opens Tasks at the invite", async () => {
    setup([invite("!chores:chat.example.com", "Chores")]);
    fireEvent.click(await screen.findByRole("button", { name: "Open in Tasks" }));
    expect(useUiStore.getState().viewMode).toBe("tasks");
    expect(useUiStore.getState().boardInviteFocus).toBe("!chores:chat.example.com");
  });

  it("hides one invite's line for good", async () => {
    setup([invite("!chores:chat.example.com", "Chores"), invite("!garage:chat.example.com", "Garage")]);
    const [first] = await screen.findAllByRole("button", { name: "Hide" });
    fireEvent.click(first);
    await waitFor(() => expect(screen.getAllByTestId("chat-board-invite-hint")).toHaveLength(1));
    expect(screen.getByTestId("chat-board-invite-hint").textContent).toContain("Garage");
    expect(JSON.parse(localStorage.getItem("rav-board-invite-hints-dismissed") ?? "[]")).toEqual(["!chores:chat.example.com"]);
  });

  it("remembers hidden lines in the browser", async () => {
    localStorage.setItem("rav-board-invite-hints-dismissed", JSON.stringify(["!chores:chat.example.com"]));
    setup([invite("!chores:chat.example.com", "Chores")]);
    await settle();
    expect(screen.queryByTestId("chat-board-invite-hints")).toBeNull();
  });
});

describe("a board joined", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    resetBoardAnnouncements();
    act(() => useUiStore.setState({ viewMode: "chat", taskListId: null, taskId: null }));
  });

  it("is told once when joined in another Matrix app, and Open shows it under Tasks", () => {
    const qc = new QueryClient();
    const added = { type: "BoardUpdate" as const, data: { list_id: 12, kind: "added", cards: [], title: "Chores", joined: true } };
    applyBoardUpdate(qc, added);
    applyBoardUpdate(qc, added);
    expect(toast).toHaveBeenCalledTimes(1);
    const [text, opts] = toast.mock.calls[0] as [string, { action: { label: string; onClick: () => void } }];
    expect(text).toBe("“Chores” is now under Tasks");
    expect(opts.action.label).toBe("Open");
    act(() => opts.action.onClick());
    expect(useUiStore.getState().viewMode).toBe("tasks");
    expect(useUiStore.getState().taskListId).toBe(12);
  });

  it("is not told for boards of the user's own or found at start (no joined mark)", () => {
    const qc = new QueryClient();
    applyBoardUpdate(qc, { type: "BoardUpdate", data: { list_id: 13, kind: "added", cards: [] } });
    expect(toast).not.toHaveBeenCalled();
  });

  it("is told once whichever way it was joined", () => {
    announceBoardJoined({ id: 14, name: "Garage" });
    applyBoardUpdate(new QueryClient(), { type: "BoardUpdate", data: { list_id: 14, kind: "added", cards: [], title: "Garage", joined: true } });
    expect(toast).toHaveBeenCalledTimes(1);
  });
});

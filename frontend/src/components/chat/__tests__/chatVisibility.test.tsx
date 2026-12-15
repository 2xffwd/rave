import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";
import { NavRail } from "@/components/shared/NavRail";
import { ChatSettings } from "@/components/settings/ChatSettings";
import { availableGroups } from "@/lib/settingsRegistry";
import { CHAT_ON, callsTo, json, notFound, stubChatServer } from "@/test/chatServer";

vi.mock("sonner", () => ({ toast: { success: vi.fn(), error: vi.fn() } }));

function wrap(ui: ReactNode) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(<QueryClientProvider client={client}>{ui}</QueryClientProvider>);
}

const settled = (fetchMock: ReturnType<typeof vi.fn>) =>
  waitFor(() => expect(callsTo(fetchMock, "GET", "/chat/state").length).toBeGreaterThan(0));

afterEach(() => vi.unstubAllGlobals());

describe("chat visibility", () => {
  it("shows nothing when the server has no chat (404)", async () => {
    const fetchMock = stubChatServer({ "GET /chat/state": () => notFound() });
    const { container } = wrap(
      <>
        <NavRail />
        <div data-testid="settings">
          <ChatSettings />
        </div>
      </>,
    );
    await settled(fetchMock);
    await new Promise((r) => setTimeout(r, 10));
    expect(screen.queryByRole("link", { name: "Chat" })).toBeNull();
    expect(screen.getByTestId("settings").childElementCount).toBe(0);
    expect(container.textContent).not.toMatch(/chat/i);
  });

  it("shows nothing when chat is not set up (mode null)", async () => {
    const fetchMock = stubChatServer({
      "GET /chat/state": () => json(200, { ...CHAT_ON, mode: null, connected: false, user_id: null }),
    });
    wrap(
      <div data-testid="settings">
        <NavRail />
        <ChatSettings />
      </div>,
    );
    await settled(fetchMock);
    await new Promise((r) => setTimeout(r, 10));
    expect(screen.queryByRole("link", { name: "Chat" })).toBeNull();
    expect(screen.queryByText("Turn on chat")).toBeNull();
  });

  it("offers Settings → Chat only where the server has chat", () => {
    const tabs = (chat: boolean) => availableGroups((r) => (r === "chat" ? chat : true)).flatMap((g) => g.tabs.map((t) => t.id));
    expect(tabs(false)).not.toContain("chat");
    expect(tabs(true)).toContain("chat");
  });

  it("set up but off: no Chat in the navigation, Settings offers to turn it on", async () => {
    let connected = false;
    const fetchMock = stubChatServer({
      "GET /chat/state": () => json(200, { ...CHAT_ON, connected, user_id: connected ? CHAT_ON.user_id : null }),
      "POST /chat/connect/internal": () => {
        connected = true;
        return json(200, { user_id: CHAT_ON.user_id });
      },
      "GET /chat/bridges": () => json(200, { user_id: CHAT_ON.user_id, bridges: [] }),
    });
    wrap(
      <>
        <NavRail />
        <ChatSettings />
      </>,
    );
    const turnOn = await screen.findByRole("button", { name: "Turn on chat" });
    expect(screen.getByText(/stored on this server/)).toBeTruthy();
    expect(screen.queryByRole("link", { name: "Chat" })).toBeNull();

    fireEvent.click(turnOn);
    await screen.findByText(`Chat is on as ${CHAT_ON.user_id}`);
    expect(callsTo(fetchMock, "POST", "/chat/connect/internal")).toHaveLength(1);
    // Now connected: the navigation offers the chat view.
    expect(await screen.findByRole("link", { name: "Chat" })).toBeTruthy();
  });
});

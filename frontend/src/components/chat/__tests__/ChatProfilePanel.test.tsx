import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, describe, expect, it, vi } from "vitest";
import { ChatProfilePanel, identifierShown } from "../ChatProfilePanel";
import { callsTo, json, stubChatServer } from "@/test/chatServer";
import { useUiStore } from "@/stores/useUiStore";
import type { ChatLink, ChatProfile } from "@/types/chat";

vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn() }) }));

const ROOM = "!club:example.com";
const ANNA = "@anna:example.com";
const PROFILE: ChatProfile = {
  user_id: ANNA,
  name: "Anna",
  avatar: null,
  own: false,
  bot: false,
  membership: "join",
  network: "matrix",
  bridge: null,
  identifiers: [],
  server: "example.com",
};

function setup(profile: ChatProfile, links: ChatLink[]) {
  const fetchMock = stubChatServer({
    [`GET /chat/rooms/${encodeURIComponent(ROOM)}/members/${encodeURIComponent(profile.user_id)}`]: () => json(200, profile),
    "GET /chat/links": () => json(200, { links }),
    "PUT /chat/links": () => json(200, { links: [] }),
  });
  const onOpenChat = vi.fn();
  const onMention = vi.fn();
  const onClose = vi.fn();
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  render(
    <QueryClientProvider client={client}>
      <ChatProfilePanel room={ROOM} target={{ userId: profile.user_id, name: profile.name, avatar: null }} onClose={onClose} onOpenChat={onOpenChat} onMention={onMention} />
    </QueryClientProvider>,
  );
  return { fetchMock, onOpenChat, onMention, onClose };
}

afterEach(() => vi.unstubAllGlobals());

describe("ChatProfilePanel", () => {
  it("reads network identifiers", () => {
    expect(identifierShown("tel:+46700000001")).toEqual({ kind: "phone", value: "+46700000001" });
    expect(identifierShown("mailto:anna@example.com")).toEqual({ kind: "email", value: "anna@example.com" });
    expect(identifierShown("telegram:anna")).toEqual({ kind: "other", value: "anna" });
    expect(identifierShown("anna")).toEqual({ kind: "other", value: "anna" });
  });

  it("shows a Matrix user with their server, mentions them, and opens or unlinks the linked contact", async () => {
    const { fetchMock, onMention, onClose } = setup(PROFILE, [{ user_id: ANNA, contact_id: "c1", name: "Anna Lind", email: "anna@example.com" }]);
    const panel = await screen.findByTestId("chat-profile");
    await waitFor(() => expect(within(panel).getByTestId("chat-profile-network").textContent).toContain("Matrix · example.com"));
    fireEvent.click(within(panel).getByTestId("chat-profile-mention"));
    expect(onMention).toHaveBeenCalledWith(ANNA, "Anna");

    fireEvent.click(await within(panel).findByTestId("chat-profile-open-contact"));
    expect(useUiStore.getState().viewMode).toBe("contacts");
    expect(useUiStore.getState().contactFocusId).toBe("c1");

    fireEvent.click(within(panel).getByTestId("chat-profile-unlink"));
    await waitFor(() => expect(callsTo(fetchMock, "PUT", "/chat/links")).toHaveLength(1));
    expect(JSON.parse(String((callsTo(fetchMock, "PUT", "/chat/links")[0][1] as RequestInit).body))).toEqual({ user_id: ANNA, contact_id: null });

    fireEvent.keyDown(panel, { key: "Escape" });
    expect(onClose).toHaveBeenCalled();
  });

  it("offers nothing to do for the user themselves", async () => {
    setup({ ...PROFILE, own: true }, []);
    const panel = await screen.findByTestId("chat-profile");
    await within(panel).findByText("This is you");
    expect(within(panel).queryByTestId("chat-profile-message")).toBeNull();
    expect(within(panel).queryByTestId("chat-profile-contact")).toBeNull();
    expect(within(panel).getByRole("button", { name: "Copy Matrix ID" })).toBeTruthy();
  });
});

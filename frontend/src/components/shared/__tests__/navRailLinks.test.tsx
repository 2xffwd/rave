import { act, createEvent, fireEvent, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createElement, type ReactElement } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { useUiStore } from "@/stores/useUiStore";

/**
 * The rail's products are links to their place in the app: a plain click
 * switches the view here, a Ctrl/Cmd, Shift or middle click is left to the
 * browser, which opens that product in a new window.
 */

vi.mock("@/hooks/useChat", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useChat")>()),
  useChatConnected: () => true,
  useChatRooms: () => ({ data: { rooms: [], invites: 0 } }),
}));
vi.mock("@/hooks/useFiles", async (importOriginal) => ({ ...(await importOriginal<typeof import("@/hooks/useFiles")>()), useFilesEnabled: () => true }));
vi.mock("@/hooks/useChatBadge", () => ({ useChatUnread: () => 0, useMarkAllChatsRead: () => ({ mutate: vi.fn(), isPending: false }), useOpenNextUnreadChat: () => () => false, showChatList: () => useUiStore.setState({ viewMode: "chat", chatRoomId: null }) }));
vi.mock("@/hooks/useNavBadges", () => ({ useMailUnread: () => 0, useMarkAllMailRead: () => ({ mutate: vi.fn(), isPending: false }), useOpenOldestUnread: () => async () => false }));
vi.mock("@/components/shared/CalendarNavBadge", () => ({ CalendarDot: () => null, useCalendarNavBadge: () => ({ state: null, label: "Calendar", items: [] }) }));
vi.mock("@/hooks/useDisplayPreferences", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useDisplayPreferences")>()),
  useUpdateDisplayPreferences: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/lib/api", async (importOriginal) => ({ ...(await importOriginal<typeof import("@/lib/api")>()), apiGet: vi.fn(() => new Promise(() => {})) }));

import { NavRail, isNewWindowClick, productHref } from "../NavRail";

const withQuery = (ui: ReactElement) => createElement(QueryClientProvider, { client: new QueryClient() }, ui);

/**
 * Fire a click on `el` and tell whether the app left it to the browser (not
 * prevented); the test then stops the browser part, as jsdom cannot open windows.
 */
function leftToBrowser(el: HTMLElement, type: "click" | "auxclick", init: MouseEventInit): boolean {
  let left = false;
  const seen = (e: Event) => {
    left = !e.defaultPrevented;
    e.preventDefault();
  };
  document.addEventListener(type, seen, { once: true });
  fireEvent(el, createEvent(type, el, { bubbles: true, cancelable: true, ...init }, { EventType: "MouseEvent" }));
  document.removeEventListener(type, seen);
  return left;
}

beforeEach(() => {
  act(() => useUiStore.setState({ viewMode: "mail", chatRoomId: null }));
});

describe("rail links", () => {
  it("point at each product's place in the app", () => {
    renderWithIntl(withQuery(<NavRail />));
    const href = (name: string) => screen.getByRole("link", { name }).getAttribute("href");
    expect(href("Mail")).toBe("/mail#/mail/INBOX");
    expect(href("Contacts")).toBe("/mail#/contacts");
    expect(href("Calendar")).toBe("/mail#/calendar");
    expect(href("Tasks")).toBe("/mail#/tasks");
    expect(href("Files")).toBe("/mail#/files");
    expect(href("Chat")).toBe("/mail#/chat");
    expect(href("Settings")).toBe("/mail#/settings");
    // Compose and the theme are actions, not places.
    expect(screen.getByRole("button", { name: "Compose new message" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Dark mode" })).toBeTruthy();
  });

  it("a plain click switches the view here and keeps the browser from following the link", () => {
    renderWithIntl(withQuery(<NavRail />));
    const files = screen.getByRole("link", { name: "Files" });
    expect(leftToBrowser(files, "click", { button: 0 })).toBe(false);
    expect(useUiStore.getState().viewMode).toBe("files");
    expect(files.getAttribute("aria-current")).toBe("page");
    expect(screen.getByRole("link", { name: "Mail" }).getAttribute("aria-current")).toBeNull();
  });

  it.each([
    ["Ctrl", { ctrlKey: true }],
    ["Cmd", { metaKey: true }],
    ["Shift", { shiftKey: true }],
  ])("a %s-click is left to the browser (a new window), the view stays", (_name, mods) => {
    renderWithIntl(withQuery(<NavRail />));
    const chat = screen.getByRole("link", { name: "Chat" });
    expect(leftToBrowser(chat, "click", { button: 0, ...mods })).toBe(true);
    expect(useUiStore.getState().viewMode).toBe("mail");
  });

  it("a middle click is left to the browser too", () => {
    renderWithIntl(withQuery(<NavRail />));
    const tasks = screen.getByRole("link", { name: "Tasks" });
    expect(leftToBrowser(tasks, "auxclick", { button: 1 })).toBe(true);
    expect(useUiStore.getState().viewMode).toBe("mail");
  });

  it("Space opens the product, as on the button it was", () => {
    renderWithIntl(withQuery(<NavRail />));
    fireEvent.keyDown(screen.getByRole("link", { name: "Calendar" }), { key: " " });
    expect(useUiStore.getState().viewMode).toBe("calendar");
  });

  it("tells new-window clicks apart", () => {
    const plain = { button: 0, metaKey: false, ctrlKey: false, shiftKey: false, altKey: false };
    expect(isNewWindowClick(plain)).toBe(false);
    expect(isNewWindowClick({ ...plain, button: 1 })).toBe(true);
    expect(isNewWindowClick({ ...plain, ctrlKey: true })).toBe(true);
    expect(isNewWindowClick({ ...plain, metaKey: true })).toBe(true);
    expect(isNewWindowClick({ ...plain, shiftKey: true })).toBe(true);
    expect(productHref("chat")).toBe("/mail#/chat");
  });
});

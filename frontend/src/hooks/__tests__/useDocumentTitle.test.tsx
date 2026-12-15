import { act, renderHook } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useUiStore } from "@/stores/useUiStore";
import { useCalendarStore } from "@/stores/useCalendarStore";

/** The window title: unread count, where you are (the chat, the folder, the board, the period), and whose it is. */

const state = vi.hoisted(() => ({ unread: 0, chatUnread: 0, listTitle: "Inbox" }));
vi.mock("@/hooks/useFolders", () => ({
  useFolders: () => ({ data: { folders: [{ name: "INBOX", unread_count: state.unread, subscribed: true }] } }),
}));
vi.mock("@/lib/unreadBadge", () => ({ totalUnread: () => state.unread, setFaviconBadge: vi.fn() }));
vi.mock("@/hooks/useIdentities", () => ({ useIdentities: () => ({ data: [{ display_name: "Anna Berg", is_default: true }] }) }));
vi.mock("@/hooks/useFolderSources", () => ({ useListTitle: () => state.listTitle }));
vi.mock("@/hooks/useChatBadge", () => ({ useChatUnread: () => state.chatUnread }));
vi.mock("@/lib/nativeBridge", () => ({ reportUnreadToApp: vi.fn() }));

import { titlePlace, truncateTitle, useDocumentTitle, useWindowPlace, windowTitle } from "../useDocumentTitle";

beforeEach(() => {
  state.unread = 0;
  state.chatUnread = 0;
  state.listTitle = "Inbox";
  act(() => {
    useUiStore.setState({ viewMode: "mail", windowPlace: null });
    useCalendarStore.setState({ viewMode: "month", selectedDate: new Date(2026, 11, 15) });
  });
});

describe("window title", () => {
  it("mail: the list's title, the unread count first, the owner last", () => {
    state.unread = 3;
    state.chatUnread = 2;
    renderHook(() => useDocumentTitle());
    expect(document.title).toBe("(5) Inbox – Anna Berg");
  });

  it("chat: the open chat's name before the product", () => {
    act(() => useUiStore.setState({ viewMode: "chat" }));
    const { rerender } = renderHook(() => useDocumentTitle());
    expect(document.title).toBe("Chat – Anna Berg");
    act(() => useUiStore.getState().setWindowPlace({ view: "chat", label: "Anna Berg" }));
    rerender();
    expect(document.title).toBe("Anna Berg · Chat – Anna Berg");
  });

  it("ignores what another view named", () => {
    act(() => useUiStore.setState({ viewMode: "files", windowPlace: { view: "chat", label: "Anna Berg" } }));
    renderHook(() => useDocumentTitle());
    expect(document.title).toBe("Files – Anna Berg");
  });

  it("calendar: the view and the period", () => {
    act(() => useUiStore.setState({ viewMode: "calendar" }));
    const { rerender } = renderHook(() => useDocumentTitle());
    expect(document.title).toBe("December 2026 · Calendar – Anna Berg");
    act(() => useCalendarStore.setState({ viewMode: "week" }));
    rerender();
    expect(document.title).toBe("Week 51, December 2026 · Calendar – Anna Berg");
    act(() => useCalendarStore.setState({ viewMode: "day" }));
    rerender();
    expect(document.title).toMatch(/^Tuesday, December 15, 2026 · Calendar – Anna Berg$/);
  });

  it("a long name is cut to keep the place short", () => {
    act(() => useUiStore.setState({ viewMode: "tasks", windowPlace: { view: "tasks", label: "A board with a very long name that goes on and on and on" } }));
    renderHook(() => useDocumentTitle());
    const place = document.title.slice(0, document.title.indexOf(" – "));
    expect(place.endsWith("… · Tasks")).toBe(true);
    expect([...place].length).toBeLessThanOrEqual(60);
  });
});

describe("useWindowPlace", () => {
  it("names the view's place while it is shown, and forgets it when it goes", () => {
    const { rerender, unmount } = renderHook(({ label }: { label: string | null }) => useWindowPlace("files", label), {
      initialProps: { label: "Projects" as string | null },
    });
    expect(useUiStore.getState().windowPlace).toEqual({ view: "files", label: "Projects" });
    rerender({ label: null });
    expect(useUiStore.getState().windowPlace).toBeNull();
    rerender({ label: "Specs" });
    expect(useUiStore.getState().windowPlace).toEqual({ view: "files", label: "Specs" });
    unmount();
    expect(useUiStore.getState().windowPlace).toBeNull();
  });

  it("does not clear what another view named since", () => {
    const { unmount } = renderHook(() => useWindowPlace("chat", "Anna Berg"));
    act(() => useUiStore.getState().setWindowPlace({ view: "files", label: "Projects" }));
    unmount();
    expect(useUiStore.getState().windowPlace).toEqual({ view: "files", label: "Projects" });
  });
});

describe("title helpers", () => {
  it("cut with an ellipsis, by characters", () => {
    expect(truncateTitle("short", 10)).toBe("short");
    expect(truncateTitle("abcdefghij", 5)).toBe("abcd…");
    expect(truncateTitle("😀😀😀😀", 3)).toBe("😀😀…");
  });

  it("put the label before the product, or the product alone", () => {
    expect(titlePlace("Projects", "Files")).toBe("Projects · Files");
    expect(titlePlace(null, "Files")).toBe("Files");
    expect(titlePlace("  ", "Files")).toBe("Files");
    expect(titlePlace("x".repeat(100), "Files", 20)).toBe(`${"x".repeat(11)}… · Files`);
  });

  it("write the unread count only when there is some", () => {
    expect(windowTitle(0, "Inbox", "Anna")).toBe("Inbox – Anna");
    expect(windowTitle(7, "Inbox", "Anna")).toBe("(7) Inbox – Anna");
  });
});

describe("windowTitle in the installed app", () => {
  it("starts with the app's name, so Chrome shows it in a lone app window", async () => {
    const { windowTitle, APP_NAME } = await import("@/hooks/useDocumentTitle");
    expect(windowTitle(3, "Anna Berg · Chat", "Alex", true)).toBe(`${APP_NAME} · (3) Anna Berg · Chat – Alex`);
    expect(windowTitle(0, "Inbox", "Alex", false)).toBe("Inbox – Alex");
  });

  it("uses the manifest's name", async () => {
    const { APP_NAME } = await import("@/hooks/useDocumentTitle");
    const fs = await import("node:fs");
    const path = await import("node:path");
    const manifest = JSON.parse(fs.readFileSync(path.resolve(__dirname, "../../../public/manifest.webmanifest"), "utf8"));
    expect(APP_NAME).toBe(manifest.name);
  });
});

import { fireEvent, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { MobileSettings } from "../MobileSettings";

/** Settings → Mobile, Tabs: any number of tabs, their order, and which go under More. */

const updatePrefs = vi.fn();
const prefs = vi.hoisted(() => ({ mobile_nav_tabs: null as string | null, mobile_compose: "fab" as string | null }));
vi.mock("@/hooks/useDisplayPreferences", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useDisplayPreferences")>()),
  useDisplayPreferences: () => ({ data: prefs, isLoading: false }),
  useUpdateDisplayPreferences: () => ({ mutate: updatePrefs }),
}));
const chat = vi.hoisted(() => ({ connected: true }));
vi.mock("@/hooks/useChat", () => ({ useChatConnected: () => chat.connected }));
vi.mock("@/hooks/useFiles", () => ({ useFilesEnabled: () => true }));
vi.mock("@/hooks/useNotebook", () => ({ useNotebookEnabled: () => false }));

const tabsList = () => screen.getByRole("list", { name: "Tabs" });
const rowNames = () => within(tabsList()).getAllByRole("checkbox").map((c) => c.textContent);
const saved = () => updatePrefs.mock.calls.at(-1)?.[0];

beforeEach(() => {
  // A phone: five places on the bar.
  window.innerWidth = 390;
  updatePrefs.mockClear();
  prefs.mobile_nav_tabs = null;
  prefs.mobile_compose = "fab";
  chat.connected = true;
});

describe("bottom bar tabs in Settings → Mobile", () => {
  it("says the first 4 stay on the bar and the rest go under More", () => {
    renderWithIntl(<MobileSettings />);
    expect(screen.getByText(/the first 4 stay on the bar and the rest go under More/)).toBeTruthy();
    expect(screen.getByText(/Mail comes first, and Chat when chat is set up/)).toBeTruthy();
  });

  it("lets every product be chosen, past five tabs", () => {
    prefs.mobile_nav_tabs = JSON.stringify(["mail", "calendar", "tasks", "files"]);
    renderWithIntl(<MobileSettings />);
    for (const box of within(tabsList()).getAllByRole("checkbox")) expect((box as HTMLButtonElement).disabled).toBe(false);
    fireEvent.click(within(tabsList()).getByRole("checkbox", { name: "Contacts" }));
    expect(saved()).toEqual({ mobile_nav_tabs: JSON.stringify(["mail", "calendar", "tasks", "files", "contacts"]) });
  });

  it("lists the chosen tabs first in their order and marks which go under More", () => {
    prefs.mobile_nav_tabs = JSON.stringify(["mail", "calendar", "tasks", "files", "contacts", "search"]);
    renderWithIntl(<MobileSettings />);
    expect(rowNames()).toEqual(["Calendar", "Tasks", "Files", "Contacts", "Search", "ComposeReplaces the floating button"]);
    const places = [...tabsList().querySelectorAll("[data-tab-place]")].map((el) => el.textContent);
    // Mail and Chat take two places: Calendar and Tasks stay, the rest are under More.
    expect(places).toEqual(["On the bar", "On the bar", "Under More", "Under More", "Under More"]);
  });

  it("marks nothing while everything fits", () => {
    prefs.mobile_nav_tabs = JSON.stringify(["mail", "calendar", "tasks", "files"]);
    renderWithIntl(<MobileSettings />);
    expect(tabsList().querySelector("[data-tab-place]")).toBeNull();
  });

  it("moves a tab up or down", () => {
    prefs.mobile_nav_tabs = JSON.stringify(["mail", "calendar", "tasks", "files"]);
    renderWithIntl(<MobileSettings />);
    expect((screen.getByRole("button", { name: "Move Calendar up" }) as HTMLButtonElement).disabled).toBe(true);
    expect((screen.getByRole("button", { name: "Move Files down" }) as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Move Files up" }));
    expect(saved()).toEqual({ mobile_nav_tabs: JSON.stringify(["mail", "calendar", "files", "tasks"]) });
    fireEvent.click(screen.getByRole("button", { name: "Move Calendar down" }));
    expect(saved()).toEqual({ mobile_nav_tabs: JSON.stringify(["mail", "tasks", "calendar", "files"]) });
  });

  it("keeps a choice saved before ordering in the products' order, and saves it ordered", () => {
    prefs.mobile_nav_tabs = JSON.stringify(["search", "calendar"]);
    renderWithIntl(<MobileSettings />);
    expect(rowNames().slice(0, 2)).toEqual(["Calendar", "Search"]);
    fireEvent.click(screen.getByRole("button", { name: "Move Search up" }));
    expect(saved()).toEqual({ mobile_nav_tabs: JSON.stringify(["mail", "search", "calendar"]) });
  });

  it("turns Compose into a tab at the end of the order, and back", () => {
    prefs.mobile_nav_tabs = JSON.stringify(["mail", "calendar"]);
    renderWithIntl(<MobileSettings />);
    fireEvent.click(within(tabsList()).getByRole("checkbox", { name: /Compose/ }));
    expect(saved()).toEqual({ mobile_nav_tabs: JSON.stringify(["mail", "calendar", "compose"]), mobile_compose: "tab" });
  });
});

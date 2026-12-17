import { fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";

const { mockUiState } = vi.hoisted(() => ({
  mockUiState: {
    shortcutsOpen: true,
    effectiveAnimationMode: "off" as const,
    shortcutPreset: "gmail" as "gmail" | "outlook" | "thunderbird" | "off",
    viewMode: "mail" as "mail" | "tasks" | "notes",
    setShortcutsOpen: vi.fn(),
    setViewMode: vi.fn(),
    setSettingsTab: vi.fn(),
  },
}));

vi.mock("@/stores/useUiStore", () => {
  const useUiStore = (selector: (state: typeof mockUiState) => unknown) => selector(mockUiState);
  useUiStore.getState = () => mockUiState;
  return { useUiStore };
});

import { KeyboardShortcuts } from "../KeyboardShortcuts";

const row = (action: string) => document.querySelector(`[data-shortcut-action="${action}"]`) as HTMLElement | null;
const keysOf = (action: string) => Array.from(row(action)?.querySelectorAll("kbd") ?? []).map((k) => k.textContent);

describe("KeyboardShortcuts dialog", () => {
  beforeEach(() => {
    mockUiState.shortcutPreset = "gmail";
    mockUiState.viewMode = "mail";
    mockUiState.setShortcutsOpen.mockClear();
  });

  it("is a modal dialog: named, focus trapped, Escape asks to close", async () => {
    render(<KeyboardShortcuts />);
    const dialog = await screen.findByRole("dialog", { name: "Keyboard Shortcuts" });
    expectModalDialog(dialog, { name: "Keyboard Shortcuts" });
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(mockUiState.setShortcutsOpen).toHaveBeenCalledWith(false);
  });

  it("shows the Gmail set's keys, grouped", () => {
    render(<KeyboardShortcuts />);
    expect(screen.getByTestId("shortcut-set-name").textContent).toBe("Shortcut set: Gmail");
    for (const group of ["Compose", "Navigation", "Actions", "Selection", "Jumping"]) {
      expect(screen.getByRole("heading", { name: group })).toBeTruthy();
    }
    expect(keysOf("backToList")).toEqual(["U", "Esc"]);
    expect(keysOf("markRead")).toEqual(["Shift", "I"]);
    expect(keysOf("goInbox")).toEqual(["G", "I"]);
    expect(within(row("goInbox")!).getByText("then")).toBeTruthy();
    expect(keysOf("send")).toEqual(["Ctrl", "Enter"]);
    // Ctrl+K and / open the global search; Gmail's set has no key for the view's own search field.
    expect(keysOf("globalSearch")).toEqual(["Ctrl", "K", "/"]);
    expect(row("search")).toBeNull();
    // Thunderbird's toggle-read key is not in Gmail's set.
    expect(row("toggleRead")).toBeNull();
  });

  it("lists the open task's keys in the Tasks view only", () => {
    mockUiState.viewMode = "tasks";
    const { unmount } = render(<KeyboardShortcuts />);
    const section = screen.getByTestId("shortcuts-task-panel");
    expect(within(section).getByRole("heading", { name: "Open task (tasks view)" })).toBeTruthy();
    expect(Array.from(section.querySelectorAll("kbd")).map((k) => k.textContent)).toEqual(["e", "c", "a", "l", "m", "d", "Esc"]);
    expect(within(section).getByText("Edit the notes")).toBeTruthy();
    unmount();
    mockUiState.viewMode = "mail";
    render(<KeyboardShortcuts />);
    expect(screen.queryByTestId("shortcuts-task-panel")).toBeNull();
  });

  it("lists the note tab keys in the Notes view only", () => {
    mockUiState.viewMode = "notes";
    const { unmount } = render(<KeyboardShortcuts />);
    expect(screen.getByRole("heading", { name: "Notes" })).toBeTruthy();
    expect(keysOf("noteTabClose")).toEqual(["Alt", "W"]);
    expect(keysOf("noteTabNext")).toEqual(["Alt", "→"]);
    expect(keysOf("noteTabPrev")).toEqual(["Alt", "←"]);
    expect(keysOf("noteTabReopen")).toEqual(["Alt", "Shift", "T"]);
    unmount();
    mockUiState.viewMode = "mail";
    render(<KeyboardShortcuts />);
    expect(row("noteTabClose")).toBeNull();
  });

  it("follows the set in use", () => {
    mockUiState.shortcutPreset = "outlook";
    render(<KeyboardShortcuts />);
    expect(screen.getByTestId("shortcut-set-name").textContent).toBe("Shortcut set: Outlook");
    expect(keysOf("compose")).toEqual(["N"]);
    expect(keysOf("markRead")).toEqual(["Q", "Ctrl", "Q"]);
    expect(row("select")).toBeNull();
    expect(screen.queryByRole("heading", { name: "Selection" })).toBeTruthy();
  });

  it("says when shortcuts are off and how to turn them on", () => {
    mockUiState.shortcutPreset = "off";
    render(<KeyboardShortcuts />);
    expect(screen.getByText("Keyboard shortcuts are off.")).toBeTruthy();
    expect(screen.getByText(/Turn them on in Settings/)).toBeTruthy();
    expect(document.querySelector("[data-shortcut-action]")).toBeNull();
  });

  it("Change opens Settings → Reading", () => {
    render(<KeyboardShortcuts />);
    fireEvent.click(screen.getByRole("button", { name: "Change" }));
    expect(mockUiState.setShortcutsOpen).toHaveBeenCalledWith(false);
    expect(mockUiState.setViewMode).toHaveBeenCalledWith("settings");
    expect(mockUiState.setSettingsTab).toHaveBeenCalledWith("reading");
  });
});

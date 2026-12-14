import { render, screen, fireEvent, act } from "@testing-library/react";
import { beforeEach, afterEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";

vi.mock("framer-motion", async () => {
  function AnimatePresence({ children }: { children: ReactNode }) {
    return <>{children}</>;
  }

  return {
    AnimatePresence,
    motion: {
      div: ({ children, ...props }: React.HTMLAttributes<HTMLDivElement>) => <div {...props}>{children}</div>,
    },
  };
});

vi.mock("cmdk", () => {
  function CommandRoot({ children }: { children: ReactNode }) {
    return <div>{children}</div>;
  }

  const CommandInput = ({ ...props }: React.InputHTMLAttributes<HTMLInputElement>) => <input {...props} />;
  CommandInput.displayName = "MockCommandInput";

  const CommandList = ({ children, ...props }: React.HTMLAttributes<HTMLDivElement>) => <div {...props}>{children}</div>;
  CommandList.displayName = "MockCommandList";

  const CommandEmpty = ({ children, ...props }: React.HTMLAttributes<HTMLDivElement>) => <div {...props}>{children}</div>;
  CommandEmpty.displayName = "MockCommandEmpty";

  const CommandGroup = ({ children, ...props }: React.HTMLAttributes<HTMLDivElement>) => <div {...props}>{children}</div>;
  CommandGroup.displayName = "MockCommandGroup";

  const CommandItem = ({ children, onSelect, ...props }: React.HTMLAttributes<HTMLButtonElement> & { onSelect?: () => void }) => (
    <button type="button" onClick={onSelect} {...props}>{children}</button>
  );
  CommandItem.displayName = "MockCommandItem";

  CommandRoot.Input = CommandInput;
  CommandRoot.List = CommandList;
  CommandRoot.Empty = CommandEmpty;
  CommandRoot.Group = CommandGroup;
  CommandRoot.Item = CommandItem;

  return { Command: CommandRoot };
});

const { mockUiState, mockComposeState } = vi.hoisted(() => ({
  mockUiState: {
    commandPaletteOpen: true,
    theme: "light" as "light" | "dark" | "system",
    effectiveAnimationMode: "off" as "rich" | "medium" | "subtle" | "off",
    setCommandPaletteOpen: vi.fn(),
    setTheme: vi.fn(),
    setViewMode: vi.fn(),
    setActiveFolder: vi.fn(),
    setSearchActive: vi.fn(),
    setShortcutsOpen: vi.fn(),
  },
  mockComposeState: {
    openCompose: vi.fn(),
  },
}));

vi.mock("@/stores/useUiStore", () => {
  const useUiStore = (selector: (state: typeof mockUiState) => unknown) => selector(mockUiState);
  useUiStore.getState = () => mockUiState;
  return { useUiStore };
});

vi.mock("@/stores/useComposeStore", () => ({
  useComposeStore: {
    getState: () => mockComposeState,
  },
}));

vi.mock("@/hooks/useDisplayPreferences", () => ({
  useUpdateDisplayPreferences: () => ({ mutate: vi.fn() }),
}));

vi.mock("@/hooks/useFiles", () => ({ useFilesEnabled: () => false }));
vi.mock("@/lib/motion/theme-spread", () => ({
  runThemeSpreadTransition: ({ applyTheme }: { applyTheme: () => void }) => applyTheme(),
}));

import { CommandPalette } from "../CommandPalette";
import { renderWithIntl } from "@/test/intl";
import { expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";

describe("CommandPalette", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    document.body.innerHTML = "";
    mockUiState.setSearchActive.mockClear();
    mockUiState.setCommandPaletteOpen.mockClear();
    mockUiState.commandPaletteOpen = true;
    mockUiState.setCommandPaletteOpen.mockImplementation((open: boolean) => {
      mockUiState.commandPaletteOpen = open;
    });
  });

  afterEach(() => {
    vi.runOnlyPendingTimers();
    vi.useRealTimers();
  });

  it("search emails focuses input without search mode", () => {
    const searchInput = document.createElement("input");
    searchInput.setAttribute("data-search-input", "");
    document.body.appendChild(searchInput);

    const { rerender } = render(<CommandPalette />);

    fireEvent.click(screen.getByRole("button", { name: "Search emails" }));
    rerender(<CommandPalette />);

    act(() => {
      vi.runAllTimers();
    });

    expect(document.activeElement).toBe(searchInput);
    expect(mockUiState.setSearchActive).not.toHaveBeenCalled();
    expect(mockUiState.setCommandPaletteOpen).toHaveBeenCalledWith(false);
  });

  it("is a modal dialog named by its (hidden) title, focus trapped", async () => {
    render(<CommandPalette />);
    const dialog = screen.getByRole("dialog", { name: "Command palette" });
    expectModalDialog(dialog, { name: "Command palette" });
    expectFocusTrapped(dialog);
    // axe waits on real timers.
    vi.useRealTimers();
    await expectNoAxeViolations(dialog);
    vi.useFakeTimers();
  });

  it("shows its commands in Swedish", () => {
    renderWithIntl(<CommandPalette />, { locale: "sv" });
    expect(screen.getByPlaceholderText("Skriv ett kommando…")).toBeTruthy();
    expect(screen.getByRole("button", { name: "Gå till Inkorgen" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Kortkommandon" })).toBeTruthy();
  });
});

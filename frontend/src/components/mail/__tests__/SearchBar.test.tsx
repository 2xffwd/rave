import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { mockUiState } = vi.hoisted(() => ({
  mockUiState: {
    searchQuery: "",
    searchActive: false,
    searchResultCount: null as number | null,
    setSearchQuery: vi.fn(),
    setSearchActive: vi.fn(),
    clearSearch: vi.fn(),
  },
}));

vi.mock("@/stores/useUiStore", () => ({
  useUiStore: (selector: (state: typeof mockUiState) => unknown) => selector(mockUiState),
}));

const { mockRecent } = vi.hoisted(() => ({
  mockRecent: { list: [] as string[], remember: vi.fn(), forget: vi.fn() },
}));

const { mockSaved } = vi.hoisted(() => ({
  mockSaved: { list: [] as { id: number; name: string; query: string }[], save: vi.fn(), remove: vi.fn() },
}));

vi.mock("@/hooks/useSavedSearches", () => ({
  useSavedSearches: () => ({ data: mockSaved.list }),
  useSaveSearch: () => ({ mutate: mockSaved.save }),
  useDeleteSavedSearch: () => ({ mutate: mockSaved.remove }),
}));

vi.mock("@/hooks/useAutocomplete", () => ({
  useAutocomplete: (q: string) => ({
    results: q.length >= 2 ? [{ item: { email: "olle@example.com", name: "Olle O", source: "known" }, score: 1 }] : [],
    isLoading: false,
    error: null,
  }),
}));
vi.mock("@/hooks/useFolders", () => ({
  useFolders: () => ({ data: { folders: [{ name: "INBOX" }, { name: "Receipts" }] } }),
}));
vi.mock("@tanstack/react-query", () => ({
  useQuery: () => ({ data: { suggestions: [{ email: "maja@example.org", name: "Maja", last_sent: 5 }] } }),
}));

vi.mock("@/hooks/useRecentSearches", () => ({
  useRecentSearches: () => ({ data: mockRecent.list }),
  useRememberSearch: () => mockRecent.remember,
  useForgetSearch: () => mockRecent.forget,
}));

const { filterDialog } = vi.hoisted(() => ({ filterDialog: vi.fn() }));
vi.mock("../CreateFilterDialog", () => ({
  CreateFilterDialog: (props: { source: unknown }) => {
    filterDialog(props.source);
    return <div role="dialog" aria-label="Create filter" />;
  },
}));

import { SearchBar } from "../SearchBar";

describe("SearchBar", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    mockUiState.searchQuery = "";
    mockUiState.searchActive = false;
    mockUiState.setSearchQuery.mockReset();
    mockUiState.setSearchActive.mockReset();
    mockUiState.clearSearch.mockReset();
    mockUiState.searchResultCount = null;
    mockRecent.list = [];
    mockRecent.remember.mockReset();
    mockRecent.forget.mockReset();
    mockSaved.list = [];
    mockSaved.save.mockReset();
    mockSaved.remove.mockReset();
  });

  it("suggests people for from: and folders for in:, and fills in the value", () => {
    render(<SearchBar />);
    const input = screen.getByPlaceholderText("Search mail... (Ctrl+K)") as HTMLInputElement;
    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: "from:" } });
    expect(screen.getAllByRole("option").map((o) => o.textContent)).toEqual(["Majamaja@example.org"]);
    fireEvent.change(input, { target: { value: "hej from:al" } });
    fireEvent.keyDown(input, { key: "ArrowDown" });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(input.value).toBe("hej from:olle@example.com ");
    fireEvent.change(input, { target: { value: "in:rec" } });
    expect(screen.getAllByRole("option").map((o) => o.textContent)).toEqual(["Receipts"]);
    fireEvent.change(input, { target: { value: "after:" } });
    expect(screen.getAllByRole("option").length).toBeGreaterThan(3);
  });

  it("saves the active search and shows when it is saved", () => {
    mockUiState.searchQuery = "is:starred";
    mockUiState.searchActive = true;
    const { rerender } = render(<SearchBar />);
    fireEvent.click(screen.getByRole("button", { name: "Save search" }));
    expect(mockSaved.save).toHaveBeenCalledWith({ query: "is:starred" });

    mockSaved.list = [{ id: 7, name: "Starred", query: "is:starred" }];
    rerender(<SearchBar />);
    fireEvent.click(screen.getByRole("button", { name: "Remove from saved searches" }));
    expect(mockSaved.remove).toHaveBeenCalledWith(7);
  });

  it("shows recent searches on focus and runs one with the arrow keys", () => {
    mockRecent.list = ["from:ica", "sjätte sinnet"];
    render(<SearchBar />);
    const input = screen.getByPlaceholderText("Search mail... (Ctrl+K)") as HTMLInputElement;

    fireEvent.focus(input);
    expect(screen.getAllByRole("option").map((o) => o.textContent)).toEqual(["from:ica", "sjätte sinnet"]);

    fireEvent.keyDown(input, { key: "ArrowDown" });
    fireEvent.keyDown(input, { key: "ArrowDown" });
    fireEvent.keyDown(input, { key: "Enter" });
    expect(input.value).toBe("sjätte sinnet");
    expect(mockUiState.setSearchQuery).toHaveBeenCalledWith("sjätte sinnet");
    expect(mockRecent.remember).toHaveBeenCalledWith("sjätte sinnet");
  });

  it("filters recent searches by what is typed and remembers Enter searches", () => {
    mockRecent.list = ["from:ica", "sjätte sinnet"];
    render(<SearchBar />);
    const input = screen.getByPlaceholderText("Search mail... (Ctrl+K)") as HTMLInputElement;

    fireEvent.focus(input);
    fireEvent.change(input, { target: { value: "sjä" } });
    expect(screen.getAllByRole("option").map((o) => o.textContent)).toEqual(["sjätte sinnet"]);

    fireEvent.change(input, { target: { value: "kvitto" } });
    expect(screen.queryByRole("listbox")).toBeNull();
    fireEvent.keyDown(input, { key: "Enter" });
    expect(mockRecent.remember).toHaveBeenCalledWith("kvitto");
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("renders with empty input initially", () => {
    render(<SearchBar />);

    const input = screen.getByPlaceholderText("Search mail... (Ctrl+K)") as HTMLInputElement;
    expect(input.value).toBe("");
    expect(input.name).not.toBe("");
    expect(mockUiState.setSearchQuery).not.toHaveBeenCalled();
    expect(mockUiState.setSearchActive).not.toHaveBeenCalled();
    expect(mockUiState.clearSearch).not.toHaveBeenCalled();
  });

  it("commits a valid query after 400ms debounce", () => {
    render(<SearchBar />);

    const input = screen.getByPlaceholderText("Search mail... (Ctrl+K)") as HTMLInputElement;

    fireEvent.change(input, {
      target: { value: "ab" },
    });

    expect(input.value).toBe("ab");
    expect(mockUiState.setSearchQuery).not.toHaveBeenCalled();
    expect(mockUiState.setSearchActive).not.toHaveBeenCalled();

    act(() => {
      vi.advanceTimersByTime(400);
    });

    expect(input.value).toBe("ab");
    expect(mockUiState.setSearchQuery).toHaveBeenCalledWith("ab");
    expect(mockUiState.setSearchActive).toHaveBeenCalledWith(true);
    expect(mockUiState.clearSearch).not.toHaveBeenCalled();
  });

  it("clears committed search immediately when input is emptied", () => {
    render(<SearchBar />);

    const input = screen.getByPlaceholderText("Search mail... (Ctrl+K)");

    fireEvent.change(input, { target: { value: "ab" } });
    act(() => {
      vi.advanceTimersByTime(400);
    });
    expect(mockUiState.setSearchQuery).toHaveBeenCalledWith("ab");
    expect(mockUiState.setSearchActive).toHaveBeenCalledWith(true);

    mockUiState.setSearchQuery.mockClear();
    mockUiState.setSearchActive.mockClear();

    fireEvent.change(input, { target: { value: "   " } });

    expect(mockUiState.clearSearch).toHaveBeenCalledTimes(1);
    expect(mockUiState.setSearchQuery).not.toHaveBeenCalled();
    expect(mockUiState.setSearchActive).not.toHaveBeenCalled();

    act(() => {
      vi.advanceTimersByTime(400);
    });

    expect(mockUiState.setSearchQuery).not.toHaveBeenCalled();
    expect(mockUiState.setSearchActive).not.toHaveBeenCalled();
  });

  it("does not reactivate after clear during debounce", () => {
    render(<SearchBar />);

    const input = screen.getByPlaceholderText("Search mail... (Ctrl+K)") as HTMLInputElement;

    fireEvent.change(input, { target: { value: "valid" } });
    expect(input.value).toBe("valid");

    // Clear it before 400ms
    act(() => {
      vi.advanceTimersByTime(100);
    });
    fireEvent.click(screen.getByLabelText("Clear search"));

    expect(input.value).toBe("");
    expect(mockUiState.clearSearch).toHaveBeenCalled();

    // Advance the remaining time
    act(() => {
      vi.advanceTimersByTime(300);
    });

    // Should NOT have committed "valid"
    expect(mockUiState.setSearchQuery).not.toHaveBeenCalledWith("valid");
    expect(mockUiState.setSearchActive).not.toHaveBeenCalledWith(true);
  });

  it("clears when the last filter chip is removed", () => {
    // Initial state with a filter
    mockUiState.searchQuery = "from:alice@example.com";
    render(<SearchBar />);

    const input = screen.getByPlaceholderText("Search mail... (Ctrl+K)") as HTMLInputElement;
    expect(input.value).toBe("from:alice@example.com");

    const removeBtn = screen.getByLabelText("Remove from filter");
    fireEvent.click(removeBtn);

    expect(input.value).toBe("");
    expect(mockUiState.clearSearch).toHaveBeenCalled();
  });

  it("cancels debounce on Escape", () => {
    render(<SearchBar />);
    const input = screen.getByPlaceholderText("Search mail... (Ctrl+K)") as HTMLInputElement;

    fireEvent.change(input, { target: { value: "valid" } });
    fireEvent.keyDown(input, { key: "Escape" });

    act(() => {
      vi.advanceTimersByTime(400);
    });

    expect(mockUiState.setSearchQuery).not.toHaveBeenCalled();
  });

  it("cancels debounce on blur", () => {
    render(<SearchBar />);
    const input = screen.getByPlaceholderText("Search mail... (Ctrl+K)") as HTMLInputElement;

    fireEvent.change(input, { target: { value: "valid" } });
    fireEvent.blur(input);

    act(() => {
      vi.advanceTimersByTime(400);
    });

    expect(mockUiState.setSearchQuery).not.toHaveBeenCalled();
  });

  it("Create filter opens the filter editor with the search's conditions", () => {
    mockUiState.searchQuery = "from:shop@example.com in:Archive";
    mockUiState.searchActive = true;
    render(<SearchBar />);
    fireEvent.click(screen.getByRole("button", { name: "Create filter" }));
    expect(screen.getByRole("dialog", { name: "Create filter" })).toBeTruthy();
    expect(filterDialog).toHaveBeenLastCalledWith(
      expect.objectContaining({
        query: "from:shop@example.com in:Archive",
        conditions: [{ field: "from", op: "contains", value: "shop@example.com" }],
        unused: [expect.objectContaining({ raw: "in:Archive" })],
      }),
    );
  });

  it("Create filter is off for a search with nothing a filter can use", () => {
    mockUiState.searchQuery = "in:Archive is:unread";
    mockUiState.searchActive = true;
    render(<SearchBar />);
    const button = screen.getByRole("button", { name: "Create filter" }) as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    expect(button.title).toBe("Nothing in this search can be a filter condition");
  });
});

import { fireEvent, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { renderWithIntl, setTestLocale } from "@/test/intl";

const { mockUiState, mockUseSearch } = vi.hoisted(() => ({
  mockUiState: {
    searchQuery: "from:alice is:unread",
    searchActive: true,
    searchResultCount: 3 as number | null,
    setSearchQuery: vi.fn(),
    setSearchActive: vi.fn(),
    clearSearch: vi.fn(),
    setActiveFolder: vi.fn(),
    selectMessage: vi.fn(),
    activeFolder: "INBOX",
    selectedMessageUid: null as number | null,
    effectiveAnimationMode: "off",
    searchSortOrder: "date_desc",
    setSearchSortOrder: vi.fn(),
    setSearchResultCount: vi.fn(),
    selectedMessageUids: [] as string[],
    toggleBulkSelect: vi.fn(),
    selectAllMessages: vi.fn(),
    clearBulkSelection: vi.fn(),
  },
  mockUseSearch: vi.fn(),
}));

vi.mock("@/stores/useUiStore", () => ({
  useUiStore: (selector: (state: typeof mockUiState) => unknown) => selector(mockUiState),
}));
vi.mock("@/hooks/useSearch", () => ({ useSearch: mockUseSearch }));
vi.mock("@/hooks/useMessages", () => ({ useUpdateFlags: () => ({ mutate: vi.fn() }), useMessage: () => ({ data: undefined }) }));
vi.mock("@/hooks/useSavedSearches", () => ({
  useSavedSearches: () => ({ data: [] }),
  useSaveSearch: () => ({ mutate: vi.fn() }),
  useDeleteSavedSearch: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/hooks/useAutocomplete", () => ({ useAutocomplete: () => ({ results: [] }) }));
vi.mock("@/hooks/useFolders", () => ({ useFolders: () => ({ data: { folders: [] } }) }));
vi.mock("@tanstack/react-query", () => ({ useQuery: () => ({ data: undefined }) }));
vi.mock("@/hooks/useRecentSearches", () => ({
  useRecentSearches: () => ({ data: ["faktura"] }),
  useRememberSearch: () => vi.fn(),
  useForgetSearch: () => vi.fn(),
}));

import { SearchBar } from "../SearchBar";
import { SearchResults } from "../SearchResults";
import { getFilterLabel, parseSearchQuery } from "@/lib/search-parser";

const result = (uid: number, subject: string) => ({
  uid, folder_id: "x", folder_name: "INBOX", from_name: "Alice", from_address: "alice@example.com",
  subject, snippet: "", date: "2026-03-14T00:00:00Z", flags: [], has_attachments: false,
});

describe("search in Swedish", () => {
  it("shows the field, result count, chips and operator tips in Swedish", () => {
    renderWithIntl(<SearchBar />, { locale: "sv" });
    const input = screen.getByPlaceholderText("Sök i e-post (Ctrl+K)") as HTMLInputElement;
    expect(screen.getByText("3 träffar")).toBeTruthy();
    expect(screen.getByLabelText("Spara sökning")).toBeTruthy();
    // Operators stay as typed; is: states and "not" are translated.
    expect(screen.getByText("from: alice")).toBeTruthy();
    expect(screen.getByText("oläst")).toBeTruthy();
    expect(screen.getByLabelText("Ta bort filtret from")).toBeTruthy();

    fireEvent.click(screen.getByLabelText("Söktips"));
    expect(screen.getByText("Sökoperatorer")).toBeTruthy();
    expect(screen.getByText("from:")).toBeTruthy();
    expect(screen.getByText("Filtrera på avsändare")).toBeTruthy();
    expect(screen.getByText("Har bilagor")).toBeTruthy();
    fireEvent.click(screen.getByLabelText("Söktips"));

    fireEvent.change(input, { target: { value: "after:" } });
    fireEvent.focus(input);
    expect(screen.getByText("Igår")).toBeTruthy();
    expect(screen.getByText("För en vecka sedan")).toBeTruthy();
  });

  it("lists results in Swedish", () => {
    mockUseSearch.mockReturnValue({
      isLoading: false, isError: false, isFetchingNextPage: false, hasNextPage: false, fetchNextPage: vi.fn(),
      data: { pages: [{ total_count: 5, results: [result(1, ""), result(2, "Hej")], query: "" }], pageParams: [0] },
    });
    renderWithIntl(<SearchResults />, { locale: "sv" });
    expect(screen.getByText("Visar 2 av 5 träffar")).toBeTruthy();
    expect(screen.getByText("(inget ämne)")).toBeTruthy();
    expect(screen.getAllByText("Inkorg").length).toBe(2);
    expect(screen.getByTitle("Nyaste först")).toBeTruthy();
  });

  it("says which attachment matched, in Swedish and English", () => {
    const withAttachment = {
      ...result(1, "Offert"),
      has_attachments: true,
      snippet: "Hej, se bifogad offert",
      attachment_match: { name: "offert.pdf", snippet: "<b>xylofon</b> 500 kr" },
    };
    const nameOnly = { ...result(2, "Bilder"), attachment_match: { name: "xylofon.jpg", snippet: "" } };
    mockUseSearch.mockReturnValue({
      isLoading: false, isError: false, isFetchingNextPage: false, hasNextPage: false, fetchNextPage: vi.fn(),
      data: { pages: [{ total_count: 2, results: [withAttachment, nameOnly], query: "xylofon", server_search: true }], pageParams: [0] },
    });
    const { unmount } = renderWithIntl(<SearchResults />, { locale: "sv" });
    expect(screen.getByText("Träff i bilaga: offert.pdf")).toBeTruthy();
    expect(screen.getByText("Träff i bilaga: xylofon.jpg")).toBeTruthy();
    // The attachment's text is shown as text, not markup.
    expect(screen.getByText("– <b>xylofon</b> 500 kr")).toBeTruthy();
    expect(document.querySelector("[data-testid=attachment-match] b")).toBeNull();
    unmount();

    renderWithIntl(<SearchResults />, { locale: "en" });
    expect(screen.getByText("Match in attachment: offert.pdf")).toBeTruthy();
    expect(screen.getByText("Match in attachment: xylofon.jpg")).toBeTruthy();
  });

  it("marks the search terms in the subject, sender, preview and attachment", () => {
    const hit = {
      ...result(1, "Offert på xylofon"),
      snippet: "Hej, här är <i>xylofon</i>-offerten",
      highlights: { subject: [[10, 17]], from_name: [[0, 5]], from_address: [], snippet: [[15, 22]] },
      attachment_match: {
        name: "xylofon.pdf", snippet: "", name_highlights: [[0, 7]], snippet_highlights: [],
      },
    };
    const inText = {
      ...result(2, "Pris"),
      has_attachments: true,
      attachment_match: {
        name: "pris.pdf", snippet: "En xylofon kostar 500 kr", name_highlights: [], snippet_highlights: [[3, 10]],
      },
    };
    mockUseSearch.mockReturnValue({
      isLoading: false, isError: false, isFetchingNextPage: false, hasNextPage: false, fetchNextPage: vi.fn(),
      data: { pages: [{ total_count: 2, results: [hit, inText], query: "xylofon", server_search: false }], pageParams: [0] },
    });
    renderWithIntl(<SearchResults />, { locale: "sv" });
    const marks = [...document.querySelectorAll("mark.search-hit")].map((m) => m.textContent);
    expect(marks).toEqual(["Alice", "xylofon", "xylofon", "xylofon", "xylofon"]);
    // The preview is text: its markup is not made into elements.
    expect(screen.getByTestId("search-snippet").textContent).toBe("Hej, här är <i>xylofon</i>-offerten");
    expect(document.querySelector("[data-testid=search-snippet] i")).toBeNull();
    // The label around a marked file name reads as before.
    const labels = [...document.querySelectorAll("[data-testid=attachment-match]")].map((m) => m.textContent);
    expect(labels).toEqual(["Träff i bilaga: xylofon.pdf", "Träff i bilaga: pris.pdf– En xylofon kostar 500 kr"]);
  });

  it("names the filename: operator in the tips", () => {
    renderWithIntl(<SearchBar />, { locale: "sv" });
    fireEvent.click(screen.getByLabelText("Söktips"));
    expect(screen.getByText("filename:")).toBeTruthy();
    expect(screen.getByText("Ord i en bilagas namn")).toBeTruthy();
  });

  it("says when nothing is found", () => {
    mockUseSearch.mockReturnValue({
      isLoading: false, isError: false, isFetchingNextPage: false, hasNextPage: false, fetchNextPage: vi.fn(),
      data: { pages: [{ total_count: 0, results: [], query: "" }], pageParams: [0] },
    });
    renderWithIntl(<SearchResults />, { locale: "sv" });
    expect(screen.getByText("Inga träffar")).toBeTruthy();
  });

  it("labels negated filters", () => {
    setTestLocale("sv");
    const [tag, notRead] = parseSearchQuery('-tag:"to do" -is:read').filters;
    expect(getFilterLabel(tag)).toBe("inte tag: to do");
    expect(getFilterLabel(notRead)).toBe("inte läst");
  });
});

import { create } from "zustand";
import type { FilterSuggestion } from "@/types/generated/FilterSuggestion";

/**
 * A filter suggestion (#89) that came back with a move or a tag, waiting
 * for the mail view's prompt (`FilterSuggestionPrompt`) to show it.
 */
interface FilterSuggestionState {
  suggestion: FilterSuggestion | null;
  offer: (suggestion: FilterSuggestion) => void;
  /** The prompt took it. */
  taken: () => void;
}

export const useFilterSuggestionStore = create<FilterSuggestionState>((set) => ({
  suggestion: null,
  offer: (suggestion) => set({ suggestion }),
  taken: () => set({ suggestion: null }),
}));

/** Hands an answer's suggestion, if any, to the prompt. */
export function offerFilterSuggestion(suggestion: FilterSuggestion | null | undefined): void {
  if (suggestion) useFilterSuggestionStore.getState().offer(suggestion);
}

"use client";

import { Plus } from "lucide-react";
import { useIsMobile } from "@/hooks/useIsMobile";
import { useSoftKeyboardOpen } from "@/hooks/useSoftKeyboardOpen";
import { useBottomTabs } from "./BottomTabBar";

/** When the round ＋ shows: on a phone, with no detail, sheet or dialog open and no keyboard up. */
export function addFabVisible(s: { isMobile: boolean; covered: boolean; keyboardOpen: boolean }): boolean {
  return s.isMobile && !s.covered && !s.keyboardOpen;
}

/**
 * The round ＋ of a phone's Contacts and Tasks (in place of a "New" button in
 * the header): bottom right, above the bottom tabs and the gesture bar.
 * `covered`: a detail, sheet or dialog is open over the list.
 */
export function AddFab({
  label,
  onClick,
  covered = false,
  testId,
  clearRail = false,
  lift = 0,
}: {
  label: string;
  onClick: () => void;
  covered?: boolean;
  testId?: string;
  /** Keep clear of a letter rail on the right edge (Contacts): the ＋ sits left of it. */
  clearRail?: boolean;
  /** Pixels more above the tabs, to keep clear of a bar at the bottom of the view (Notes' path bar). */
  lift?: number;
}) {
  const isMobile = useIsMobile();
  const keyboardOpen = useSoftKeyboardOpen();
  const hasTabBar = useBottomTabs().length > 1;
  if (!addFabVisible({ isMobile, covered, keyboardOpen })) return null;
  return (
    <button
      type="button"
      onClick={onClick}
      aria-label={label}
      title={label}
      data-testid={testId ?? "add-fab"}
      className="fixed z-30 flex size-14 items-center justify-center rounded-full bg-primary text-primary-foreground shadow-lg md:hidden"
      style={{ bottom: `calc(env(safe-area-inset-bottom) + ${(hasTabBar ? 72 : 16) + lift}px)`, right: `calc(env(safe-area-inset-right) + ${clearRail ? "1.75rem" : "1rem"})` }}
    >
      <Plus className="size-7" aria-hidden />
    </button>
  );
}

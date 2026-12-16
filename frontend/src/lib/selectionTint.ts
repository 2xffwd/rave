/**
 * The colour of the open folder, the open message in the list and the open message in a
 * conversation: the accent mixed into the page colour, so it looks the same on the list, the
 * sidebar and the conversation's rows whatever lies behind them (a see-through tint did not).
 */
export const SELECTED_BG =
  "bg-[color-mix(in_oklab,var(--primary)_10%,var(--background))] dark:bg-[color-mix(in_oklab,var(--primary)_20%,var(--background))]";

/** As {@link SELECTED_BG}, and it stays on hover; pressed is a little stronger. */
export const SELECTED_BG_INTERACTIVE =
  "bg-[color-mix(in_oklab,var(--primary)_10%,var(--background))] hover:bg-[color-mix(in_oklab,var(--primary)_10%,var(--background))] active:bg-[color-mix(in_oklab,var(--primary)_15%,var(--background))] dark:bg-[color-mix(in_oklab,var(--primary)_20%,var(--background))] dark:hover:bg-[color-mix(in_oklab,var(--primary)_20%,var(--background))] dark:active:bg-[color-mix(in_oklab,var(--primary)_25%,var(--background))]";

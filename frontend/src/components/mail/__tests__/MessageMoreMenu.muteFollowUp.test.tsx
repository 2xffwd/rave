import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { ActionTooltipProvider } from "../ActionTooltip";
import { MessageMoreMenu, type MoreMenuFollowUp, type MoreMenuMute } from "../MessageMoreMenu";
import type { FollowUp } from "@/hooks/useFollowUps";

vi.mock("@/components/shared/DemoLocked", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/components/shared/DemoLocked")>()),
  useDemo: () => false,
}));
vi.mock("@/lib/shortcuts/useShortcutBindings", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/shortcuts/useShortcutBindings")>()),
  useShortcutBindings: () => ({ mute: ["m"], snooze: ["b"] }),
}));

function open(mute?: MoreMenuMute, followUp?: MoreMenuFollowUp) {
  render(
    <ActionTooltipProvider>
      <MessageMoreMenu
        disabled={false}
        showLabel={false}
        snoozeOpen={false}
        onSnoozeOpenChange={() => {}}
        snoozeDisabled={false}
        onSnooze={() => {}}
        onPrint={() => {}}
        onDownloadEml={() => {}}
        onExportMbox={() => {}}
        onMakeTask={() => {}}
        mute={mute}
        followUp={followUp}
      />
    </ActionTooltipProvider>,
  );
  fireEvent.click(screen.getByRole("button", { name: "More actions" }));
  return screen.getByRole("menu", { name: "More actions" });
}

const reminder = (over: Partial<FollowUp> = {}): FollowUp => ({
  id: "f1",
  message_id: "<offer@example.com>",
  subject: "Offer",
  days: 3,
  remind_at: "2026-12-15T09:00:00Z",
  returned_at: null,
  folder: "Sent",
  uid: 4,
  ...over,
});

describe("Mute and follow-up reminders in the More menu", () => {
  it("mutes a conversation, with its shortcut, and unmutes a muted one", () => {
    const onToggle = vi.fn();
    let menu = open({ muted: false, onToggle });
    const item = within(menu).getByRole("menuitem", { name: /Mute conversation/ });
    expect(item.querySelector("kbd")?.textContent).toBe("M");
    fireEvent.click(item);
    expect(onToggle).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("menu", { name: "More actions" })).toBeNull();

    cleanup();
    menu = open({ muted: true, onToggle });
    expect(within(menu).getByRole("menuitem", { name: /Unmute/ })).toBeTruthy();
  });

  it("offers a reminder only on the user's own message, with the day choices", () => {
    const onSet = vi.fn();
    let menu = open(undefined, { canSet: false, onSet, onRemove: () => {} });
    expect(within(menu).queryByRole("menuitem", { name: /Remind me/ })).toBeNull();

    cleanup();
    menu = open(undefined, { canSet: true, onSet, onRemove: () => {} });
    fireEvent.click(within(menu).getByRole("menuitem", { name: /Remind me if no reply/ }));
    const days = screen.getByRole("menu", { name: "Remind me if no reply in" });
    expect(within(days).getAllByRole("menuitem").map((i) => i.textContent)).toEqual([
      "1 day", "2 days", "3 days", "5 days", "7 days", "14 days",
    ]);
    fireEvent.click(within(days).getByRole("menuitem", { name: "3 days" }));
    expect(onSet).toHaveBeenCalledWith(3);
    expect(screen.queryByRole("menu", { name: "Remind me if no reply in" })).toBeNull();
  });

  it("cancels a waiting reminder and dismisses the note of one that came back", () => {
    const onRemove = vi.fn();
    let menu = open(undefined, { current: reminder(), canSet: true, onSet: () => {}, onRemove });
    fireEvent.click(within(menu).getByRole("menuitem", { name: "Cancel reminder" }));
    expect(onRemove).toHaveBeenCalledTimes(1);

    cleanup();
    menu = open(undefined, { current: reminder({ returned_at: "2026-12-15T09:01:00Z", folder: "INBOX" }), canSet: true, onSet: () => {}, onRemove });
    fireEvent.click(within(menu).getByRole("menuitem", { name: "Dismiss" }));
    expect(onRemove).toHaveBeenCalledTimes(2);
  });
});

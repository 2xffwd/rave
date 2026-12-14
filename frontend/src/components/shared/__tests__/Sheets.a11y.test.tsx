import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useState } from "react";
import { describe, expect, it, vi } from "vitest";
import { closesOnEscape, expectFocusTrapped, expectNoAxeViolations, openDialog } from "@/test/dialog";
import { SnoozeSheet } from "@/components/mail/SnoozeSheet";
import { MessageActionSheet, type MessageHandlers } from "@/components/chat/MessageToolbar";
import { StickerPicker } from "@/components/calendar/StickerPicker";

/** A button that opens the sheet given, as the app's own openers do. */
function Opener({ label, sheet }: { label: string; sheet: (close: () => void) => React.ReactNode }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" onClick={() => setOpen(true)}>
        {label}
      </button>
      {open && sheet(() => setOpen(false))}
    </>
  );
}

const handlers = (over: Partial<MessageHandlers> = {}): MessageHandlers => ({
  react: vi.fn(),
  thread: vi.fn(),
  reply: vi.fn(),
  forward: vi.fn(),
  task: null,
  remind: null,
  edit: null,
  remove: null,
  markUnread: null,
  toggleSave: null,
  saved: false,
  follow: null,
  copyLink: null,
  copyMatrixLink: null,
  copyText: vi.fn(),
  ...over,
});

describe("sheets (shared Sheet)", () => {
  it("snooze: a modal sheet named Snooze that shows the subject, traps focus and gives it back on Escape", async () => {
    render(<Opener label="Snooze it" sheet={(close) => <SnoozeSheet subject="Lunch" onPick={() => {}} onClose={close} />} />);
    const opener = screen.getByRole("button", { name: "Snooze it" });
    const sheet = await openDialog(opener, "Snooze");
    expect(sheet.textContent).toContain("Lunch");
    expectFocusTrapped(sheet);
    await expectNoAxeViolations(sheet);
    await closesOnEscape(sheet, opener);
  });

  it("message actions: a modal sheet with the quick reactions and a menu; an action closes it", async () => {
    const h = handlers();
    render(<Opener label="Hold message" sheet={(close) => <MessageActionSheet h={h} features={null} allowed={null} onClose={close} />} />);
    const opener = screen.getByRole("button", { name: "Hold message" });
    const sheet = await openDialog(opener, "Message actions");
    expect(within(sheet).getByRole("menu", { name: "Message actions" })).toBeTruthy();
    expectFocusTrapped(sheet);
    await expectNoAxeViolations(sheet);
    fireEvent.click(within(sheet).getByRole("menuitem", { name: "Reply" }));
    expect(h.reply).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(sheet.isConnected).toBe(false));
  });

  it("message actions: the emoji picker takes the sheet's place, with focus in its search; Escape there brings the sheet back", async () => {
    render(<Opener label="Hold message" sheet={(close) => <MessageActionSheet h={handlers()} features={null} allowed={null} onClose={close} />} />);
    const sheet = await openDialog(screen.getByRole("button", { name: "Hold message" }), "Message actions");
    await act(async () => {
      fireEvent.click(within(sheet).getByRole("button", { name: "Add reaction" }));
    });
    const picker = await screen.findByTestId("emoji-picker");
    await waitFor(() => expect(picker.contains(document.activeElement)).toBe(true));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Message actions" })).toBeNull());
    await act(async () => {
      fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    });
    expect(await screen.findByRole("dialog", { name: "Message actions" })).toBeTruthy();
    expect(screen.queryByTestId("emoji-picker")).toBeNull();
  });

  it("sticker picker: a modal sheet named by its visible title, Escape gives focus back", async () => {
    const catalog = [
      { id: "sun", label: "Sun", category: "weather", file: "sun.webp", animated: false },
      { id: "rain", label: "Rain", category: "weather", file: "rain.webp", animated: false },
    ];
    render(
      <Opener
        label="Add sticker"
        sheet={(close) => (
          <StickerPicker
            open
            date={new Date(2027, 2, 3)}
            currentStickerId={null}
            catalog={catalog}
            onSelect={() => {}}
            onRemove={() => {}}
            onClose={close}
          />
        )}
      />,
    );
    const opener = screen.getByRole("button", { name: "Add sticker" });
    const sheet = await openDialog(opener, /^Sticker for/);
    expectFocusTrapped(sheet);
    await expectNoAxeViolations(sheet);
    await closesOnEscape(sheet, opener);
  });
});

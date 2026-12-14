import { useState } from "react";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { Sheet, SheetClose, SheetTitle } from "@/components/ui/Sheet";
import { closesOnEscape, expectFocusTrapped, expectModalDialog, expectNoAxeViolations, openDialog } from "@/test/dialog";

function Opener({ sheet }: { sheet: (close: () => void) => React.ReactNode }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" onClick={() => setOpen(true)}>
        Open
      </button>
      {open && sheet(() => setOpen(false))}
    </>
  );
}

describe("Sheet", () => {
  it("is a named modal dialog from the bottom that traps focus, starts on its first button and gives focus back on Escape", async () => {
    render(
      <Opener
        sheet={(close) => (
          <Sheet title="Message actions" onClose={close} testId="sheet">
            <button type="button">Reply</button>
            <button type="button">Forward</button>
          </Sheet>
        )}
      />,
    );
    const opener = screen.getByRole("button", { name: "Open" });
    const sheet = await openDialog(opener, "Message actions");
    expect(sheet).toBe(screen.getByTestId("sheet"));
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Reply" }));
    expect(sheet.className).toContain("bottom-0");
    expectFocusTrapped(sheet);
    await expectNoAxeViolations(sheet);
    await closesOnEscape(sheet, opener);
  });

  it("closes on a tap outside, and locks the page behind from scrolling", async () => {
    const onClose = vi.fn();
    render(
      <Sheet title="Menu" side="left" onClose={onClose} overlayTestId="sheet-overlay">
        <button type="button">Saved</button>
      </Sheet>,
    );
    const sheet = await screen.findByRole("dialog", { name: "Menu" });
    await waitFor(() => expect(sheet.contains(document.activeElement)).toBe(true));
    expect(sheet.className).toContain("left-0");
    expect(document.body.hasAttribute("data-scroll-locked")).toBe(true);
    // Radix listens for a tap outside from the next tick on.
    await act(async () => {
      await new Promise((r) => setTimeout(r, 0));
    });
    fireEvent.pointerDown(screen.getByTestId("sheet-overlay"));
    fireEvent.click(screen.getByTestId("sheet-overlay"));
    await waitFor(() => expect(onClose).toHaveBeenCalledTimes(1));
  });

  it("takes a visible header named by its SheetTitle, with SheetClose", async () => {
    const onClose = vi.fn();
    render(
      <Sheet
        onClose={onClose}
        handle={false}
        header={
          <div>
            <SheetTitle>Sticker for 3 March</SheetTitle>
            <SheetClose aria-label="Close">×</SheetClose>
          </div>
        }
      >
        <button type="button">Sun</button>
      </Sheet>,
    );
    const sheet = await screen.findByRole("dialog", { name: "Sticker for 3 March" });
    expectModalDialog(sheet, { name: "Sticker for 3 March" });
    await expectNoAxeViolations(sheet);
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});

import { useState } from "react";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import type { ReactNode } from "react";
import { describe, expect, it, vi } from "vitest";
import { closesOnEscape, expectFocusTrapped, expectModalDialog, expectNoAxeViolations, openDialog } from "@/test/dialog";

vi.mock("@/lib/api", () => ({ apiGet: vi.fn(), apiPost: vi.fn(), apiPatch: vi.fn(), apiDelete: vi.fn() }));
vi.mock("@/lib/imageResize", async (orig) => ({
  ...(await orig<typeof import("@/lib/imageResize")>()),
  resizeImage: vi.fn(async () => new Blob(["x"])),
}));

import { AddressList } from "../ReadingPane/AddressComponents";
import { UnsubscribeButton } from "../ReadingPane/UnsubscribeButton";
import { CreateFolderDialog } from "../CreateFolderDialog";
import { DiscardAlertDialog } from "../ComposeDialog/DiscardAlertDialog";
import { AttachmentReminderDialog } from "../ComposeDialog/AttachmentReminderDialog";
import { ConfirmReadDialog } from "@/components/shared/NavBadge";
import { LinkDialog } from "../LinkDialog";
import { ImageSizeDialog } from "../ImageSizeDialog";
import type { MessageDetail } from "@/types/message";

function Providers({ children }: { children: ReactNode }) {
  return <QueryClientProvider client={new QueryClient()}>{children}</QueryClientProvider>;
}

/** A button that opens the dialog given, as the app's own openers do. */
function Opener({ label, dialog }: { label: string; dialog: (open: boolean, setOpen: (o: boolean) => void) => ReactNode }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" onClick={() => setOpen(true)}>
        {label}
      </button>
      {dialog(open, setOpen)}
    </>
  );
}

describe("mail dialogs (shared Dialog/AlertDialog)", () => {
  it("new folder: starts in the name field, traps focus, Escape gives focus back", async () => {
    render(
      <Providers>
        <Opener label="New folder" dialog={(open, setOpen) => <CreateFolderDialog open={open} onClose={() => setOpen(false)} />} />
      </Providers>,
    );
    const opener = screen.getByRole("button", { name: "New folder" });
    const dialog = await openDialog(opener, "Create new folder");
    expect(document.activeElement).toBe(screen.getByRole("textbox"));
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    await closesOnEscape(dialog, opener);
  });

  it("all recipients: Escape clears the filter first, then closes", async () => {
    const addresses = Array.from({ length: 8 }, (_, i) => ({ name: `Person ${i}`, address: `p${i}@example.com` }));
    render(
      <Providers>
        <AddressList addresses={addresses} />
      </Providers>,
    );
    const opener = screen.getByRole("button", { name: "+ 3 others" });
    const dialog = await openDialog(opener, "8 Recipients");
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    const find = screen.getByRole("textbox", { name: "Find recipient..." });
    act(() => find.focus());
    fireEvent.change(find, { target: { value: "Person 1" } });
    fireEvent.keyDown(find, { key: "Escape" });
    expect((find as HTMLInputElement).value).toBe("");
    expect(dialog.isConnected).toBe(true);
    await closesOnEscape(dialog, opener);
  });

  it("unsubscribe: an alertdialog that starts on Cancel", async () => {
    const message = {
      uid: 1,
      folder_name: "INBOX",
      from_name: "Example News",
      from_address: "news@example.com",
      unsubscribe: { one_click: true, http: "https://example.com/u", mailto: null },
    } as unknown as MessageDetail;
    render(
      <Providers>
        <UnsubscribeButton message={message} />
      </Providers>,
    );
    const opener = screen.getByRole("button", { name: "Unsubscribe" });
    const dialog = await openDialog(opener, /Example News/, "alertdialog");
    expect(document.activeElement?.textContent).toBe("Cancel");
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    await closesOnEscape(dialog, opener);
  });

  it("discard draft and attachment reminder: alertdialogs; the reminder starts on Go back", async () => {
    const onConfirm = vi.fn();
    const onOpenChange = vi.fn();
    const { unmount } = render(<DiscardAlertDialog open onOpenChange={onOpenChange} onConfirm={onConfirm} />);
    const discard = await screen.findByRole("alertdialog");
    await waitFor(() => expect(discard.contains(document.activeElement)).toBe(true));
    expectModalDialog(discard, { name: /discard/i, role: "alertdialog" });
    await expectNoAxeViolations(discard);
    fireEvent.click(screen.getByRole("button", { name: "Discard" }));
    expect(onConfirm).toHaveBeenCalledTimes(1);
    expect(onOpenChange).toHaveBeenCalledWith(false);
    unmount();

    render(<AttachmentReminderDialog open onOpenChange={() => {}} onConfirm={() => {}} />);
    const reminder = await screen.findByRole("alertdialog");
    await waitFor(() => expect(reminder.contains(document.activeElement)).toBe(true));
    expect(document.activeElement).not.toBe(screen.getByRole("button", { name: "Send anyway" }));
    expectFocusTrapped(reminder);
    await expectNoAxeViolations(reminder);
  });

  it("mark all read: stays open while pending", async () => {
    const onOpenChange = vi.fn();
    render(
      <ConfirmReadDialog
        open
        onOpenChange={onOpenChange}
        title="Mark 12 messages read?"
        description="In every folder."
        confirmLabel="Mark read"
        pendingLabel="Marking…"
        pending
        onConfirm={() => {}}
      />,
    );
    const dialog = await screen.findByRole("alertdialog", { name: "Mark 12 messages read?" });
    // Both buttons are off: focus is on the panel.
    await waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));
    expectModalDialog(dialog, { name: "Mark 12 messages read?", role: "alertdialog" });
    await expectNoAxeViolations(dialog);
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(onOpenChange).not.toHaveBeenCalled();
  });

  it("link (in the editor): starts in the address, Escape cancels without reaching the page", async () => {
    const onDone = vi.fn();
    render(<LinkDialog current="https://old.example" onDone={onDone} />);
    const dialog = await screen.findByRole("dialog", { name: "Link" });
    await waitFor(() => expect(document.activeElement).toBe(screen.getByLabelText("URL")));
    expectModalDialog(dialog, { name: "Link" });
    // On phones a centred card, so the text being linked stays in view.
    expect(dialog.className).toContain("top-1/2");
    expect(dialog.className.split(" ")).not.toContain("bottom-0");
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    const page = vi.fn();
    window.addEventListener("keydown", page);
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    window.removeEventListener("keydown", page);
    expect(onDone).toHaveBeenCalledWith(null);
    expect(page).not.toHaveBeenCalled();
  });

  it("image size: Enter inserts the chosen size", async () => {
    const onChoose = vi.fn();
    const file = new File(["x"], "photo.jpg", { type: "image/jpeg" });
    render(<ImageSizeDialog file={file} info={{ width: 4000, height: 3000 }} onChoose={onChoose} />);
    const dialog = await screen.findByRole("dialog");
    await waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));
    expect(dialog.className.split(" ")).not.toContain("bottom-0");
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    fireEvent.keyDown(document.activeElement!, { key: "Enter" });
    expect(onChoose).toHaveBeenCalledWith("medium", false);
  });
});

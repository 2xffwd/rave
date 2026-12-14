import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { useState } from "react";
import { describe, expect, it } from "vitest";
import { closesOnEscape, expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";
import { ImageViewer } from "../ImageViewer";
import { AttachmentPreviewer } from "@/components/mail/ReadingPane/AttachmentPreviewer";
import { AttachmentPreviewDialog } from "@/components/mail/ComposeDialog/AttachmentPreviewDialog";
import type { Attachment } from "@/types/message";

/** A button that opens the viewer given, as the app's own openers do. */
function Opener({ label, viewer }: { label: string; viewer: (close: () => void) => React.ReactNode }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" onClick={() => setOpen(true)}>
        {label}
      </button>
      {open && viewer(() => setOpen(false))}
    </>
  );
}

async function open(label: string, name: string | RegExp): Promise<{ dialog: HTMLElement; opener: HTMLElement }> {
  const opener = screen.getByRole("button", { name: label });
  act(() => opener.focus());
  await act(async () => {
    fireEvent.click(opener);
  });
  const dialog = await screen.findByRole("dialog", { name });
  await waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));
  return { dialog, opener };
}

const pic = (id: string, filename: string): Attachment => ({
  id,
  filename,
  content_type: "image/png",
  size: 2048,
  content_id: null,
  inline: false,
});

describe("viewers (shared Dialog, size full)", () => {
  it("the picture viewer: a modal dialog named by the picture, focus kept in it, Escape gives focus back", async () => {
    render(<Opener label="Open picture" viewer={(close) => <ImageViewer src="/a.png" name="beach.png" download="/a.png" onClose={close} />} />);
    const { dialog, opener } = await open("Open picture", "beach.png");
    expectModalDialog(dialog, { name: "beach.png" });
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    await closesOnEscape(dialog, opener);
  });

  it("the attachment viewer: arrows go between the files, Escape closes and gives focus back", async () => {
    const files = [pic("1", "one.png"), pic("2", "two.png"), pic("3", "three.png")];
    render(
      <Opener
        label="Preview"
        viewer={(close) => <AttachmentPreviewer attachments={files} baseUrl="/api/att" accountId={null} initialIndex={0} onClose={close} />}
      />,
    );
    const { dialog, opener } = await open("Preview", /one\.png/);
    expectModalDialog(dialog, { name: /one\.png/ });
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    act(() => dialog.focus());
    fireEvent.keyDown(dialog, { key: "ArrowRight" });
    await waitFor(() => expect(screen.getByRole("dialog", { name: /two\.png/ })).toBe(dialog));
    fireEvent.keyDown(dialog, { key: "ArrowLeft" });
    await waitFor(() => expect(screen.getByRole("dialog", { name: /one\.png/ })).toBe(dialog));
    // The app's shortcuts stand aside while it is open.
    expect(document.querySelector("[data-attachment-preview]")).not.toBeNull();
    await closesOnEscape(dialog, opener);
  });

  it("a preview opened from inside another: Escape closes only the top one", async () => {
    const inner = [pic("9", "inner.png")];
    render(
      <Opener
        label="Preview"
        viewer={(close) => (
          <AttachmentPreviewer attachments={[pic("1", "outer.png")]} baseUrl="/api/att" accountId={null} initialIndex={0} onClose={close} />
        )}
      />,
    );
    const { dialog: outer } = await open("Preview", /outer\.png/);
    const second = document.createElement("div");
    document.body.appendChild(second);
    const { unmount } = render(
      <AttachmentPreviewer attachments={inner} baseUrl="/api/att" accountId={null} initialIndex={0} onClose={() => unmount()} />,
      { container: second },
    );
    const top = await screen.findByRole("dialog", { name: /inner\.png/ });
    await waitFor(() => expect(top.contains(document.activeElement)).toBe(true));
    await act(async () => {
      fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    });
    await waitFor(() => expect(top.isConnected).toBe(false));
    expect(outer.isConnected).toBe(true);
    second.remove();
  });

  it("the compose attachment preview: a modal dialog, axe-clean, closes on Escape", async () => {
    render(
      <Opener
        label="Preview attachment"
        viewer={(close) => (
          <AttachmentPreviewDialog
            attachment={{ id: "1", filename: "notes.bin", contentType: "application/octet-stream", size: 10 }}
            previewUrl="/api/drafts/d/attachments/1/content"
            onClose={close}
          />
        )}
      />,
    );
    const { dialog, opener } = await open("Preview attachment", /notes\.bin/);
    expectModalDialog(dialog, { name: /notes\.bin/ });
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    await closesOnEscape(dialog, opener);
  });
});

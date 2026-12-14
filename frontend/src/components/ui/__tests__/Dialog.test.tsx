import { useRef, useState } from "react";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { Dialog, DialogClose, DialogTitle } from "@/components/ui/Dialog";
import { AlertDialog, useConfirm } from "@/components/ui/AlertDialog";
import { answerConfirm } from "@/test/confirm";
import { closesOnEscape, expectFocusTrapped, expectModalDialog, expectNoAxeViolations, openDialog } from "@/test/dialog";

function Opener({
  dialog,
}: {
  dialog: (close: () => void) => React.ReactNode;
}) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" onClick={() => setOpen(true)}>
        Open
      </button>
      {open && dialog(() => setOpen(false))}
    </>
  );
}

function Form({ close, ...props }: { close: () => void } & Partial<Omit<React.ComponentProps<typeof Dialog>, "title" | "header">>) {
  return (
    <Dialog
      title="Rename"
      description="A new name for the group"
      onClose={close}
      footer={
        <>
          <DialogClose asChild>
            <button type="button">Cancel</button>
          </DialogClose>
          <button type="button">Save</button>
        </>
      }
      {...props}
    >
      <input aria-label="Name" />
    </Dialog>
  );
}

describe("Dialog", () => {
  it("is a labelled modal dialog that traps focus, starts on the first field and returns focus on Escape", async () => {
    render(<Opener dialog={(close) => <Form close={close} />} />);
    const opener = screen.getByRole("button", { name: "Open" });
    const dialog = await openDialog(opener, "Rename");
    expect(document.activeElement).toBe(screen.getByRole("textbox", { name: "Name" }));
    expect(document.getElementById(dialog.getAttribute("aria-describedby")!)?.textContent).toBe("A new name for the group");
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    await closesOnEscape(dialog, opener);
  });

  it("closes on a click outside, the × and DialogClose", async () => {
    const onClose = vi.fn();
    render(<Form close={onClose} />);
    await screen.findByRole("dialog");
    fireEvent.pointerDown(screen.getByTestId("dialog-overlay-transition"));
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    fireEvent.click(screen.getByRole("button", { name: "Cancel" }));
    expect(onClose).toHaveBeenCalledTimes(3);
  });

  it("does not close while not dismissable, and has no ×", async () => {
    const onClose = vi.fn();
    render(<Form close={onClose} dismissable={false} />);
    const dialog = await screen.findByRole("dialog");
    fireEvent.keyDown(dialog, { key: "Escape" });
    fireEvent.pointerDown(screen.getByTestId("dialog-overlay-transition"));
    expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
    expect(onClose).not.toHaveBeenCalled();
  });

  it("stays open on a click outside with dismissOnOutside off, Escape still closes", async () => {
    const onClose = vi.fn();
    render(<Form close={onClose} dismissOnOutside={false} />);
    const dialog = await screen.findByRole("dialog");
    fireEvent.pointerDown(screen.getByTestId("dialog-overlay-transition"));
    expect(onClose).not.toHaveBeenCalled();
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("asks confirmClose first (unsaved changes) and closes only on yes", async () => {
    const onClose = vi.fn();
    function Guarded() {
      const confirm = useConfirm();
      return <Form close={onClose} confirmClose={() => confirm({ message: "Discard the changes?", confirmLabel: "Discard" })} />;
    }
    render(<Guarded />);
    const dialog = await screen.findByRole("dialog", { name: "Rename" });
    await act(async () => {
      fireEvent.keyDown(dialog, { key: "Escape" });
    });
    expect(await answerConfirm("Cancel")).toBe("Discard the changes?");
    expect(onClose).not.toHaveBeenCalled();
    // The question's Escape closed only the question (once it has gone, the dialog is in view again).
    await waitFor(() => expect(screen.getByRole("dialog", { name: "Rename" })).toBe(dialog));
    await act(async () => {
      fireEvent.keyDown(dialog, { key: "Escape" });
    });
    await answerConfirm("Discard");
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it("closes only the top one of two stacked dialogs on Escape", async () => {
    const outer = vi.fn();
    function Stacked() {
      const [inner, setInner] = useState(true);
      return (
        <Dialog title="Outer" onClose={outer}>
          <button type="button">Outer button</button>
          {inner && (
            <Dialog title="Inner" onClose={() => setInner(false)}>
              <button type="button">Inner button</button>
            </Dialog>
          )}
        </Dialog>
      );
    }
    render(<Stacked />);
    const inner = await screen.findByRole("dialog", { name: "Inner" });
    await act(async () => {
      fireEvent.keyDown(document.activeElement ?? inner, { key: "Escape" });
    });
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Inner" })).toBeNull());
    expect(outer).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog", { name: "Outer" })).not.toBeNull();
  });

  it("starts on initialFocus, or on the panel with initialFocus={false}", async () => {
    function WithRef() {
      const [el, setEl] = useState<HTMLButtonElement | null>(null);
      return (
        <Dialog title="Pick" onClose={() => {}} initialFocus={{ current: el }}>
          <input aria-label="First" />
          <button ref={setEl} type="button">
            Second
          </button>
        </Dialog>
      );
    }
    const { unmount } = render(<WithRef />);
    await screen.findByRole("dialog");
    // The ref is set after the first render; the panel's autofocus runs once mounted.
    await waitFor(() => expect(document.activeElement?.textContent).toBe("Second"));
    unmount();
    render(<Form close={() => {}} initialFocus={false} testId="panel" />);
    await waitFor(() => expect(document.activeElement).toBe(screen.getByTestId("panel")));
  });

  it("locks the page behind from scrolling while open", async () => {
    const { unmount } = render(<Form close={() => {}} />);
    await screen.findByRole("dialog");
    expect(document.body.hasAttribute("data-scroll-locked")).toBe(true);
    unmount();
    await waitFor(() => expect(document.body.hasAttribute("data-scroll-locked")).toBe(false));
  });

  it("is a sheet on phones for sm/md and full screen for lg/full unless told", async () => {
    const { rerender } = render(<Form close={() => {}} testId="panel" />);
    const panel = () => screen.getByTestId("panel");
    expect(panel().className).toContain("bottom-0");
    expect(panel().className).toContain("rounded-t-xl");
    rerender(<Form close={() => {}} testId="panel" size="lg" />);
    expect(panel().className).toContain("top-[var(--demo-banner-h,0px)]");
    rerender(<Form close={() => {}} testId="panel" size="lg" mobile="center" />);
    expect(panel().className).toContain("top-1/2");
  });

  it("titles only for screen readers with hideTitle", async () => {
    render(<Form close={() => {}} hideTitle />);
    const dialog = await screen.findByRole("dialog", { name: "Rename" });
    expectModalDialog(dialog, { name: "Rename" });
    expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
  });

  it("takes a header of its own, named by the DialogTitle in it", async () => {
    const onClose = vi.fn();
    render(
      <Dialog
        onClose={onClose}
        header={
          <div>
            <DialogTitle>photo.jpg</DialogTitle>
            <DialogClose aria-label="Close viewer">×</DialogClose>
          </div>
        }
      >
        <p>picture</p>
      </Dialog>,
    );
    const dialog = await screen.findByRole("dialog", { name: "photo.jpg" });
    expectModalDialog(dialog, { name: "photo.jpg" });
    expect(screen.queryByRole("button", { name: "Close" })).toBeNull();
    await expectNoAxeViolations(dialog);
    fireEvent.click(screen.getByRole("button", { name: "Close viewer" }));
    expect(onClose).toHaveBeenCalledTimes(1);
  });
});

describe("AlertDialog", () => {
  it("is an alertdialog that starts on its action and confirms", async () => {
    const onConfirm = vi.fn();
    render(<AlertDialog title="Archive?" description="It goes to Archive." confirmLabel="Archive" onConfirm={onConfirm} onCancel={() => {}} />);
    const dialog = await screen.findByRole("alertdialog", { name: "Archive?" });
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Archive" })));
    expectModalDialog(dialog, { name: "Archive?", role: "alertdialog" });
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    fireEvent.click(screen.getByRole("button", { name: "Archive" }));
    expect(onConfirm).toHaveBeenCalledTimes(1);
  });

  it("starts on Cancel when destructive, cancels on Escape, but not while pending", async () => {
    const onCancel = vi.fn();
    const { rerender } = render(<AlertDialog title="Delete?" destructive confirmLabel="Delete" onConfirm={() => {}} onCancel={onCancel} />);
    const dialog = await screen.findByRole("alertdialog");
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "Cancel" })));
    rerender(<AlertDialog title="Delete?" destructive confirmLabel="Delete" pendingLabel="Deleting…" pending onConfirm={() => {}} onCancel={onCancel} />);
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(onCancel).not.toHaveBeenCalled();
    expect((screen.getByRole("button", { name: "Deleting…" }) as HTMLButtonElement).disabled).toBe(true);
    rerender(<AlertDialog title="Delete?" destructive confirmLabel="Delete" onConfirm={() => {}} onCancel={onCancel} />);
    fireEvent.keyDown(dialog, { key: "Escape" });
    expect(onCancel).toHaveBeenCalledTimes(1);
  });
  it("gives focus to fallbackFocus when the opener went away with the answer", async () => {
    function Page() {
      const [dirty, setDirty] = useState(true);
      const [asking, setAsking] = useState(false);
      const field = useRef<HTMLInputElement>(null);
      return (
        <>
          <input ref={field} aria-label="Period" />
          {dirty && (
            <button type="button" onClick={() => setAsking(true)}>
              Save
            </button>
          )}
          <AlertDialog
            open={asking}
            title="Delete?"
            destructive
            onConfirm={() => {}}
            onCancel={() => {
              setAsking(false);
              setDirty(false);
            }}
            fallbackFocus={field}
          />
        </>
      );
    }
    render(<Page />);
    const dialog = await openDialog(screen.getByRole("button", { name: "Save" }), "Delete?", "alertdialog");
    await act(async () => {
      fireEvent.keyDown(document.activeElement ?? dialog, { key: "Escape" });
    });
    await waitFor(() => expect(dialog.isConnected).toBe(false));
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("textbox", { name: "Period" })));
  });
});

import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { choose, confirmDialog, useConfirm } from "@/components/shared/ConfirmDialog";
import { answerConfirm, confirmText, findConfirm } from "@/test/confirm";
import { useUiStore } from "@/stores/useUiStore";
import { expectFocusTrapped, expectModalDialog, expectNoAxeViolations } from "@/test/dialog";

/** Asks once the host is rendered (render() mounts it, as the app's root does). */
function ask<T>(question: () => Promise<T>): Promise<T> {
  render(<div />);
  let result!: Promise<T>;
  act(() => {
    result = question();
  });
  return result;
}

describe("ConfirmDialog", () => {
  it("gives true for the confirm button, with the action's name on it", async () => {
    const answer = ask(() => confirmDialog({ message: "Delete the tag “x”?", confirmLabel: "Delete", destructive: true }));
    expect(await answerConfirm("Delete")).toBe("Delete the tag “x”?");
    await expect(answer).resolves.toBe(true);
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
  });

  it("gives false for Cancel", async () => {
    const answer = ask(() => confirmDialog({ message: "Sure?" }));
    await answerConfirm("Cancel");
    await expect(answer).resolves.toBe(false);
  });

  it("gives false on Escape", async () => {
    const answer = ask(() => confirmDialog({ message: "Sure?" }));
    const dialog = await findConfirm();
    await act(async () => {
      fireEvent.keyDown(dialog, { key: "Escape" });
    });
    await expect(answer).resolves.toBe(false);
  });

  it("gives false on a click outside", async () => {
    const answer = ask(() => confirmDialog({ message: "Sure?" }));
    await findConfirm();
    await act(async () => {
      fireEvent.click(screen.getByTestId("alert-dialog-overlay-transition"));
    });
    await expect(answer).resolves.toBe(false);
  });

  it("is an alert dialog named by its question, OK by default, and starts on the yes button", async () => {
    const answer = ask(() => confirmDialog({ message: "Rebuild the index?" }));
    const dialog = await findConfirm();
    expect(dialog.getAttribute("aria-labelledby")).toBeTruthy();
    expect(confirmText(dialog)).toBe("Rebuild the index?");
    const ok = within(dialog).getByRole("button", { name: "OK" });
    expect(ok.className).toContain("bg-primary");
    expect(ok.hasAttribute("data-destructive")).toBe(false);
    await waitFor(() => expect(document.activeElement).toBe(ok));
    await answerConfirm("OK");
    await expect(answer).resolves.toBe(true);
  });

  it("a destructive question has a red button and starts on Cancel", async () => {
    const answer = ask(() => confirmDialog({ message: "Revoke?", confirmLabel: "Revoke", destructive: true }));
    const dialog = await findConfirm();
    const revoke = within(dialog).getByRole("button", { name: "Revoke" });
    expect(revoke.className).toContain("bg-destructive");
    expect(revoke.hasAttribute("data-destructive")).toBe(true);
    await waitFor(() => expect(document.activeElement).toBe(within(dialog).getByRole("button", { name: "Cancel" })));
    await answerConfirm("Cancel");
    await expect(answer).resolves.toBe(false);
  });

  it("shows a title above the message, which describes the dialog", async () => {
    const answer = ask(() => confirmDialog({ title: "Empty trash", message: "This can't be undone." }));
    const dialog = await findConfirm();
    expect(within(dialog).getByRole("heading", { name: "Empty trash" })).toBeTruthy();
    expect(confirmText(dialog)).toBe("This can't be undone.");
    await answerConfirm("Cancel");
    await answer;
  });

  it("choose gives the picked value, or null when cancelled", async () => {
    const pick = ask(() =>
      choose({ message: "Which?", choices: [{ value: "one", label: "Only this" }, { value: "all", label: "All of them" }] }),
    );
    await answerConfirm("Only this");
    await expect(pick).resolves.toBe("one");

    let again!: Promise<string | null>;
    act(() => {
      again = choose({ message: "Which?", choices: [{ value: "one", label: "Only this" }] });
    });
    await answerConfirm("Cancel");
    await expect(again).resolves.toBeNull();
  });

  it("asks questions one at a time, in turn", async () => {
    render(<div />);
    let first!: Promise<boolean>;
    let second!: Promise<boolean>;
    act(() => {
      first = confirmDialog({ message: "First?" });
      second = confirmDialog({ message: "Second?" });
    });
    expect(await answerConfirm("OK")).toBe("First?");
    await expect(first).resolves.toBe(true);
    await waitFor(() => expect(screen.getAllByRole("alertdialog").map(confirmText)).toEqual(["Second?"]));
    // The next question starts where a new one would.
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("button", { name: "OK" })));
    expect(await answerConfirm("Cancel")).toBe("Second?");
    await expect(second).resolves.toBe(false);
  });

  it("is the shared AlertDialog: modal, focus kept in it and given back, axe-clean; multi-choice starts on the main one", async () => {
    render(<button type="button">Asker</button>);
    const asker = screen.getByRole("button", { name: "Asker" });
    act(() => asker.focus());
    let pick!: Promise<string | null>;
    act(() => {
      pick = choose({ title: "Apply to", message: "Which events?", choices: [{ value: "one", label: "This one" }, { value: "all", label: "All" }] });
    });
    const dialog = await findConfirm();
    expectModalDialog(dialog, { name: "Apply to", role: "alertdialog" });
    await waitFor(() => expect(document.activeElement).toBe(within(dialog).getByRole("button", { name: "All" })));
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    await answerConfirm("This one");
    await expect(pick).resolves.toBe("one");
    await waitFor(() => expect(document.activeElement).toBe(asker));
  });

  it("useConfirm gives the same function on every render", () => {
    expect(useConfirm()).toBe(confirmDialog);
  });

  it("animates with the app's motion settings", async () => {
    act(() => useUiStore.setState({ effectiveAnimationMode: "medium" }));
    const answer = ask(() => confirmDialog({ message: "Sure?" }));
    await findConfirm();
    for (const id of ["alert-dialog-overlay-transition", "confirm-dialog-content-transition"]) {
      expect(screen.getByTestId(id).getAttribute("data-motion-props")).toBeTruthy();
    }
    await answerConfirm("Cancel");
    await answer;
  });

  it("withdraws a question when its signal aborts, and asks none on an aborted one", async () => {
    const c = new AbortController();
    const first = ask(() => choose({ message: "Save before closing?", choices: [{ value: "save", label: "Save" }], signal: c.signal }));
    const second = choose({ message: "Next question", choices: [{ value: 1, label: "OK" }] });
    await findConfirm();
    act(() => c.abort());
    await expect(first).resolves.toBeNull();
    // The next one in the queue takes its place.
    expect(await answerConfirm("OK")).toBe("Next question");
    await expect(second).resolves.toBe(1);
    await expect(choose({ message: "Too late", choices: [{ value: 1, label: "OK" }], signal: c.signal })).resolves.toBeNull();
    expect(screen.queryByRole("alertdialog")).toBeNull();
  });
});

import { act, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { expect } from "vitest";

/*
 * Answering Rave's own confirm dialog (components/shared/ConfirmDialog) in a
 * test. Every render has its ConfirmDialogHost (IntlTestProvider), as the app
 * has at its root.
 */

/** The open question's dialog (waits for it). */
export function findConfirm(): Promise<HTMLElement> {
  return screen.findByRole("alertdialog");
}

/** The open question's text: its message (also when it has a title). */
export function confirmText(dialog: HTMLElement): string {
  const id = dialog.getAttribute("aria-describedby") ?? dialog.getAttribute("aria-labelledby");
  return (id && document.getElementById(id)?.textContent) || "";
}

/**
 * Answers the open question with the button of that name ("Cancel" says no)
 * and gives the question's text.
 */
export async function answerConfirm(button: string | RegExp): Promise<string> {
  const dialog = await findConfirm();
  const text = confirmText(dialog);
  await act(async () => {
    fireEvent.click(within(dialog).getByRole("button", { name: button }));
  });
  // Answered once it has gone (the page behind is in view again) or shows the
  // next question.
  await waitFor(() => expect(!dialog.isConnected || confirmText(dialog) !== text).toBe(true));
  return text;
}

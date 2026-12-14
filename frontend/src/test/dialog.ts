import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import axe from "axe-core";
import { expect } from "vitest";

/*
 * What every modal dialog does (components/ui/Dialog and AlertDialog), as
 * assertions for a test of a dialog:
 *
 *   const dialog = await openDialog(screen.getByRole("button", { name: "New group" }), "New group");
 *   expectFocusTrapped(dialog);
 *   await expectNoAxeViolations(dialog);
 *   await closesOnEscape(dialog, opener);
 */

const TABBABLE =
  'input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), button:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])';

function tabbables(dialog: HTMLElement): HTMLElement[] {
  // Not what is hidden (a file input behind its button): Tab skips it too.
  return Array.from(dialog.querySelectorAll<HTMLElement>(TABBABLE)).filter((el) => !el.closest("[hidden]"));
}

/** role, aria-modal, named by its title (and described by its description when it has one), focus inside. */
export function expectModalDialog(
  dialog: HTMLElement,
  { name, role = "dialog" }: { name: string | RegExp; role?: "dialog" | "alertdialog" },
): void {
  expect(dialog.getAttribute("role")).toBe(role);
  expect(dialog.getAttribute("aria-modal")).toBe("true");
  const labelId = dialog.getAttribute("aria-labelledby");
  expect(labelId, "aria-labelledby").toBeTruthy();
  const label = document.getElementById(labelId!)?.textContent ?? "";
  if (typeof name === "string") expect(label).toBe(name);
  else expect(label).toMatch(name);
  const describedBy = dialog.getAttribute("aria-describedby");
  if (describedBy) expect(document.getElementById(describedBy), "aria-describedby target").not.toBeNull();
  expect(dialog.contains(document.activeElement), "focus is in the dialog").toBe(true);
}

/** Opens a dialog with its button and checks it (expectModalDialog); gives the dialog. */
export async function openDialog(
  opener: HTMLElement,
  name: string | RegExp,
  role: "dialog" | "alertdialog" = "dialog",
): Promise<HTMLElement> {
  opener.focus();
  await act(async () => {
    fireEvent.click(opener);
  });
  const dialog = await screen.findByRole(role, { name });
  await waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));
  expectModalDialog(dialog, { name, role });
  return dialog;
}

/** Tab from the last field goes to the first, Shift+Tab back, and focus put outside comes back in. */
export function expectFocusTrapped(dialog: HTMLElement): void {
  const items = tabbables(dialog);
  expect(items.length, "the dialog has something to focus").toBeGreaterThan(0);
  const first = items[0];
  const last = items[items.length - 1];
  act(() => last.focus());
  fireEvent.keyDown(last, { key: "Tab" });
  expect(document.activeElement).toBe(first);
  fireEvent.keyDown(first, { key: "Tab", shiftKey: true });
  expect(document.activeElement).toBe(last);
  const outside = document.createElement("button");
  document.body.appendChild(outside);
  try {
    act(() => outside.focus());
    expect(dialog.contains(document.activeElement), "focus moved outside comes back").toBe(true);
  } finally {
    outside.remove();
  }
}

/** Escape closes the dialog and focus goes back to the button that opened it. */
export async function closesOnEscape(dialog: HTMLElement, opener?: HTMLElement): Promise<void> {
  await act(async () => {
    fireEvent.keyDown(document.activeElement ?? dialog, { key: "Escape" });
  });
  await waitFor(() => expect(dialog.isConnected).toBe(false));
  if (opener) await waitFor(() => expect(document.activeElement).toBe(opener));
}

/** axe finds nothing wrong in the dialog (colour contrast is not measurable in jsdom). */
export async function expectNoAxeViolations(dialog: HTMLElement): Promise<void> {
  const result = await axe.run(dialog, {
    rules: { "color-contrast": { enabled: false }, region: { enabled: false } },
  });
  const found = result.violations.map((v) => `${v.id}: ${v.nodes.map((n) => n.target.join(" ")).join(", ")}`);
  expect(found).toEqual([]);
}

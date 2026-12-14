import { useState, type ReactNode } from "react";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { closesOnEscape, expectFocusTrapped, expectNoAxeViolations, openDialog } from "@/test/dialog";
import { createReauthStore } from "@/hooks/useReauth";

vi.mock("@/hooks/useMfa", () => ({ useMfaStatus: () => ({ data: { totp_enabled: true, passkey_count: 0, second_factor_count: 0 } }) }));

import { AddUserDialog, DeleteUserDialog, OneTimePasswordDialog } from "../admin/AdminDialogs";
import { ReauthPrompt } from "../ReauthDialog";

/** A button that opens `dialog`, so focus has somewhere to go back to. */
function Opener({ dialog }: { dialog: (close: () => void) => ReactNode }) {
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

async function checkDialog(dialog: (close: () => void) => ReactNode, name: string | RegExp) {
  render(<Opener dialog={dialog} />);
  const opener = screen.getByRole("button", { name: "Open" });
  const el = await openDialog(opener, name);
  expectFocusTrapped(el);
  await expectNoAxeViolations(el);
  await closesOnEscape(el, opener);
}

describe("Settings dialogs (shared Dialog)", () => {
  it("Add user", async () => {
    await checkDialog((close) => <AddUserDialog onAdd={async () => {}} onClose={close} />, "Add user");
  });

  it("One-time password", async () => {
    await checkDialog(
      (close) => <OneTimePasswordDialog otp={{ login: "anna@example.com", password: "s3cret-pass" }} onClose={close} />,
      /password/i,
    );
  });

  it("Delete user: the button works once the login is typed", async () => {
    const onDelete = vi.fn(async () => {});
    await checkDialog(
      (close) => <DeleteUserDialog login="anna@example.com" title="Delete anna@example.com?" description="Gone for good." onDelete={onDelete} onClose={close} />,
      "Delete anna@example.com?",
    );
    fireEvent.click(screen.getByRole("button", { name: "Open" }));
    const confirm = await screen.findByRole("button", { name: /delete/i });
    expect((confirm as HTMLButtonElement).disabled).toBe(true);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "anna@example.com" } });
    await act(async () => {
      fireEvent.click(confirm);
    });
    expect(onDelete).toHaveBeenCalled();
  });

  it("Re-authentication prompt: password and code, Escape answers no", async () => {
    const store = createReauthStore();
    render(
      <>
        <button type="button">Change</button>
        <ReauthPrompt store={store} reauthenticate={async () => {}} title="Confirm it's you" description="Enter your password." idPrefix="t" />
      </>,
    );
    const opener = screen.getByRole("button", { name: "Change" });
    opener.focus();
    let answer: Promise<boolean> | undefined;
    act(() => {
      answer = store.getState().ask();
    });
    const dialog = await screen.findByRole("dialog", { name: "Confirm it's you" });
    expect(document.activeElement?.id).toBe("t-password");
    expectFocusTrapped(dialog);
    await expectNoAxeViolations(dialog);
    await closesOnEscape(dialog, opener);
    await expect(answer).resolves.toBe(false);
  });
});

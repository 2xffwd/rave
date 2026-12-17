import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { useComposeStore } from "@/stores/useComposeStore";
import type { Identity } from "@/types/identity";

/**
 * In plain-text mode the signature is text ("-- " and its lines), never HTML:
 * after switching to plain text, when the From identity changes, and with the
 * signature button; back in rich text it is one signature block again.
 */

const identity = (id: number, email: string, signature: string, isDefault = false): Identity =>
  ({
    id,
    display_name: email.split("@")[0],
    email,
    signature_html: signature,
    is_default: isDefault,
    created_at: "2026-01-01T00:00:00Z",
    updated_at: "2026-01-01T00:00:00Z",
  }) as Identity;

const IDENTITIES = [
  identity(1, "me@example.com", "<p>Default signature</p>", true),
  identity(2, "shop@example.org", "<p>Shop signature</p><p>example.org</p>"),
];

vi.mock("@/hooks/useIdentities", () => ({ useIdentities: () => ({ data: IDENTITIES }) }));
vi.mock("@/hooks/useCompose", () => {
  const m = () => ({ isPending: false, mutate: vi.fn(), mutateAsync: vi.fn() });
  return {
    useEnqueueOutbox: m,
    useCancelOutbox: m,
    useSaveDraft: m,
    useUploadAttachment: m,
    useDeleteAttachment: m,
    useDeleteDraft: m,
  };
});
vi.mock("@/hooks/usePgp", () => ({ usePgpKeys: () => ({ data: null }), useServerCapability: () => false }));
vi.mock("@/hooks/useDisplayPreferences", () => ({ useDisplayPreferences: () => ({ data: { undo_send_delay: 5 } }) }));
vi.mock("@/hooks/useIsMobile", () => ({ useIsMobile: () => false }));
vi.mock("@/hooks/useAutocomplete", () => ({ useAutocomplete: () => ({ results: [] }) }));
vi.mock("@tanstack/react-query", () => ({ useQueryClient: () => ({ setQueryData: vi.fn() }) }));
vi.mock("next/dynamic", () => ({ default: () => () => <div data-testid="rich-text-editor" /> }));

import { ComposeDialog } from "../ComposeDialog";

const body = () => useComposeStore.getState().body;
const delimiters = (text: string) => (text.match(/(^|\n)-- \n/g) ?? []).length;
const fromSelect = () =>
  screen.getAllByRole("combobox").find((s) => s.querySelector('option[value="2"]')) as HTMLSelectElement;

afterEach(() => {
  act(() => useComposeStore.getState().reset());
});

describe("the signature in plain-text mode", () => {
  it("is text after switching to plain text, swapped as text with the identity, and one block again in rich text", async () => {
    renderWithIntl(<ComposeDialog />);
    act(() => useComposeStore.getState().openCompose());
    await waitFor(() => expect(body()).toContain("Default signature"));

    fireEvent.click(screen.getByTitle("Switch to plain text"));
    expect(useComposeStore.getState().isHtml).toBe(false);
    expect(body()).toContain("-- \nDefault signature");
    expect(body()).not.toMatch(/[<>]/);

    fireEvent.change(fromSelect(), { target: { value: "2" } });
    expect(body()).toContain("-- \nShop signature\nexample.org");
    expect(body()).not.toContain("Default signature");
    expect(body()).not.toMatch(/[<>]/);
    expect(delimiters(body())).toBe(1);

    fireEvent.click(screen.getByTitle("Switch to rich text"));
    expect(useComposeStore.getState().isHtml).toBe(true);
    expect((body().match(/data-signature="true"/g) ?? []).length).toBe(1);
    expect(body()).toContain("Shop signature");
  });

  it("the signature button removes and adds it as text", async () => {
    renderWithIntl(<ComposeDialog />);
    act(() => useComposeStore.getState().openCompose());
    await waitFor(() => expect(body()).toContain("Default signature"));
    fireEvent.click(screen.getByTitle("Switch to plain text"));
    act(() => useComposeStore.getState().setField("body", `Hello Bob${body()}`));

    fireEvent.click(screen.getByTitle("Remove signature"));
    expect(body()).toBe("Hello Bob");

    fireEvent.click(screen.getByTitle("Add signature"));
    expect(body()).toBe("Hello Bob\n\n-- \nDefault signature");
  });
});

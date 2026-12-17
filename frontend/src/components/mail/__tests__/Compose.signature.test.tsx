import { act, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { useComposeStore } from "@/stores/useComposeStore";
import type { Identity } from "@/types/identity";

/**
 * Which signature compose puts in the body when it opens: the default
 * identity's for new mail, the identity a reply is answered from (the address
 * the mail came to) for a reply, and nothing more for a message that already
 * holds its signature.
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
  identity(2, "shop@example.org", "<p>Shop signature</p>"),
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

const signatures = (body: string) => (body.match(/data-signature="true"/g) ?? []).length;

afterEach(() => {
  act(() => useComposeStore.getState().reset());
});

describe("the signature when compose opens", () => {
  it("a reply gets the signature of the identity it is answered from", async () => {
    renderWithIntl(<ComposeDialog />);
    act(() =>
      useComposeStore.getState().openReply({
        to: "anna@example.net",
        cc: "",
        subject: "Re: Order",
        body: "<p></p>",
        quotedHtml: "<p>Where is my order?</p>",
        quotedText: null,
        inReplyTo: "<m1@example.net>",
        references: "<m1@example.net>",
        fromIdentityId: 2,
        isHtml: true,
      }),
    );
    await waitFor(() => expect(useComposeStore.getState().body).toContain("Shop signature"));
    const body = useComposeStore.getState().body;
    expect(body).not.toContain("Default signature");
    expect(signatures(body)).toBe(1);
    expect(useComposeStore.getState().fromIdentityId).toBe(2);
  });

  it("a reply to a plain-text mail gets that signature as text", async () => {
    renderWithIntl(<ComposeDialog />);
    act(() =>
      useComposeStore.getState().openReply({
        to: "anna@example.net",
        cc: "",
        subject: "Re: Contact form",
        body: "",
        quotedHtml: null,
        quotedText: "> When does my order ship?",
        inReplyTo: "<m2@example.net>",
        references: "<m2@example.net>",
        fromIdentityId: 2,
        isHtml: false,
      }),
    );
    await waitFor(() => expect(useComposeStore.getState().body).toContain("Shop signature"));
    expect(useComposeStore.getState().body).toBe("\n\n-- \nShop signature");
  });

  it("new mail still gets the default identity's signature", async () => {
    renderWithIntl(<ComposeDialog />);
    act(() => useComposeStore.getState().openCompose());
    await waitFor(() => expect(useComposeStore.getState().body).toContain("Default signature"));
    expect(useComposeStore.getState().fromIdentityId).toBe(1);
    expect(signatures(useComposeStore.getState().body)).toBe(1);
  });

  it("a message reopened with its identity set (the outbox) keeps its one signature", async () => {
    renderWithIntl(<ComposeDialog />);
    const body = '<p>Thanks!</p><div class="email-signature" data-signature="true"><p>-- </p><p>Shop signature</p></div>';
    act(() => {
      useComposeStore.getState().openDraft({
        id: "draft-1",
        to: "anna@example.net",
        cc: "",
        bcc: "",
        subject: "Re: Order",
        body,
        inReplyTo: "<m1@example.net>",
        references: "<m1@example.net>",
        attachments: [],
        isHtml: true,
      });
      useComposeStore.getState().setFromIdentityId(2);
    });
    await new Promise((r) => setTimeout(r, 50));
    expect(signatures(useComposeStore.getState().body)).toBe(1);
  });
});

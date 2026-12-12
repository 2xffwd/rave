import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ReactNode } from "react";

const api = vi.hoisted(() => ({
  apiGet: vi.fn(async () => ({ books: [] })),
  apiPost: vi.fn<(path: string, body: unknown) => Promise<unknown>>(async () => ({ created: 1, updated: 0, skipped: 0 })),
  apiPostFormData: vi.fn(async () => ({})),
}));
vi.mock("@/lib/api", () => api);
vi.mock("sonner", () => ({ toast: Object.assign(vi.fn(), { success: vi.fn(), error: vi.fn() }) }));

import { SharedContactsDialog } from "../SharedContactsDialog";
import { sharedContactsOf } from "@/lib/vcardShare";
import { useUiStore } from "@/stores/useUiStore";

function wrapper({ children }: { children: ReactNode }) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return <QueryClientProvider client={client}>{children}</QueryClientProvider>;
}

// vCard 2.1 as Android shares it, then a vCard 3.0 card.
const VCF = [
  "BEGIN:VCARD",
  "VERSION:2.1",
  "N;CHARSET=UTF-8;ENCODING=QUOTED-PRINTABLE:=C3=85ngstr=C3=B6m;=C3=85sa;;;",
  "TEL;CELL:+46700000001",
  "EMAIL;HOME:asa@example.com",
  "EMAIL;WORK:asa@example.org",
  "BDAY:1990-04-01",
  "ADR;HOME:;;Storgatan 1;Ort;;111 11;Sverige",
  "END:VCARD",
  "BEGIN:VCARD",
  "VERSION:3.0",
  "FN:Bo Ek",
  "TEL;TYPE=WORK:+46700000002",
  "END:VCARD",
].join("\r\n");

describe("SharedContactsDialog", () => {
  beforeEach(() => {
    api.apiPost.mockClear();
    api.apiPostFormData.mockClear();
  });

  it("sends exactly the chosen cards as the list shows them, with all they hold", async () => {
    useUiStore.getState().setSharedContacts(sharedContactsOf(VCF));
    render(<SharedContactsDialog />, { wrapper });
    expect(await screen.findByText("Åsa Ångström")).toBeTruthy();
    expect(screen.getByTestId("shared-contacts-merge-note")).toBeTruthy();
    // Only Åsa.
    fireEvent.click(screen.getByLabelText("Bo Ek"));
    fireEvent.click(screen.getByTestId("shared-contacts-save"));
    await waitFor(() => expect(api.apiPost).toHaveBeenCalledTimes(1));
    const [path, body] = api.apiPost.mock.calls[0];
    expect(path).toBe("/contacts/import-cards");
    expect(body).toEqual({
      cards: [
        {
          name: "Åsa Ångström",
          email: "asa@example.com",
          email_kind: { types: ["home"] },
          emails: [{ types: ["work"], value: "asa@example.org" }],
          phones: [{ types: ["cell"], value: "+46700000001" }],
          company: undefined,
          birthday: "1990-04-01",
          addresses: [{ types: ["home"], street: "Storgatan 1", city: "Ort", region: "", postal_code: "111 11", country: "Sverige" }],
        },
      ],
    });
    // The raw file is never uploaded.
    expect(api.apiPostFormData).not.toHaveBeenCalled();
  });
});

import { fireEvent, render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { describe, expect, it } from "vitest";
import { SenderTrustBanner, SenderTrustMark, trustLevel } from "../ReadingPane/SenderTrust";
import type { MessageDetail } from "@/types/message";
import type { SenderTrust } from "@/types/generated/SenderTrust";

function trust(overrides: Partial<SenderTrust>): SenderTrust {
  return {
    checked: false,
    authserv_id: null,
    trusted_by: null,
    via_account: null,
    dkim: [],
    spf: null,
    dmarc: null,
    candidate: null,
    warnings: [],
    ...overrides,
  };
}

function message(sender_trust?: SenderTrust, from_address = "bob@example.org"): MessageDetail {
  return {
    uid: 1,
    folder_id: "x",
    folder_name: "INBOX",
    subject: "Hello",
    from_address,
    from_name: "Bob",
    to_addresses: [],
    cc_addresses: [],
    date: "",
    flags: [],
    has_attachments: false,
    html: null,
    text: "hi",
    raw_headers: "",
    unsubscribe: null,
    attachments: [],
    thread: [],
    email_theme: null,
    pgp_status: null,
    fetched_from: null,
    sender_trust,
  } as MessageDetail;
}

function renderWith(ui: React.ReactNode) {
  return render(<QueryClientProvider client={new QueryClient()}>{ui}</QueryClientProvider>);
}

const pass = trust({
  checked: true,
  authserv_id: "mx.example.com",
  trusted_by: "admin",
  dmarc: { result: "pass", domain: "example.org" },
  dkim: [{ result: "pass", domain: "example.org" }],
  spf: { result: "pass", domain: "example.org" },
});

describe("trustLevel", () => {
  it("ranks warnings, DMARC pass, checked and unchecked", () => {
    expect(trustLevel(pass, "bob@example.org")).toBe("verified");
    expect(trustLevel(trust({}), "bob@example.org")).toBe("unchecked");
    expect(trustLevel(trust({ checked: true, spf: { result: "pass", domain: "example.org" } }), "bob@example.org")).toBe("checked");
    // No DMARC, but the From domain's own DKIM signature passed.
    expect(trustLevel(trust({ checked: true, dkim: [{ result: "pass", domain: "example.org" }] }), "bob@mail.example.org")).toBe("verified");
    expect(trustLevel(trust({ checked: true, dkim: [{ result: "pass", domain: "example.net" }] }), "bob@example.org")).toBe("checked");
    expect(
      trustLevel(trust({ ...pass, warnings: [{ kind: "dmarc_fail", domain: "example.org" }] }), "bob@example.org"),
    ).toBe("warning");
  });
});

describe("SenderTrustMark", () => {
  it("is left out for the user's own mail", () => {
    renderWith(<SenderTrustMark message={message(undefined)} />);
    expect(screen.queryByTestId("sender-trust-mark")).toBeNull();
  });

  it("shows the results and who checked them on click", () => {
    renderWith(<SenderTrustMark message={message(pass)} />);
    const mark = screen.getByRole("button", { name: "Sender verified" });
    fireEvent.click(mark);
    expect(screen.getByText(/Checked by mx\.example\.com/)).toBeTruthy();
    expect(screen.getByText(/trusted by your administrator/)).toBeTruthy();
    expect(screen.getAllByText("Pass").length).toBe(3);
    expect(screen.getByText("Rave only warns; nothing is blocked.")).toBeTruthy();
  });

  it("offers to trust the server when nothing could be checked", () => {
    renderWith(<SenderTrustMark message={message(trust({ candidate: "mx.example.com", authserv_id: "mx.example.com" }))} />);
    fireEvent.click(screen.getByRole("button", { name: "Sender not checked" }));
    expect(screen.getByText(/^Not checked/)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Trust mx.example.com" })).toBeTruthy();
  });
});

describe("SenderTrustBanner", () => {
  it("says what looks wrong and blocks nothing", () => {
    renderWith(
      <SenderTrustBanner
        message={message(
          trust({
            warnings: [
              { kind: "lookalike_domain", domain: "paypa1.com", like: "paypal.com", reason: "homoglyph" },
              { kind: "dmarc_fail", domain: null },
            ],
          }),
          "service@paypa1.com",
        )}
      />,
    );
    expect(screen.getByText("Be careful with this message")).toBeTruthy();
    expect(screen.getByText("paypa1.com looks like paypal.com, but it is another domain.")).toBeTruthy();
    expect(screen.getByText(/the sender's domain does not vouch for it/)).toBeTruthy();
  });

  it("is not there for a normal message", () => {
    renderWith(<SenderTrustBanner message={message(pass)} />);
    expect(screen.queryByTestId("sender-trust-banner")).toBeNull();
  });
});

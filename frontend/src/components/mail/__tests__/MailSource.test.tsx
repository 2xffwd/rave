import { render, screen } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { createElement, type ReactNode } from "react";
import { IntlProvider } from "use-intl";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { FetchAccount } from "@/hooks/useFetchAccounts";
import { useAuthStore } from "@/stores/useAuthStore";
import fi from "@/messages/fi.json";

const { mockApiGet, capabilities } = vi.hoisted(() => ({ mockApiGet: vi.fn(), capabilities: new Set<string>() }));
// Paths without the browser's zone (hooks/__tests__/fetchedTodayTimeZone.test.tsx has it).
vi.mock("@/lib/timeZoneQuery", () => ({ timeZoneQuery: () => "" }));
vi.mock("@/lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api")>()),
  apiGet: mockApiGet,
}));
vi.mock("@/hooks/usePgp", () => ({ useServerCapability: (cap: string) => capabilities.has(cap) }));

import { MailSourceIcon, MailSourceLine } from "../MailSource";
import { setMailSources, useMailSourceSettings } from "@/hooks/useMailSources";

const account = (over: Partial<FetchAccount>): FetchAccount =>
  ({
    id: 1,
    name: "Gmail",
    host: "imap.gmail.com",
    port: 993,
    security: "tls",
    username: "anna@gmail.com",
    auth: "google",
    enabled: true,
    ...over,
  }) as FetchAccount;

const ACCOUNTS = [account({}), account({ id: 2, name: "Work Ü", host: "imap.work.example", username: "anna@work.example", auth: "password" })];

/** What PreferencesLoader mounts once. */
function Settings() {
  useMailSourceSettings();
  return null;
}

/** With the inbox's per-account entries switched off (the default: on). */
function renderIt(node: ReactNode, inboxByAccount = false, accountDots = true) {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false, staleTime: Infinity } } });
  client.setQueryData(["display-preferences"], { inbox_by_account: inboxByAccount, account_dots: accountDots });
  return render(createElement(QueryClientProvider, { client }, createElement(Settings), node));
}

describe("which account an inbox message belongs to, with the inbox not split by account", () => {
  beforeEach(() => {
    setMailSources({ shown: false, accounts: new Map() });
    capabilities.clear();
    capabilities.add("fetch_accounts");
    useAuthStore.setState({ accounts: [{ id: "a1", email: "anna@here.example", imapHost: "", smtpHost: "" }], activeAccountId: "a1" });
    mockApiGet.mockReset();
    mockApiGet.mockImplementation((path: string) =>
      path === "/fetch-accounts" ? Promise.resolve({ accounts: ACCOUNTS, lmtp: true, allow_plain: false, oauth: [] }) : new Promise(() => {}),
    );
  });

  it("in the list: the account's icon, named in its tooltip", async () => {
    renderIt(createElement(MailSourceIcon, { fetchedFrom: "Gmail" }));
    const icon = await screen.findByTestId("mail-source");
    expect(icon.getAttribute("title")).toBe("Mail for Gmail (anna@gmail.com)");
    expect(icon.querySelector('[data-provider="google"]')).not.toBeNull();
  });

  it("finds an account by the name the header carries (non-ASCII as ?)", async () => {
    renderIt(createElement(MailSourceLine, { fetchedFrom: "Work ?" }));
    const line = await screen.findByTestId("mail-source-line");
    expect(line.getAttribute("title")).toBe("Mail for Work Ü (anna@work.example)");
    expect(line.querySelector('[data-provider="generic"]')).not.toBeNull();
    expect(line.textContent).toBe("via Work Ü");
  });

  it("nothing for a name no account has: a removed account, or a header the sender wrote", async () => {
    const { container } = renderIt(
      createElement(
        "div",
        null,
        createElement(MailSourceIcon, { fetchedFrom: "PayPal Security" }),
        createElement(MailSourceLine, { fetchedFrom: "PayPal Security" }),
        createElement(MailSourceIcon, { fetchedFrom: "Gmail" }),
      ),
    );
    // The accounts are loaded (Gmail's icon is there), and still nothing for the other name.
    await screen.findByTestId("mail-source");
    expect(screen.queryByTestId("mail-source-line")).toBeNull();
    expect(screen.getAllByTestId("mail-source")).toHaveLength(1);
    expect(container.textContent).not.toContain("PayPal");
  });

  it("nothing for mail that came directly", () => {
    const { container } = renderIt(
      createElement("div", null, createElement(MailSourceIcon, { fetchedFrom: null }), createElement(MailSourceLine, { fetchedFrom: null })),
    );
    expect(container.textContent).toBe("");
  });

  it("nothing while the inbox shows its accounts (the default): those entries say it there", () => {
    const { container } = renderIt(
      createElement("div", null, createElement(MailSourceIcon, { fetchedFrom: "Gmail" }), createElement(MailSourceLine, { fetchedFrom: "Gmail" })),
      true,
    );
    expect(container.textContent).toBe("");
  });

  it("no request with the entries on and the account colours off", () => {
    renderIt(createElement(MailSourceIcon, { fetchedFrom: "Gmail" }), true, false);
    expect(mockApiGet).not.toHaveBeenCalledWith("/fetch-accounts");
  });

  it("nothing, and no request, when the server has no connected accounts", () => {
    capabilities.clear();
    const { container } = renderIt(createElement(MailSourceIcon, { fetchedFrom: "Gmail" }));
    expect(container.textContent).toBe("");
    expect(mockApiGet).not.toHaveBeenCalledWith("/fetch-accounts");
  });
});

describe("the reading pane's line orders the account as the language does", () => {
  it("Finnish puts kautta after the name", () => {
    setMailSources({ shown: true, accounts: new Map([["Gmail", { label: "Gmail", full: "Gmail (anna@gmail.com)", provider: "google" }]]) });
    render(
      <IntlProvider locale="fi" messages={fi}>
        <MailSourceLine fetchedFrom="Gmail" />
      </IntlProvider>,
    );
    expect(screen.getByTestId("mail-source-line").textContent).toBe("Gmail kautta");
  });
});

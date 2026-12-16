import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { renderWithIntl } from "@/test/intl";
import { WebdavSettings } from "../WebdavSettings";
import { AppTokensSettings } from "../AppTokensSettings";
import { answerConfirm } from "@/test/confirm";

const h = vi.hoisted(() => ({
  create: vi.fn(),
  revoke: vi.fn(),
  tokens: [] as unknown[],
  webdav: true,
}));

vi.mock("@/hooks/useAppTokens", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/hooks/useAppTokens")>()),
  useAppTokens: () => ({ data: h.tokens, isLoading: false, isError: false }),
  useCreateWebdavPassword: () => ({ mutate: h.create, isPending: false }),
  useCreateAppToken: () => ({ mutate: vi.fn(), isPending: false }),
  useRevokeAppToken: () => ({ mutate: h.revoke, isPending: false }),
}));
vi.mock("@/hooks/usePgp", () => ({ useServerCapability: (cap: string) => cap === "files_webdav" && h.webdav }));
vi.mock("@/stores/useAuthStore", () => ({
  useAuthStore: (sel: (s: unknown) => unknown) => sel({ activeAccountId: "a1", accounts: [{ id: "a1", email: "alice@example.com" }] }),
}));

const now = Math.floor(Date.now() / 1000);
const TOKEN = "rave_0a1b2c3d4e5f60718a_c2VjcmV0LXNlY3JldC1zZWNyZXQtc2VjcmV0LXNlY3JldA";

describe("WebdavSettings", () => {
  beforeEach(() => {
    h.create.mockReset();
    h.revoke.mockReset();
    h.webdav = true;
    h.tokens = [
      { id: "aa", name: "Work laptop", scope: "files:webdav", created_at: now - 86400, last_used_at: now - 600 },
      { id: "bb", name: "Badge", scope: "unread:read", created_at: now - 100, last_used_at: null },
    ];
  });

  it("shows the address, the user name and only the app passwords", () => {
    render(<WebdavSettings />);
    expect(screen.getByTestId("webdav-url").textContent).toMatch(/\/dav\/files\/$/);
    expect(screen.getByText("alice@example.com")).toBeDefined();
    const rows = screen.getAllByTestId("webdav-row");
    expect(rows).toHaveLength(1);
    expect(within(rows[0]).getByText("Work laptop")).toBeDefined();
  });

  it("marks an app password that expired for lack of use", () => {
    h.tokens = [
      { id: "aa", name: "Work laptop", scope: "files:webdav", created_at: now - 86400, last_used_at: now - 600, expired: false },
      { id: "cc", name: "Old laptop", scope: "files:webdav", created_at: now - 200 * 86400, last_used_at: now - 100 * 86400, expired: true },
    ];
    render(<WebdavSettings />);
    const rows = screen.getAllByTestId("webdav-row");
    expect(within(rows[0]).queryByTestId("webdav-expired")).toBeNull();
    expect(within(rows[1]).getByTestId("webdav-expired").textContent).toMatch(/Expired/);
    expect(within(rows[1]).getByText(/Last used/)).toBeDefined();
  });

  it("is not there without WebDAV on the server", () => {
    h.webdav = false;
    const { container } = render(<WebdavSettings />);
    expect(container.textContent).toBe("");
  });

  it("leaves app passwords out of the app tokens", () => {
    render(<AppTokensSettings />);
    expect(screen.getAllByTestId("app-token-row")).toHaveLength(1);
    expect(screen.queryByText("Work laptop")).toBeNull();
  });

  it("creates an app password and shows it once", () => {
    render(<WebdavSettings />);
    fireEvent.click(screen.getByRole("button", { name: /Create app password/ }));
    fireEvent.change(screen.getByLabelText("Device name"), { target: { value: " Phone " } });
    fireEvent.click(screen.getByRole("button", { name: "Create" }));
    expect(h.create).toHaveBeenCalledWith("Phone", expect.anything());
    const { onSuccess } = h.create.mock.calls[0][1];
    act(() => onSuccess({ id: "cc", name: "Phone", scope: "files:webdav", created_at: now, last_used_at: null, token: TOKEN, login: "alice@example.com" }));
    const shown = screen.getByTestId("new-webdav-password");
    expect(within(shown).getByText(TOKEN)).toBeDefined();
    fireEvent.click(within(shown).getByRole("button", { name: "Done" }));
    expect(screen.queryByText(TOKEN)).toBeNull();
  });

  it("revokes after confirming", async () => {
    render(<WebdavSettings />);
    fireEvent.click(screen.getByRole("button", { name: "Revoke Work laptop" }));
    await answerConfirm("Revoke");
    expect(h.revoke).toHaveBeenCalledWith("aa", expect.anything());
  });

  it("speaks Swedish", () => {
    renderWithIntl(<WebdavSettings />, { locale: "sv" });
    expect(screen.getByText("Filer på datorn (WebDAV)")).toBeDefined();
    expect(screen.getByRole("button", { name: /Skapa applösenord/ })).toBeDefined();
  });
});

import { render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { MessageHeader } from "@/types/message";
import { MessageListItem } from "../MessageListItem";
import { mailSourceAccounts, setMailSources } from "@/hooks/useMailSources";

vi.mock("@/hooks/useSenderImage", () => ({ useSenderImage: () => undefined }));
vi.mock("@/hooks/useMessages", () => ({
  useUpdateFlags: () => ({ mutate: vi.fn() }),
  usePrefetchMessage: () => vi.fn(),
}));

const message = (fetched_from: string | null) =>
  ({
    uid: 7,
    folder_id: "f",
    folder_name: "INBOX",
    subject: "Hello",
    from_address: "news@shop.example",
    from_name: "Shop",
    to_addresses: "",
    date: "2026-12-01T10:00:00Z",
    flags: "",
    size: 1,
    has_attachments: false,
    snippet: "",
    reaction: null,
    tags: [],
    thread_count: 1,
    unread_count: 0,
    fetched_from,
  }) as unknown as MessageHeader;

function withAccounts(mailboxColour: "orange" | null = "orange") {
  setMailSources({
    shown: false,
    accounts: mailSourceAccounts([{ id: 1, name: "Gmail", username: "anna@gmail.com", auth: "google", host: "imap.gmail.com", colour: "teal" }]),
    dots: { mailbox: { label: "anna@here.example", colour: mailboxColour }, deliverFolders: new Set() },
  });
}

function row(props: Partial<React.ComponentProps<typeof MessageListItem>> = {}) {
  return render(
    <MessageListItem
      message={message("Gmail")}
      isSelected={false}
      density="comfortable"
      onClick={vi.fn()}
      bulkSelectMode={false}
      isBulkSelected={false}
      onBulkToggle={vi.fn()}
      effectiveAnimationMode="off"
      accountDots
      {...props}
    />,
  );
}

afterEach(() => setMailSources({ shown: false, accounts: new Map(), dots: null }));

describe("the account colour dot on a row", () => {
  it("shows the account's colour, named in its tooltip and accessible name, in every layout", () => {
    withAccounts();
    for (const layout of [{ density: "comfortable" as const }, { density: "compact" as const }, { mobile: true }]) {
      const { unmount } = row(layout);
      const dot = screen.getByRole("img", { name: "Mail for Gmail (anna@gmail.com)" });
      expect(dot.getAttribute("title")).toBe("Mail for Gmail (anna@gmail.com)");
      expect(dot.dataset.colour).toBe("teal");
      // In the row's left padding: it takes no width of its own.
      expect(dot.className).toContain("absolute");
      expect(dot.parentElement?.className).toContain("relative");
      unmount();
    }
  });

  it("the mailbox's own mail has the mailbox's colour", () => {
    withAccounts();
    row({ message: message(null) });
    expect(screen.getByTestId("account-dot").dataset.colour).toBe("orange");
    expect(screen.getByTestId("account-dot").getAttribute("aria-label")).toBe("Mail for anna@here.example");
  });

  it("none when the list does not mix accounts, or the account's dot is off", () => {
    withAccounts(null);
    const { unmount } = row({ accountDots: false });
    expect(screen.queryByTestId("account-dot")).toBeNull();
    unmount();
    row({ message: message(null) });
    expect(screen.queryByTestId("account-dot")).toBeNull();
  });
});

import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { prefs, printMessage, forwardAsAttachment, forwardAttachments, unsnoozeNow, apiDownload, exportMbox, myAddresses } = vi.hoisted(() => ({
  prefs: { reading_pane_buttons: undefined as "auto" | "text" | "icons" | undefined },
  printMessage: vi.fn(),
  forwardAsAttachment: vi.fn(),
  forwardAttachments: vi.fn(),
  unsnoozeNow: vi.fn(),
  apiDownload: vi.fn(async () => {}),
  exportMbox: vi.fn(async () => {}),
  myAddresses: new Set(["me@example.com", "me.alias@example.org"]),
}));

const message = {
  uid: 7,
  folder_id: "id/INBOX",
  flags: ["\\Seen"],
  subject: "Quarterly report",
  raw_headers: "Message-ID: <q@example.com>",
  from_address: "boss@example.com",
  to_addresses: [{ address: "me@example.com", name: "Me" }],
  cc_addresses: [{ address: "colleague@example.com", name: "C" }],
  date: "2026-12-01T09:00:00Z",
  text: "hello",
  html: null,
};

vi.mock("@/hooks/useMute", async () => (await import("@/test/muteFollowUpMocks")).muteModule);
vi.mock("@/hooks/useFollowUps", async () => (await import("@/test/muteFollowUpMocks")).followUpModule);
vi.mock("@/hooks/useIdentities", () => ({ useIdentities: () => ({ data: [] }) }));
vi.mock("@/hooks/useDisplayPreferences", () => ({
  useDisplayPreferences: () => ({ data: prefs }),
}));
vi.mock("@/hooks/useMessages", () => ({
  useMessage: () => ({ data: message }),
  useUpdateFlags: () => ({ mutate: vi.fn() }),
  useMoveMessage: () => ({ mutate: vi.fn(), mutateAsync: vi.fn() }),
  useDeleteMessage: () => ({ mutate: vi.fn() }),
}));
vi.mock("@/hooks/useSwipeActions", () => ({
  useSwipeActions: () => ({ folders: { archive: "Archive", spam: "Junk" }, archiveOpen: vi.fn(async () => {}) }),
}));
vi.mock("@/hooks/useCompose", () => ({ useReplyDraft: () => ({ data: null }) }));
vi.mock("@/hooks/useMyAddresses", () => ({ useMyAddresses: () => myAddresses }));
vi.mock("@/hooks/useReplyIdentity", () => ({ useReplyIdentity: () => () => null }));
vi.mock("@/hooks/useSpamReport", () => ({ useReportSpam: () => ({ mutate: vi.fn() }), useReportHam: () => ({ mutate: vi.fn() }) }));
vi.mock("@/hooks/useFilters", () => ({
  useJunkSender: () => ({ mutate: vi.fn() }),
  useFilters: () => ({ data: { rules: [], source: "local", sieve_push: false } }),
  useCreateFilter: () => ({ mutate: vi.fn(), isPending: false }),
  useUpdateFilter: () => ({ mutate: vi.fn(), isPending: false }),
}));
vi.mock("@/hooks/useBulkJobs", () => ({
  useMatchingCount: () => ({ data: undefined, isFetching: false }),
  useStartBulkJob: () => ({ mutate: vi.fn(), isPending: false }),
}));
vi.mock("@/lib/api", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/api")>()),
  apiDownload,
}));
vi.mock("@/hooks/useExportMbox", () => ({ useExportMbox: () => exportMbox }));
// Notes' Save as note: not part of these tests (it reads the server's capabilities).
vi.mock("@/components/notebook/NoteFromMail", () => ({ useNoteFromMail: () => ({ actions: null, dialog: null }) }));
vi.mock("@/components/shared/DemoLocked", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/components/shared/DemoLocked")>()),
  useDemo: () => false,
}));
vi.mock("@/hooks/usePrintMessage", () => ({ usePrintMessage: () => printMessage }));
vi.mock("@/hooks/useForwardAsAttachment", () => ({ useForwardAsAttachment: () => forwardAsAttachment, useForwardAttachments: () => forwardAttachments }));
vi.mock("@/hooks/useSnooze", () => ({
  useSnoozedFolder: () => "Snoozed",
  useSnooze: () => ({ mutateAsync: vi.fn(async () => ({ message_ids: [] })) }),
  useUnsnooze: () => ({ mutate: vi.fn() }),
}));
vi.mock("../SnoozeMenu", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../SnoozeMenu")>()),
  useSnoozeWithUndo: () => vi.fn(),
  useUnsnoozeNow: () => unsnoozeNow,
}));
vi.mock("@/hooks/useFolders", () => ({ useFolders: () => ({ data: { folders: [{ name: "INBOX" }, { name: "Archive" }] } }) }));
vi.mock("@/hooks/useTags", () => ({
  useTags: () => ({ data: { tags: [{ id: "t-1", name: "Work", color: "#0ea5e9" }] } }),
  useMessageTags: () => ({ data: { tags: [] } }),
  useAddTagToMessage: () => ({ mutate: vi.fn() }),
  useRemoveTagFromMessage: () => ({ mutate: vi.fn() }),
}));

import { MessageActionBar, NARROW_ACTION_BAR_PX, TIGHT_ACTION_BAR_PX } from "../MessageActionBar";
import { useUiStore } from "@/stores/useUiStore";
import { useComposeStore } from "@/stores/useComposeStore";
import { runShortcutHandler } from "@/lib/shortcuts/handlers";

/** ResizeObserver stand-in: the test says how wide the bar is. */
let observed: ((width: number) => void) | null = null;
class FakeResizeObserver {
  constructor(private cb: ResizeObserverCallback) {}
  observe() {
    observed = (width) => this.cb([{ contentRect: { width } } as ResizeObserverEntry], this as unknown as ResizeObserver);
  }
  unobserve() {}
  disconnect() {
    observed = null;
  }
}

const PRIMARY = ["Reply", "Reply all", "Forward"];
const OTHERS = ["Move to Trash", "Archive", "Move to...", "Mark as junk", "Star", "Mark as unread", "Tags", "More actions"];

/** Whether a button (by its accessible name) shows text beside its icon. */
function hasText(name: string): boolean {
  const button = screen.getByRole("button", { name });
  return (button.textContent ?? "").trim().length > 0;
}

function setWidth(width: number) {
  act(() => observed?.(width));
}

describe("MessageActionBar buttons", () => {
  beforeEach(() => {
    vi.stubGlobal("ResizeObserver", FakeResizeObserver);
    prefs.reading_pane_buttons = undefined;
    printMessage.mockClear();
    unsnoozeNow.mockClear();
    useUiStore.setState({
      activeFolder: "INBOX",
      selectedMessageUid: 7,
      effectiveAnimationMode: "off",
      snoozeMenuOpen: false,
      tagMenuOpen: false,
      moveMenuOpen: false,
      makeTaskFor: null,
    });
  });
  afterEach(() => vi.unstubAllGlobals());

  it("Automatic (the default): text on Reply, Reply all and Forward only", () => {
    render(<MessageActionBar />);
    setWidth(900);
    for (const name of PRIMARY) expect(hasText(name), name).toBe(true);
    for (const name of OTHERS) expect(hasText(name), name).toBe(false);
  });

  it("Automatic in a narrow reading pane: icons only, also on the reply buttons", () => {
    render(<MessageActionBar />);
    setWidth(NARROW_ACTION_BAR_PX - 1);
    for (const name of [...PRIMARY, ...OTHERS]) expect(hasText(name), name).toBe(false);
    setWidth(NARROW_ACTION_BAR_PX + 100);
    for (const name of PRIMARY) expect(hasText(name), name).toBe(true);
  });

  it("A tight reading pane (beside the list on a foldable): smaller icon buttons, one row", () => {
    render(<MessageActionBar />);
    const bar = screen.getByRole("button", { name: "Reply" }).parentElement!;
    setWidth(TIGHT_ACTION_BAR_PX);
    expect(bar.dataset.tight).toBeUndefined();
    setWidth(TIGHT_ACTION_BAR_PX - 1);
    expect(bar.dataset.tight).toBe("true");
    expect(bar.className).toContain("[&_[data-slot=button][data-size=icon-sm]]:size-7");
    setWidth(NARROW_ACTION_BAR_PX + 100);
    expect(bar.dataset.tight).toBeUndefined();
  });

  it("At 380 px (beside the list on a foldable): one row, Star, Unread and Tags in the More menu", () => {
    render(<MessageActionBar />);
    const bar = screen.getByRole("button", { name: "Reply" }).parentElement!;
    setWidth(900);
    expect(bar.className).toContain("flex-nowrap");
    for (const name of ["Star", "Mark as unread", "Tags"]) expect(screen.getByRole("button", { name })).toBeTruthy();

    setWidth(380);
    expect(bar.className).toContain("flex-nowrap");
    expect(bar.className).not.toContain("flex-wrap ");
    for (const name of ["Star", "Mark as unread", "Tags"]) expect(screen.queryByRole("button", { name })).toBeNull();
    // What stays on the bar: the reply buttons, Trash, Archive, Move, Junk and More, all icons.
    for (const name of [...PRIMARY, "Move to Trash", "Archive", "Move to...", "Mark as junk", "More actions"]) {
      expect(hasText(name), name).toBe(false);
    }
    const more = screen.getByRole("button", { name: "More actions" });
    expect(more.getAttribute("data-size")).toBe("icon-sm");

    fireEvent.click(more);
    const menu = screen.getByRole("menu", { name: "More actions" });
    const items = within(menu).getAllByRole("menuitem").map((i) => i.textContent);
    expect(items.slice(0, 3)).toEqual([expect.stringMatching(/^Star/), expect.stringMatching(/^Mark as unread/), expect.stringMatching(/^Tags/)]);
    expect(items).toContain("Download (.eml)");

    // Tags opens the tag list (its button is gone, the list still opens).
    fireEvent.click(within(menu).getByRole("menuitem", { name: /^Tags/ }));
    expect(useUiStore.getState().tagMenuOpen).toBe(true);
    expect(screen.getByText("Work")).toBeTruthy();

    // Wider again: the buttons are back on the bar.
    setWidth(NARROW_ACTION_BAR_PX + 100);
    for (const name of ["Star", "Mark as unread", "Tags"]) expect(screen.getByRole("button", { name })).toBeTruthy();
  });

  it("Text on all buttons keeps every button on the bar (it may wrap)", () => {
    prefs.reading_pane_buttons = "text";
    render(<MessageActionBar />);
    setWidth(380);
    const bar = screen.getByRole("button", { name: "Reply" }).parentElement!;
    expect(bar.className).toContain("flex-wrap");
    for (const name of ["Star", "Mark as unread", "Tags"]) expect(screen.getByRole("button", { name })).toBeTruthy();
  });

  it("Text on all buttons: every button has its text, whatever the width", () => {
    prefs.reading_pane_buttons = "text";
    render(<MessageActionBar />);
    setWidth(400);
    for (const name of [...PRIMARY, ...OTHERS]) expect(hasText(name), name).toBe(true);
  });

  it("Icons only: no button has text, each has a name", () => {
    prefs.reading_pane_buttons = "icons";
    render(<MessageActionBar />);
    setWidth(1400);
    for (const name of [...PRIMARY, ...OTHERS]) expect(hasText(name), name).toBe(false);
  });

  it("works the same in the animated variant", () => {
    useUiStore.setState({ effectiveAnimationMode: "medium" });
    render(<MessageActionBar />);
    setWidth(900);
    expect(screen.getByTestId("message-action-bar-transition")).toBeTruthy();
    for (const name of PRIMARY) expect(hasText(name), name).toBe(true);
    for (const name of OTHERS) expect(hasText(name), name).toBe(false);
  });

  it("Print, Make task, Snooze and Mute are in the More menu, not on the bar", () => {
    render(<MessageActionBar />);
    for (const name of [/print/i, /make task/i, /^snooze/i, /unsnooze/i]) expect(screen.queryByRole("button", { name })).toBeNull();

    const more = screen.getByRole("button", { name: "More actions" });
    expect(more.getAttribute("aria-haspopup")).toBe("menu");
    expect(more.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(more);
    expect(more.getAttribute("aria-expanded")).toBe("true");
    const menu = screen.getByRole("menu", { name: "More actions" });
    const items = within(menu).getAllByRole("menuitem").map((i) => i.textContent);
    expect(items).toEqual([
      expect.stringMatching(/^Snooze/),
      expect.stringMatching(/^Mute conversation/),
      "Print",
      "Download (.eml)",
      "Export conversation (mbox)",
      expect.stringMatching(/^Make task/),
      "Filter messages like this",
    ]);

    fireEvent.click(within(menu).getByRole("menuitem", { name: "Print" }));
    expect(printMessage).toHaveBeenCalledWith(message);
    expect(screen.queryByRole("menu", { name: "More actions" })).toBeNull();

    fireEvent.click(more);
    fireEvent.click(screen.getByRole("menuitem", { name: /make task/i }));
    expect(useUiStore.getState().makeTaskFor).toEqual({ folder: "INBOX", uid: 7, subject: "Quarterly report" });

    fireEvent.click(more);
    fireEvent.click(screen.getByRole("menuitem", { name: /snooze/i }));
    expect(useUiStore.getState().snoozeMenuOpen).toBe(true);
    expect(screen.getByRole("menu", { name: "Snooze until" })).toBeTruthy();
  });

  it("Forward forwards; its arrow also offers Forward as attachment", () => {
    useComposeStore.getState().reset();
    render(<MessageActionBar />);
    fireEvent.click(screen.getByRole("button", { name: "Forward" }));
    expect(useComposeStore.getState().mode).toBe("forward");
    // A plain forward takes the attachments along.
    expect(forwardAttachments).toHaveBeenCalledWith(message);
    expect(forwardAsAttachment).not.toHaveBeenCalled();

    const arrow = screen.getByRole("button", { name: "More ways to forward" });
    expect(arrow.getAttribute("aria-haspopup")).toBe("menu");
    fireEvent.click(arrow);
    const menu = screen.getByRole("menu", { name: "More ways to forward" });
    expect(within(menu).getAllByRole("menuitem").map((i) => i.textContent)).toEqual(["Forward", "Forward as attachment"]);
    fireEvent.click(within(menu).getByRole("menuitem", { name: "Forward as attachment" }));
    expect(forwardAsAttachment).toHaveBeenCalledWith(message);
    expect(screen.queryByRole("menu", { name: "More ways to forward" })).toBeNull();
  });

  it("Download (.eml) in the More menu saves the message's source", () => {
    apiDownload.mockClear();
    render(<MessageActionBar />);
    fireEvent.click(screen.getByRole("button", { name: "More actions" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Download (.eml)" }));
    // The server names the file (from the subject); the folder id is encoded.
    expect(apiDownload).toHaveBeenCalledWith("/messages/id%2FINBOX/7/raw");
    expect(screen.queryByRole("menu", { name: "More actions" })).toBeNull();
  });

  it("Export conversation (mbox) in the More menu exports the open message's conversation", () => {
    exportMbox.mockClear();
    render(<MessageActionBar />);
    fireEvent.click(screen.getByRole("button", { name: "More actions" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Export conversation (mbox)" }));
    expect(exportMbox).toHaveBeenCalledWith({ kind: "thread", folder: "id/INBOX", uid: 7 });
    expect(screen.queryByRole("menu", { name: "More actions" })).toBeNull();
  });

  it("the More menu has Unsnooze in the Snoozed folder", () => {
    useUiStore.setState({ activeFolder: "Snoozed" });
    render(<MessageActionBar />);
    fireEvent.click(screen.getByRole("button", { name: "More actions" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Unsnooze" }));
    expect(unsnoozeNow).toHaveBeenCalledWith([7]);
  });

  it("the More menu works from the keyboard: arrows move, Escape closes and returns the focus", async () => {
    render(<MessageActionBar />);
    const more = screen.getByRole("button", { name: "More actions" });
    more.focus();
    fireEvent.keyDown(more, { key: "ArrowDown" });
    const menu = screen.getByRole("menu", { name: "More actions" });
    const [snooze, print] = within(menu).getAllByRole("menuitem");
    await vi.waitFor(() => expect(document.activeElement).toBe(snooze));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(document.activeElement).toBe(print);
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(screen.queryByRole("menu", { name: "More actions" })).toBeNull();
    expect(document.activeElement).toBe(more);
  });

  it("the shortcuts still reach what is in the More menu and the other menus", () => {
    render(<MessageActionBar />);
    // The snooze shortcut opens the picker (under the More button).
    act(() => useUiStore.getState().setSnoozeMenuOpen(true));
    expect(screen.getByRole("menu", { name: "Snooze until" })).toBeTruthy();
    act(() => useUiStore.getState().setSnoozeMenuOpen(false));
    // Make task runs the reader's handler.
    act(() => void runShortcutHandler("reader", "makeTask"));
    expect(useUiStore.getState().makeTaskFor?.uid).toBe(7);
    // Tags and Move to open their menus.
    act(() => useUiStore.getState().setTagMenuOpen(true));
    expect(screen.getByText("Work")).toBeTruthy();
    act(() => useUiStore.getState().setMoveMenuOpen(true));
    expect(screen.getByRole("button", { name: "Move to..." }).getAttribute("aria-expanded")).toBe("true");
  });

  it("tooltips name the keyboard shortcut", () => {
    render(<MessageActionBar />);
    // Radix renders the tooltip text on hover/focus; the trigger carries the label as its name.
    const tags = screen.getByRole("button", { name: "Tags" });
    fireEvent.focus(tags);
    expect(screen.getAllByText("Tags (L)").length).toBeGreaterThan(0);
  });

  it("Tags looks like the other buttons (not greyed out)", () => {
    render(<MessageActionBar />);
    const tags = screen.getByRole("button", { name: "Tags" });
    const star = screen.getByRole("button", { name: "Star" });
    expect(tags.className).not.toContain("text-muted-foreground");
    expect(tags.getAttribute("data-variant")).toBe(star.getAttribute("data-variant"));
    expect(tags.getAttribute("data-size")).toBe(star.getAttribute("data-size"));
  });

  it("Filter messages like this opens the filter editor with the sender", () => {
    render(<MessageActionBar />);
    setWidth(900);
    fireEvent.click(screen.getByRole("button", { name: "More actions" }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Filter messages like this" }));
    const dialog = screen.getByRole("dialog", { name: "Create filter" });
    expect(within(dialog).getByRole("radio", { name: "This sender (boss@example.com)" })).toHaveProperty("checked", true);
    expect(within(dialog).getByRole("radio", { name: "Anyone at example.com" })).toHaveProperty("checked", false);
    expect((within(dialog).getByLabelText("Value") as HTMLInputElement).value).toBe("boss@example.com");
  });
});

describe("MessageActionBar reply recipients", () => {
  const original = { ...message };
  beforeEach(() => {
    vi.stubGlobal("ResizeObserver", FakeResizeObserver);
    useUiStore.setState({ activeFolder: "Sent", selectedMessageUid: 7, effectiveAnimationMode: "off" });
    useComposeStore.setState({ isOpen: false, to: "", cc: "" });
  });
  afterEach(() => {
    Object.assign(message, original);
    vi.unstubAllGlobals();
  });

  it("Reply on a message you sent opens compose addressed to its recipient, not to you", async () => {
    Object.assign(message, {
      from_address: "me.alias@example.org",
      to_addresses: [{ address: "anna@example.com", name: "Anna Svensson" }],
      cc_addresses: [],
    });
    render(<MessageActionBar />);
    fireEvent.click(screen.getByRole("button", { name: "Reply" }));
    await waitFor(() => expect(useComposeStore.getState().isOpen).toBe(true));
    expect(useComposeStore.getState().to).toBe("Anna Svensson <anna@example.com>");
    expect(useComposeStore.getState().cc).toBe("");
  });

  it("Reply all on a message you sent keeps its To and Cc, without you", async () => {
    Object.assign(message, {
      from_address: "me@example.com",
      to_addresses: [{ address: "anna@example.com", name: null }, { address: "ME@example.com", name: "Me" }],
      cc_addresses: [{ address: "bo@example.com", name: null }],
    });
    render(<MessageActionBar />);
    fireEvent.click(screen.getByRole("button", { name: "Reply all" }));
    await waitFor(() => expect(useComposeStore.getState().isOpen).toBe(true));
    expect(useComposeStore.getState().to).toBe("anna@example.com");
    expect(useComposeStore.getState().cc).toBe("bo@example.com");
  });

  it("Reply follows the Reply-To header", async () => {
    Object.assign(message, {
      raw_headers: "Message-ID: <q@example.com>\r\nReply-To: Support <help@example.com>",
    });
    render(<MessageActionBar />);
    fireEvent.click(screen.getByRole("button", { name: "Reply" }));
    await waitFor(() => expect(useComposeStore.getState().isOpen).toBe(true));
    expect(useComposeStore.getState().to).toBe("Support <help@example.com>");
  });
});

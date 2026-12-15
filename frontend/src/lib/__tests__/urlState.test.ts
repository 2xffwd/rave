import { describe, expect, it } from "vitest";
import { DEFAULT_VIEW, hashToView, viewToHash } from "../urlState";

describe("urlState", () => {
  it("round-trips mail views, including folder paths and searches", () => {
    const views = [
      { ...DEFAULT_VIEW },
      { ...DEFAULT_VIEW, folder: "Old/Work/Projects", uid: 4711 },
      { ...DEFAULT_VIEW, folder: "K&APY-p", uid: 12, query: "invoice from the bank" },
      { ...DEFAULT_VIEW, tagId: "tag-1", uid: 3 },
    ];
    for (const v of views) {
      expect(hashToView(viewToHash(v))).toEqual(v);
    }
    expect(viewToHash({ ...DEFAULT_VIEW, folder: "Old/Jobb", uid: 5 })).toBe("#/mail/Old%2FJobb/5");
  });

  it("round-trips the chat view and an open room", () => {
    const views = [
      { ...DEFAULT_VIEW, viewMode: "chat" as const },
      { ...DEFAULT_VIEW, viewMode: "chat" as const, chatRoomId: "!abc:chat.example.com" },
    ];
    for (const v of views) {
      expect(hashToView(viewToHash(v))).toEqual(v);
    }
    expect(viewToHash(views[1])).toBe("#/chat/!abc%3Achat.example.com");
  });

  it("round-trips a year of the archive", () => {
    const views = [
      { ...DEFAULT_VIEW, folder: "Archive", year: 2025 },
      { ...DEFAULT_VIEW, folder: "Archive", year: 2025, uid: 7, query: "invoice" },
    ];
    for (const v of views) {
      expect(hashToView(viewToHash(v))).toEqual(v);
    }
    expect(viewToHash(views[0])).toBe("#/mail/Archive?year=2025");
    expect(viewToHash(views[1])).toBe("#/mail/Archive/7?year=2025&q=invoice");
    // Not a year: the whole folder.
    expect(hashToView("#/mail/Archive?year=abc")?.year).toBeNull();
    expect(hashToView("#/mail/Archive?year=20255")?.year).toBeNull();
    // A tag view has no year.
    expect(hashToView("#/tag/t1?year=2025")?.year).toBeNull();
  });

  it("round-trips an account's inbox and the quick filters", () => {
    const views = [
      { ...DEFAULT_VIEW, source: "3" },
      { ...DEFAULT_VIEW, source: "direct", filters: ["unread" as const], uid: 9 },
      { ...DEFAULT_VIEW, folder: "Archive", year: 2025, filters: ["flagged" as const, "attachments" as const] },
    ];
    for (const v of views) {
      expect(hashToView(viewToHash(v))).toEqual(v);
    }
    expect(viewToHash(views[0])).toBe("#/mail/INBOX?source=3");
    expect(viewToHash(views[1])).toBe("#/mail/INBOX/9?source=direct&filter=unread");
    expect(viewToHash(views[2])).toBe("#/mail/Archive?year=2025&filter=flagged,attachments");
    // Unknown filters are left out and the order is the chips' own.
    expect(hashToView("#/mail/INBOX?filter=attachments,bogus,unread")?.filters).toEqual(["unread", "attachments"]);
    // Not an account: the whole inbox.
    expect(hashToView("#/mail/INBOX?source=x1")?.source).toBeNull();
    expect(hashToView("#/mail/INBOX?source=0")?.source).toBeNull();
    // A tag view has neither.
    expect(hashToView("#/tag/t1?source=3&filter=unread")).toMatchObject({ source: null, filters: [] });
  });

  it("round-trips the other views", () => {
    expect(hashToView(viewToHash({ ...DEFAULT_VIEW, viewMode: "settings", settingsTab: "filters" }))?.settingsTab).toBe("filters");
    expect(hashToView("#/contacts")?.viewMode).toBe("contacts");
    expect(hashToView("#/contacts")?.contactId).toBeNull();
    expect(hashToView("#/contacts/a%2Fb")).toMatchObject({ viewMode: "contacts", contactId: "a/b" });
    expect(viewToHash({ ...DEFAULT_VIEW, viewMode: "contacts", contactId: "a/b" })).toBe("#/contacts/a%2Fb");
    // Display was split up; its links open Appearance. Unmoved tabs stay.
    expect(hashToView("#/settings/display")?.settingsTab).toBe("appearance");
    expect(hashToView("#/settings/security")?.settingsTab).toBe("security");
    // Old links to the tabs that moved under Accounts.
    expect(hashToView("#/settings/identities")?.settingsTab).toBe("accounts");
    expect(hashToView("#/settings/otherAccounts")?.settingsTab).toBe("accounts");
    expect(hashToView("#/settings/mailbox")?.settingsTab).toBe("accounts");
    expect(hashToView("#/settings/connected")?.settingsTab).toBe("accounts");
    expect(hashToView("#/settings/calendars")?.settingsTab).toBe("calendars");
    expect(hashToView("#/settings/account")?.settingsTab).toBe("signin");
    expect(hashToView("#/settings")?.settingsTab).toBeNull();
    expect(hashToView("#/calendar")?.viewMode).toBe("calendar");
  });

  it("ignores hashes that are not views", () => {
    expect(hashToView("")).toBeNull();
    expect(hashToView("#section-2")).toBeNull();
    expect(hashToView("#/mail")).toBeNull();
    expect(hashToView("#/mail/%E0%A4%A")).toBeNull();
    expect(hashToView("#/unknown/x")).toBeNull();
  });

  it("drops a non-numeric uid", () => {
    expect(hashToView("#/mail/INBOX/abc")?.uid).toBeNull();
  });
  it("round-trips the Tasks view, its list and task", () => {
    expect(viewToHash({ ...DEFAULT_VIEW, viewMode: "tasks" })).toBe("#/tasks");
    expect(viewToHash({ ...DEFAULT_VIEW, viewMode: "tasks", taskListId: 3 })).toBe("#/tasks/3");
    const h = viewToHash({ ...DEFAULT_VIEW, viewMode: "tasks", taskListId: 3, taskId: "a b/c" });
    expect(h).toBe("#/tasks/3/a%20b%2Fc");
    expect(hashToView(h)).toEqual({ ...DEFAULT_VIEW, viewMode: "tasks", taskListId: 3, taskId: "a b/c" });
    expect(hashToView("#/tasks")).toEqual({ ...DEFAULT_VIEW, viewMode: "tasks" });
    // Not a list id: the Tasks view with its default list.
    expect(hashToView("#/tasks/x/y")).toEqual({ ...DEFAULT_VIEW, viewMode: "tasks" });
  });
  it("round-trips the Files view and its places", () => {
    for (const place of [null, "12", "recent", "trash", "mail", "chat", "search:type:pdf tag:\"to do\" budget"]) {
      const v = { ...DEFAULT_VIEW, viewMode: "files" as const, filesPlace: place };
      expect(hashToView(viewToHash(v))).toEqual(v);
    }
    expect(viewToHash({ ...DEFAULT_VIEW, viewMode: "files", filesPlace: "12" })).toBe("#/files/12");
    expect(viewToHash({ ...DEFAULT_VIEW, viewMode: "files", filesPlace: "search:a b" })).toBe("#/files/search?q=a%20b");
    // Anything else: the top of My files.
    expect(hashToView("#/files/x")).toEqual({ ...DEFAULT_VIEW, viewMode: "files" });
  });
});

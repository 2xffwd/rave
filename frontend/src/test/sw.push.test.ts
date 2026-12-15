// @vitest-environment node
/**
 * The service worker's push handler (public/sw.js), run as the worker would
 * be: its script evaluated against a fake `self`.
 */
import { readFileSync } from "node:fs";
import path from "node:path";
import { beforeEach, describe, expect, it, vi } from "vitest";

const SCOPE = "https://mail.example.com/rave/";
const source = readFileSync(path.resolve(__dirname, "../../public/sw.js"), "utf8");

type PushEvent = { data: { json: () => unknown } | null; waitUntil: (p: Promise<unknown>) => void };
let onPush: (e: PushEvent) => void;
let showNotification: ReturnType<typeof vi.fn>;
/** What is showing, by tag: what the fake `getNotifications` answers. */
let shown: Record<string, { data: unknown }[]>;
/** The URLs the worker fetched. */
let fetched: string[];

beforeEach(() => {
  const listeners: Record<string, (e: unknown) => void> = {};
  shown = {};
  showNotification = vi.fn(async (_title: string, opts: { tag: string; data: unknown }) => {
    shown[opts.tag] = [{ data: opts.data }];
  });
  const getNotifications = async ({ tag }: { tag: string }) => shown[tag] ?? [];
  const self = {
    registration: { scope: SCOPE, showNotification, getNotifications },
    location: new URL(SCOPE),
    crypto: globalThis.crypto,
    navigator: {},
    clients: { matchAll: async () => [] },
    addEventListener: (type: string, fn: (e: unknown) => void) => (listeners[type] = fn),
    skipWaiting: () => {},
  };
  fetched = [];
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) => {
      fetched.push(url);
      return { ok: !url.includes("missing") };
    }),
  );
  new Function("self", "caches", source)(self, {});
  onPush = listeners.push as typeof onPush;
});

async function push(data: Record<string, unknown>) {
  let done: Promise<unknown> | undefined;
  onPush({ data: { json: () => data }, waitUntil: (p) => (done = p) });
  await done;
}

describe("the service worker's push handler", () => {
  it("shows mail silently when the server says so", async () => {
    await push({ title: "Ann – Hi", body: "Inbox", tag: "rav-INBOX", hash: "#/mail/INBOX/3", silent: true });
    expect(showNotification).toHaveBeenCalledWith("Ann – Hi", expect.objectContaining({ silent: true, tag: "rav-INBOX" }));
  });

  it("is not silent without the flag", async () => {
    await push({ title: "Ann – Hi", body: "Inbox", tag: "rav-INBOX", hash: "#/mail/INBOX/3" });
    expect(showNotification).toHaveBeenCalledWith("Ann – Hi", expect.objectContaining({ silent: false }));
  });

  it("says how many new mails came while the folder's notification shows, not the unread count", async () => {
    await push({ title: "Ann – Hi", body: "Inbox", tag: "rav-INBOX", hash: "#/mail/INBOX/3", count: 1, unread: 347 });
    expect(showNotification).toHaveBeenLastCalledWith("Ann – Hi", expect.objectContaining({ body: "Inbox" }));
    await push({ title: "2 new emails in Inbox", body: "Bo – Lunch", tag: "rav-INBOX", hash: "#/mail/INBOX", count: 2, unread: 349 });
    expect(showNotification).toHaveBeenLastCalledWith(
      "3 new emails",
      expect.objectContaining({ body: "Bo – Lunch", data: expect.objectContaining({ newCount: 3 }) }),
    );
    await push({ title: "Cy – Re", body: "Inbox", tag: "rav-INBOX", hash: "#/mail/INBOX/9", count: 1, unread: 350 });
    expect(showNotification).toHaveBeenLastCalledWith("4 new emails", expect.objectContaining({ body: "Cy – Re" }));
  });

  it("counts afresh once the notification is gone, and per folder", async () => {
    await push({ title: "Ann – Hi", body: "Inbox", tag: "rav-INBOX", count: 1 });
    shown = {};
    await push({ title: "Bo – Lunch", body: "Inbox", tag: "rav-INBOX", count: 1 });
    expect(showNotification).toHaveBeenLastCalledWith("Bo – Lunch", expect.anything());
    await push({ title: "Cy – Re", body: "Work", tag: "rav-Work", count: 1 });
    expect(showNotification).toHaveBeenLastCalledWith("Cy – Re", expect.anything());
  });

  it("does not stack chat or reminders", async () => {
    await push({ title: "Bo in Family", body: "Hej", tag: "rav-chat-!r", kind: "chat" });
    await push({ title: "Bo in Family", body: "Igen", tag: "rav-chat-!r", kind: "chat" });
    expect(showNotification).toHaveBeenLastCalledWith("Bo in Family", expect.objectContaining({ body: "Igen" }));
  });

  it("shows the sender's picture and a chat picture's thumbnail from their signed paths", async () => {
    const avatar = "/api/push/img/AqZ3-9xYk_0aBcDeFgHiJkLmNoPqRsTuVwXyZ";
    const image = "/api/push/img/ArT4-8wXj_1bCdEfGhIjKlMnOpQrStUvWxYz0";
    await push({ title: "Anna in Family", body: "Look", tag: "rav-chat-!r", kind: "chat", avatar, image });
    expect(showNotification).toHaveBeenLastCalledWith(
      "Anna in Family",
      expect.objectContaining({ icon: "/rave" + avatar, image: "/rave" + image }),
    );
    // The avatar is checked first, without cookies.
    expect(fetched).toEqual(["/rave" + avatar]);
  });

  it("falls back to the app icon when the sender's picture does not load", async () => {
    await push({ title: "Anna in Family", body: "Look", tag: "rav-chat-!r", kind: "chat", avatar: "/api/push/img/missing" });
    expect(showNotification.mock.lastCall?.[1].icon).toBe("/rave/icon-192.png");
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new Error("offline"))));
    await push({ title: "Anna in Family", body: "Look", tag: "rav-chat-!r", kind: "chat", avatar: "/api/push/img/abc" });
    expect(showNotification.mock.lastCall?.[1].icon).toBe("/rave/icon-192.png");
  });

  it("keeps the app icon and no image without pictures, or for paths that are not push pictures", async () => {
    await push({ title: "Ann – Hi", body: "Inbox", tag: "rav-INBOX" });
    let opts = showNotification.mock.lastCall?.[1];
    expect(opts.icon).toBe("/rave/icon-192.png");
    expect(opts.image).toBeUndefined();
    await push({ title: "x", body: "y", tag: "rav-chat-!r", kind: "chat", avatar: "https://evil.example/a.png", image: "/api/messages/1" });
    opts = showNotification.mock.lastCall?.[1];
    expect(opts.icon).toBe("/rave/icon-192.png");
    expect(opts.image).toBeUndefined();
    await push({ title: "x", body: "y", tag: "rav-chat-!r", kind: "chat", avatar: "/api/push/img/../../files/1" });
    expect(showNotification.mock.lastCall?.[1].icon).toBe("/rave/icon-192.png");
    expect(fetched).toEqual([]);
  });
});

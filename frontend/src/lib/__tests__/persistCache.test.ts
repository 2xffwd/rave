import { describe, expect, it } from "vitest";
import { QueryClient } from "@tanstack/react-query";
import { snapshot } from "../persistCache";

describe("persistCache snapshot", () => {
  it("keeps folders, the first list page and the 40 newest messages, not searches", () => {
    const qc = new QueryClient();
    qc.setQueryData(["folders"], { folders: [] });
    qc.setQueryData(["messages", "INBOX"], { pages: [{ p: 1 }, { p: 2 }, { p: 3 }], pageParams: [0, 1, 2] });
    for (let i = 0; i < 50; i++) qc.setQueryData(["message", "INBOX", i], { uid: i, html: "x" }, { updatedAt: 1000 + i });
    qc.setQueryData(["message", "INBOX", 999], { uid: 999, html: "y".repeat(400_000) }, { updatedAt: 5000 });
    qc.setQueryData(["search", "foo"], { results: [] });

    const state = snapshot(qc);
    const keys = state.queries.map((q) => JSON.stringify(q.queryKey));
    expect(keys).toContain('["folders"]');
    expect(keys.some((k) => k.startsWith('["search"'))).toBe(false);

    const list = state.queries.find((q) => q.queryKey[0] === "messages")!;
    expect((list.state.data as { pages: unknown[] }).pages).toHaveLength(1);

    const messages = state.queries.filter((q) => q.queryKey[0] === "message");
    expect(messages).toHaveLength(40);
    expect(messages.some((q) => q.queryKey[2] === 999)).toBe(false); // too large
    expect(messages.some((q) => q.queryKey[2] === 49)).toBe(true); // newest kept
    expect(messages.some((q) => q.queryKey[2] === 0)).toBe(false); // oldest dropped
  });

  it("keeps the chat list and chat state, not the chats' messages", () => {
    const qc = new QueryClient();
    qc.setQueryData(["chat", "rooms"], { rooms: [{ id: "!a:example.com", last: { body: "hi" } }], invites: [] });
    qc.setQueryData(["chat", "state"], { mode: "external" });
    qc.setQueryData(["chat", "timeline", "!a:example.com", 50], { messages: [], utd: 0, prev_available: false });
    qc.setQueryData(["chat", "members", "!a:example.com"], { members: [] });
    const keys = snapshot(qc).queries.map((q) => JSON.stringify(q.queryKey));
    expect(keys).toEqual(expect.arrayContaining(['["chat","rooms"]', '["chat","state"]']));
    expect(keys.filter((k) => k.startsWith('["chat"'))).toHaveLength(2);
  });
});

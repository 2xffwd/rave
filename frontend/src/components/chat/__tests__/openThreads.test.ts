import { beforeEach, describe, expect, it } from "vitest";
import { openThreadOf, rememberOpenThread } from "../RoomView";

describe("the open thread per chat", () => {
  beforeEach(() => localStorage.clear());

  it("comes back for the chat it was open in, and only there", () => {
    rememberOpenThread("!a:hs", "$root1");
    rememberOpenThread("!b:hs", "$root2");
    expect(openThreadOf("!a:hs")).toBe("$root1");
    expect(openThreadOf("!b:hs")).toBe("$root2");
    expect(openThreadOf("!c:hs")).toBeNull();
  });

  it("is forgotten when the thread is closed", () => {
    rememberOpenThread("!a:hs", "$root1");
    rememberOpenThread("!a:hs", null);
    expect(openThreadOf("!a:hs")).toBeNull();
  });

  it("keeps the 50 chats used last", () => {
    for (let i = 0; i < 60; i++) rememberOpenThread(`!r${i}:hs`, `$t${i}`);
    expect(openThreadOf("!r0:hs")).toBeNull();
    expect(openThreadOf("!r59:hs")).toBe("$t59");
    expect(Object.keys(JSON.parse(localStorage.getItem("rave.chat.openThreads") ?? "{}"))).toHaveLength(50);
  });

  it("survives broken storage", () => {
    localStorage.setItem("rave.chat.openThreads", "not json");
    expect(openThreadOf("!a:hs")).toBeNull();
    rememberOpenThread("!a:hs", "$root1");
    expect(openThreadOf("!a:hs")).toBe("$root1");
  });
});

import { act, renderHook } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { createElement, type ReactNode } from "react";

import { useWebSocket } from "../useWebSocket";
import { signalResume } from "@/lib/mailResume";
import { useAuthStore } from "@/stores/useAuthStore";

class FakeWebSocket {
  static instances: FakeWebSocket[] = [];
  onopen: (() => void) | null = null;
  onclose: (() => void) | null = null;
  onmessage: ((event: { data: string }) => void) | null = null;
  onerror: (() => void) | null = null;

  constructor(public url: string) {
    FakeWebSocket.instances.push(this);
  }

  open() {
    this.onopen?.();
  }

  drop() {
    this.onclose?.();
  }

  close() {
    this.onclose?.();
  }
}

function latestSocket() {
  return FakeWebSocket.instances[FakeWebSocket.instances.length - 1];
}

function setVisibility(state: DocumentVisibilityState) {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
  document.dispatchEvent(new Event("visibilitychange"));
}

function setup(queryClient = new QueryClient()) {
  const invalidate = vi.spyOn(queryClient, "invalidateQueries");
  const wrapper = ({ children }: { children: ReactNode }) =>
    createElement(QueryClientProvider, { client: queryClient }, children);
  const hook = renderHook(() => useWebSocket(), { wrapper });
  const invalidatedKeys = () => invalidate.mock.calls.map(([filters]) => filters?.queryKey);
  return { ...hook, invalidate, invalidatedKeys };
}

describe("useWebSocket recovery", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    FakeWebSocket.instances = [];
    vi.stubGlobal("WebSocket", FakeWebSocket);
    Object.defineProperty(navigator, "onLine", { configurable: true, get: () => true });
    setVisibility("visible");
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it("does not refetch on the first connect", () => {
    const { invalidate } = setup();
    act(() => latestSocket().open());
    expect(invalidate).not.toHaveBeenCalled();
  });

  it("refetches mail after reconnecting from a dropped connection", () => {
    const { invalidatedKeys } = setup();
    act(() => latestSocket().open());
    act(() => latestSocket().drop());
    expect(invalidatedKeys()).toEqual([]);

    act(() => vi.advanceTimersByTime(1000));
    expect(FakeWebSocket.instances).toHaveLength(2);
    act(() => latestSocket().open());

    expect(invalidatedKeys()).toEqual([["messages"], ["folders"], ["outbox"], ["chat", "rooms"], ["chat", "timeline"]]);
  });

  it("reconnects immediately when coming back online instead of waiting out the backoff", () => {
    setup();
    act(() => latestSocket().open());
    // Build up backoff: 1s, then 2s pending.
    act(() => latestSocket().drop());
    act(() => vi.advanceTimersByTime(1000));
    act(() => latestSocket().drop());
    expect(FakeWebSocket.instances).toHaveLength(2);

    act(() => window.dispatchEvent(new Event("online")));
    expect(FakeWebSocket.instances).toHaveLength(3);

    // The cancelled backoff timer must not open a second socket.
    act(() => vi.advanceTimersByTime(5000));
    expect(FakeWebSocket.instances).toHaveLength(3);
  });

  it("does not open a second socket while one is still connecting after a short absence", () => {
    setup();
    act(() => setVisibility("hidden"));
    act(() => vi.advanceTimersByTime(5_000));
    act(() => setVisibility("visible"));
    expect(FakeWebSocket.instances).toHaveLength(1);
  });

  it("after a long time in the background replaces the socket (it may be dead) and refetches once the new one is open", () => {
    const { invalidatedKeys } = setup();
    act(() => latestSocket().open());
    const old = latestSocket();
    const closeOld = vi.spyOn(old, "close");

    act(() => setVisibility("hidden"));
    act(() => vi.advanceTimersByTime(60_000));
    act(() => setVisibility("visible"));

    expect(closeOld).toHaveBeenCalled();
    expect(FakeWebSocket.instances).toHaveLength(2);
    expect(invalidatedKeys()).toEqual([]);

    act(() => latestSocket().open());
    expect(invalidatedKeys()).toEqual([["messages"], ["folders"], ["outbox"], ["chat", "rooms"], ["chat", "timeline"]]);

    // The fallback refetch is not needed any more; the old socket's close is ignored.
    act(() => vi.advanceTimersByTime(10_000));
    act(() => old.drop());
    expect(invalidatedKeys()).toHaveLength(5);
    expect(FakeWebSocket.instances).toHaveLength(2);
  });

  it("refetches over HTTP when the new socket does not open in a few seconds", () => {
    const { invalidatedKeys } = setup();
    act(() => latestSocket().open());
    act(() => setVisibility("hidden"));
    act(() => vi.advanceTimersByTime(60_000));
    act(() => setVisibility("visible"));

    act(() => vi.advanceTimersByTime(3_000));
    expect(invalidatedKeys()).toEqual([]);
    act(() => vi.advanceTimersByTime(1_500));
    expect(invalidatedKeys()).toEqual([["messages"], ["folders"], ["outbox"], ["chat", "rooms"], ["chat", "timeline"]]);
  });

  it("counts resume signals close together once (visible, online, app resume)", () => {
    setup();
    act(() => latestSocket().open());
    act(() => setVisibility("hidden"));
    act(() => vi.advanceTimersByTime(60_000));
    act(() => {
      setVisibility("visible");
      window.dispatchEvent(new Event("online"));
      signalResume();
    });
    expect(FakeWebSocket.instances).toHaveLength(2);

    act(() => vi.advanceTimersByTime(2_500));
    act(() => signalResume());
    expect(FakeWebSocket.instances).toHaveLength(3);
  });

  it("resumes on the app's resume signal", () => {
    const { invalidatedKeys } = setup();
    act(() => latestSocket().open());
    act(() => signalResume());
    expect(FakeWebSocket.instances).toHaveLength(2);
    act(() => latestSocket().open());
    expect(invalidatedKeys()).toEqual([["messages"], ["folders"], ["outbox"], ["chat", "rooms"], ["chat", "timeline"]]);
  });

  it("resumes when the page comes back from the back/forward cache, not on a normal load", () => {
    setup();
    act(() => latestSocket().open());
    act(() => window.dispatchEvent(Object.assign(new Event("pageshow"), { persisted: false })));
    expect(FakeWebSocket.instances).toHaveLength(1);
    act(() => window.dispatchEvent(Object.assign(new Event("pageshow"), { persisted: true })));
    expect(FakeWebSocket.instances).toHaveLength(2);
  });

  it("resumes when timers ran far behind (the device slept) while visible", () => {
    setup();
    act(() => latestSocket().open());
    // Timers frozen: the clock jumps without the interval running.
    act(() => vi.setSystemTime(Date.now() + 5 * 60_000));
    act(() => vi.advanceTimersByTime(10_000));
    expect(FakeWebSocket.instances).toHaveLength(2);

    // Regular ticks afterwards do nothing.
    act(() => latestSocket().open());
    act(() => vi.advanceTimersByTime(60_000));
    expect(FakeWebSocket.instances).toHaveLength(2);
  });

  it("does not reconnect while offline; coming online does", () => {
    setup();
    act(() => latestSocket().open());
    Object.defineProperty(navigator, "onLine", { configurable: true, get: () => false });
    act(() => signalResume());
    expect(FakeWebSocket.instances).toHaveLength(1);
    Object.defineProperty(navigator, "onLine", { configurable: true, get: () => true });
    act(() => vi.advanceTimersByTime(2_500));
    act(() => window.dispatchEvent(new Event("online")));
    expect(FakeWebSocket.instances).toHaveLength(2);
  });

  it("does not refetch after a short tab switch", () => {
    const { invalidate } = setup();
    act(() => latestSocket().open());

    act(() => setVisibility("hidden"));
    act(() => vi.advanceTimersByTime(5_000));
    act(() => setVisibility("visible"));

    expect(invalidate).not.toHaveBeenCalled();
  });

  it("stops listening for resume events after unmount", () => {
    const { unmount } = setup();
    unmount();
    act(() => window.dispatchEvent(new Event("online")));
    expect(FakeWebSocket.instances).toHaveLength(1);
  });
});

describe("useWebSocket: live updates that never work", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    FakeWebSocket.instances = [];
    vi.stubGlobal("WebSocket", FakeWebSocket);
    Object.defineProperty(navigator, "onLine", { configurable: true, get: () => true });
    setVisibility("visible");
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  /** Let the current attempt fail and the backoff (1, 2, 4 s) run out, well inside the open timeout. */
  function failAttempt() {
    act(() => latestSocket().drop());
    act(() => vi.advanceTimersByTime(4_000));
  }

  it("are reported after three failed attempts that never opened", () => {
    const { result } = setup();
    failAttempt();
    failAttempt();
    expect(result.current.liveUpdatesFailing).toBe(false);
    failAttempt();
    expect(result.current.liveUpdatesFailing).toBe(true);
    // Fixed (the proxy passes WebSockets now): cleared.
    act(() => latestSocket().open());
    expect(result.current.liveUpdatesFailing).toBe(false);
  });

  it("are reported when an attempt hangs without opening", () => {
    const { result } = setup();
    act(() => vi.advanceTimersByTime(14_000));
    expect(result.current.liveUpdatesFailing).toBe(false);
    act(() => vi.advanceTimersByTime(1_000));
    expect(result.current.liveUpdatesFailing).toBe(true);
  });

  it("are not reported for drops after the socket once worked (sleep, restarts)", () => {
    const { result } = setup();
    act(() => latestSocket().open());
    for (let i = 0; i < 5; i++) failAttempt();
    act(() => vi.advanceTimersByTime(60_000));
    expect(result.current.liveUpdatesFailing).toBe(false);
  });

  it("are not reported for failures while offline or hidden", () => {
    const { result } = setup();
    Object.defineProperty(navigator, "onLine", { configurable: true, get: () => false });
    failAttempt();
    failAttempt();
    failAttempt();
    Object.defineProperty(navigator, "onLine", { configurable: true, get: () => true });
    Object.defineProperty(document, "visibilityState", { configurable: true, get: () => "hidden" });
    act(() => latestSocket().drop());
    expect(result.current.liveUpdatesFailing).toBe(false);
  });
});

describe("useWebSocket: a message sent from the outbox", () => {
  const ACCOUNT = { id: "acc-1", email: "alice@example.com", imapHost: "imap", smtpHost: "smtp" };

  beforeEach(() => {
    vi.useFakeTimers();
    FakeWebSocket.instances = [];
    vi.stubGlobal("WebSocket", FakeWebSocket);
    useAuthStore.setState({ accounts: [ACCOUNT], activeAccountId: ACCOUNT.id });
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  function outboxState(state: string) {
    const event = { type: "OutboxStateChanged", data: { id: "out-1", state } };
    act(() => latestSocket().onmessage?.({ data: JSON.stringify({ accountId: ACCOUNT.id, event }) }));
    act(() => vi.advanceTimersByTime(300));
  }

  /** A folder list whose sent folder is "Sent Items" (marked \Sent). */
  function withFolders() {
    const queryClient = new QueryClient();
    const folder = (name: string, attributes: string[]) => ({ name, attributes, recent_messages: [] });
    queryClient.setQueryData(["folders"], { folders: [folder("INBOX", []), folder("Sent Items", ["\\Sent"])] });
    return setup(queryClient);
  }

  it("refreshes the sent folder's list and the folder counts once it went out", () => {
    const { invalidatedKeys } = withFolders();
    act(() => latestSocket().open());
    outboxState("sent");
    expect(invalidatedKeys()).toEqual([["outbox"], ["messages", "Sent Items"], ["folders"]]);
  });

  it("leaves Sent alone while the message waits or is being sent", () => {
    const { invalidatedKeys } = withFolders();
    act(() => latestSocket().open());
    for (const state of ["scheduled", "sending", "failed", "cancelled"]) outboxState(state);
    expect(invalidatedKeys()).toEqual([["outbox"], ["outbox"], ["outbox"], ["outbox"]]);
  });

  it("refreshes \"Sent\" when no folder is marked as the sent one, as the server files it there", () => {
    const { invalidatedKeys } = setup();
    act(() => latestSocket().open());
    outboxState("sent");
    expect(invalidatedKeys()).toContainEqual(["messages", "Sent"]);
  });
});

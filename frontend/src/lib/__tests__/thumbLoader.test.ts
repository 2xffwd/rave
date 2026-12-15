import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ThumbLoader, retryAfterMs } from "../thumbLoader";

const png = () => new Response(new Uint8Array([1, 2, 3]), { status: 200, headers: { "content-type": "image/png" } });
const busy = (retryAfter?: string, status = 429) => new Response("busy", { status, headers: retryAfter ? { "retry-after": retryAfter } : {} });

/** A fetch whose answers the test gives, one request at a time. */
function controlledFetch() {
  const pending: { url: string; signal?: AbortSignal | null; answer: (r: Response) => void }[] = [];
  const fn = vi.fn(
    (input: RequestInfo | URL, init?: RequestInit) =>
      new Promise<Response>((resolve, reject) => {
        const url = String(input);
        init?.signal?.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")));
        pending.push({ url, signal: init?.signal, answer: resolve });
      }),
  );
  /** Answer the oldest open request for `url`. */
  const answer = async (url: string, r: Response) => {
    const i = pending.findIndex((p) => p.url === url);
    expect(i, `an open request for ${url}`).toBeGreaterThanOrEqual(0);
    pending.splice(i, 1)[0].answer(r);
    await vi.advanceTimersByTimeAsync(0);
  };
  return { fn, pending, answer, urls: () => fn.mock.calls.map(([u]) => String(u)) };
}

describe("ThumbLoader", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => vi.useRealTimers());

  it("fetches at most `concurrency` at a time, in the order asked", async () => {
    const f = controlledFetch();
    const loader = new ThumbLoader({ concurrency: 3, fetch: f.fn as typeof fetch });
    const results = Array.from({ length: 8 }, (_, i) => loader.load(`/t/${i}`));
    await vi.advanceTimersByTimeAsync(0);
    expect(f.urls()).toEqual(["/t/0", "/t/1", "/t/2"]);
    expect(loader.running).toBe(3);
    expect(loader.waiting).toBe(5);
    await f.answer("/t/1", png());
    expect(f.urls()).toEqual(["/t/0", "/t/1", "/t/2", "/t/3"]);
    while (f.pending.length) await f.answer(f.pending[0].url, png());
    const blobs = await Promise.all(results);
    expect(blobs.every((b) => b instanceof Blob)).toBe(true);
    expect(f.fn).toHaveBeenCalledTimes(8);
    expect(loader.running).toBe(0);
  });

  it("asks a 429 again after its Retry-After, holding the whole queue back meanwhile", async () => {
    const f = controlledFetch();
    const loader = new ThumbLoader({ concurrency: 1, fetch: f.fn as typeof fetch });
    const a = loader.load("/a");
    const b = loader.load("/b");
    await vi.advanceTimersByTimeAsync(0);
    await f.answer("/a", busy("2"));
    // Neither /a again nor /b before the 2 s are up.
    await vi.advanceTimersByTimeAsync(1999);
    expect(f.urls()).toEqual(["/a"]);
    await vi.advanceTimersByTimeAsync(1);
    // /a first again: the order stays.
    expect(f.urls()).toEqual(["/a", "/a"]);
    await f.answer("/a", png());
    expect(await a).toBeInstanceOf(Blob);
    await f.answer("/b", png());
    expect(await b).toBeInstanceOf(Blob);
  });

  it("backs off 1, 2, 4 s without a Retry-After, also on 503, and gives up after the retries", async () => {
    const f = controlledFetch();
    const loader = new ThumbLoader({ concurrency: 2, retries: 3, fetch: f.fn as typeof fetch, random: () => 0 });
    const a = loader.load("/a");
    await vi.advanceTimersByTimeAsync(0);
    const waits = [1000, 2000, 4000];
    for (const wait of waits) {
      await f.answer("/a", busy(undefined, wait === 2000 ? 503 : 429));
      const before = f.fn.mock.calls.length;
      await vi.advanceTimersByTimeAsync(wait - 1);
      expect(f.fn.mock.calls.length).toBe(before);
      await vi.advanceTimersByTimeAsync(1);
      expect(f.fn.mock.calls.length).toBe(before + 1);
    }
    // The fourth 429: no more tries, no thumbnail.
    await f.answer("/a", busy());
    expect(await a).toBeNull();
    expect(f.fn).toHaveBeenCalledTimes(4);
  });

  it("asks again while the office converter is busy (503 with Retry-After), and gets the picture", async () => {
    const f = controlledFetch();
    const loader = new ThumbLoader({ concurrency: 1, fetch: f.fn as typeof fetch });
    const doc = loader.load("/api/files/7/thumb");
    await vi.advanceTimersByTimeAsync(0);
    const preview = () => new Response(JSON.stringify({ code: "PREVIEW_BUSY" }), { status: 503, headers: { "retry-after": "5", "content-type": "application/json" } });
    await f.answer("/api/files/7/thumb", preview());
    await vi.advanceTimersByTimeAsync(4999);
    expect(f.fn).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(f.fn).toHaveBeenCalledTimes(2);
    await f.answer("/api/files/7/thumb", png());
    expect(await doc).toBeInstanceOf(Blob);
  });

  it("caps a long Retry-After", async () => {
    const f = controlledFetch();
    const loader = new ThumbLoader({ concurrency: 1, maxDelayMs: 5000, fetch: f.fn as typeof fetch });
    void loader.load("/a");
    await vi.advanceTimersByTimeAsync(0);
    await f.answer("/a", busy("3600"));
    await vi.advanceTimersByTimeAsync(5000);
    expect(f.fn).toHaveBeenCalledTimes(2);
  });

  it("gives null for no thumbnail (415), an answer that is not a picture and a network error", async () => {
    const loader = new ThumbLoader({
      fetch: (async (u: string) => {
        if (u === "/none") return new Response("{}", { status: 415, headers: { "content-type": "application/json" } });
        if (u === "/html") return new Response("<html>", { status: 200, headers: { "content-type": "text/html" } });
        throw new TypeError("network");
      }) as unknown as typeof fetch,
    });
    expect(await loader.load("/none")).toBeNull();
    expect(await loader.load("/html")).toBeNull();
    expect(await loader.load("/down")).toBeNull();
    expect(loader.running).toBe(0);
  });

  it("drops a request whose tile went away: from the queue, or its fetch", async () => {
    const f = controlledFetch();
    const loader = new ThumbLoader({ concurrency: 1, fetch: f.fn as typeof fetch });
    const running = new AbortController();
    const queued = new AbortController();
    const a = loader.load("/a", running.signal);
    const b = loader.load("/b", queued.signal);
    const c = loader.load("/c");
    await vi.advanceTimersByTimeAsync(0);
    queued.abort();
    expect(await b).toBeNull();
    expect(loader.waiting).toBe(1);
    running.abort();
    expect(await a).toBeNull();
    await vi.advanceTimersByTimeAsync(0);
    // /b was never fetched; /c took the slot.
    expect(f.urls()).toEqual(["/a", "/c"]);
    await f.answer("/c", png());
    expect(await c).toBeInstanceOf(Blob);
    // Already aborted: not even queued.
    expect(await loader.load("/d", queued.signal)).toBeNull();
    expect(f.fn).toHaveBeenCalledTimes(2);
  });

  it("drops a request aborted while it waits out a 429", async () => {
    const f = controlledFetch();
    const loader = new ThumbLoader({ concurrency: 1, fetch: f.fn as typeof fetch });
    const ctl = new AbortController();
    const a = loader.load("/a", ctl.signal);
    await vi.advanceTimersByTimeAsync(0);
    await f.answer("/a", busy("1"));
    ctl.abort();
    expect(await a).toBeNull();
    await vi.advanceTimersByTimeAsync(2000);
    expect(f.fn).toHaveBeenCalledTimes(1);
  });
});

describe("retryAfterMs", () => {
  it("reads seconds and HTTP dates", () => {
    expect(retryAfterMs("5")).toBe(5000);
    expect(retryAfterMs(" 1.5 ")).toBe(1500);
    const now = Date.parse("2026-12-15T10:00:00Z");
    expect(retryAfterMs("Tue, 15 Dec 2026 10:00:07 GMT", now)).toBe(7000);
    expect(retryAfterMs("Tue, 15 Dec 2026 09:00:00 GMT", now)).toBe(0);
    expect(retryAfterMs(null)).toBeNull();
    expect(retryAfterMs("soon")).toBeNull();
  });
});

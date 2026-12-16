/**
 * Thumbnails fetched a few at a time (Files grid, Mail attachments, Chat
 * files). A grid of a hundred tiles asked the server for every thumbnail at
 * once; a proxy in front (or the server) answered part of them 429, and
 * those tiles kept the type's icon for good.
 *
 * Here every thumbnail goes through one shared queue: at most
 * [`THUMB_CONCURRENCY`] fetches at a time, in the order asked. A 429 or 503
 * is asked again after the wait its `Retry-After` names (else a backoff of
 * 1, 2, 4, 8 s), up to [`THUMB_RETRIES`] times; while that wait runs the
 * whole queue holds back, as the server asked. A request whose tile went
 * away (an aborted signal) leaves the queue, or stops its fetch.
 *
 * The server answers 503 (`PREVIEW_BUSY`, with `Retry-After`) while the
 * office converter is busy, so an Office document's tile gets its picture
 * once the converter has room, without a reload.
 *
 * The answer is a `Blob` (an image) or `null`: no thumbnail (415, 404, not
 * a picture, a network error, given up after the retries, aborted).
 */

/** Thumbnails fetched at once. */
export const THUMB_CONCURRENCY = 6;
/** Tries more after a 429/503. */
export const THUMB_RETRIES = 4;
const BASE_DELAY_MS = 1000;
const MAX_DELAY_MS = 30_000;

export interface ThumbLoaderOptions {
  concurrency?: number;
  retries?: number;
  baseDelayMs?: number;
  maxDelayMs?: number;
  /** The fetch to use (tests); the global one by default, looked up at each call. */
  fetch?: typeof fetch;
  /** 0..1, for the backoff's jitter (tests pass a fixed one). */
  random?: () => number;
}

interface Job {
  url: string;
  tries: number;
  signal?: AbortSignal;
  done: (blob: Blob | null) => void;
  onAbort?: () => void;
}

/**
 * The wait a `Retry-After` header names, in ms (seconds or an HTTP date);
 * `null` when there is none or it cannot be read.
 */
export function retryAfterMs(value: string | null, now = Date.now()): number | null {
  if (!value) return null;
  const v = value.trim();
  if (/^\d+(\.\d+)?$/.test(v)) return Math.round(Number(v) * 1000);
  const at = Date.parse(v);
  return Number.isNaN(at) ? null : Math.max(0, at - now);
}

export class ThumbLoader {
  private readonly concurrency: number;
  private readonly retries: number;
  private readonly baseDelayMs: number;
  private readonly maxDelayMs: number;
  private readonly fetchFn?: typeof fetch;
  private readonly random: () => number;
  private queue: Job[] = [];
  private active = 0;
  private pausedUntil = 0;
  private timer: ReturnType<typeof setTimeout> | null = null;

  constructor(opts: ThumbLoaderOptions = {}) {
    this.concurrency = opts.concurrency ?? THUMB_CONCURRENCY;
    this.retries = opts.retries ?? THUMB_RETRIES;
    this.baseDelayMs = opts.baseDelayMs ?? BASE_DELAY_MS;
    this.maxDelayMs = opts.maxDelayMs ?? MAX_DELAY_MS;
    this.fetchFn = opts.fetch;
    this.random = opts.random ?? Math.random;
  }

  /** Fetches running now (tests). */
  get running(): number {
    return this.active;
  }

  /** Requests waiting for their turn (tests). */
  get waiting(): number {
    return this.queue.length;
  }

  /** The thumbnail at `url` as a blob, or null for none. */
  load(url: string, signal?: AbortSignal): Promise<Blob | null> {
    if (signal?.aborted) return Promise.resolve(null);
    return new Promise((resolve) => {
      const job: Job = { url, tries: 0, signal, done: resolve };
      if (signal) {
        // Still waiting when the tile goes: out of the queue. (Running: the
        // fetch itself is aborted by the same signal.)
        job.onAbort = () => {
          const i = this.queue.indexOf(job);
          if (i >= 0) {
            this.queue.splice(i, 1);
            resolve(null);
          }
        };
        signal.addEventListener("abort", job.onAbort, { once: true });
      }
      this.queue.push(job);
      this.pump();
    });
  }

  private pump() {
    const wait = this.pausedUntil - Date.now();
    if (wait > 0) {
      if (!this.timer && this.queue.length) {
        this.timer = setTimeout(() => {
          this.timer = null;
          this.pump();
        }, wait);
      }
      return;
    }
    while (this.active < this.concurrency && this.queue.length) {
      void this.run(this.queue.shift()!);
    }
  }

  private finish(job: Job, blob: Blob | null) {
    if (job.signal && job.onAbort) job.signal.removeEventListener("abort", job.onAbort);
    job.done(blob);
  }

  private async run(job: Job) {
    this.active++;
    try {
      const fetchFn = this.fetchFn ?? fetch;
      const res = await fetchFn(job.url, { credentials: "same-origin", signal: job.signal });
      if ((res.status === 429 || res.status === 503) && job.tries < this.retries && !job.signal?.aborted) {
        const named = retryAfterMs(res.headers.get("retry-after"));
        const backoff = this.baseDelayMs * 2 ** job.tries * (1 + 0.25 * this.random());
        const delay = Math.min(named ?? backoff, this.maxDelayMs);
        job.tries++;
        this.pausedUntil = Math.max(this.pausedUntil, Date.now() + delay);
        // First in line when the wait is over, so the order stays.
        this.queue.unshift(job);
        return;
      }
      const type = res.headers.get("content-type") ?? "";
      if (!res.ok || !type.startsWith("image/")) {
        this.finish(job, null);
        return;
      }
      const blob = await res.blob();
      this.finish(job, job.signal?.aborted ? null : blob);
    } catch {
      // Aborted, or the network: none.
      this.finish(job, null);
    } finally {
      this.active--;
      this.pump();
    }
  }
}

/** The queue every thumbnail of the app shares. */
export const thumbLoader = new ThumbLoader();

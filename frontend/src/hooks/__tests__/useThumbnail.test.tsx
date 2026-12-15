import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ThumbLoader } from "@/lib/thumbLoader";
import { useThumbnail } from "../useThumbnail";

/** An IntersectionObserver the test moves: `show(el)`/`hide(el)`. */
class FakeObserver {
  static all: FakeObserver[] = [];
  readonly els = new Set<Element>();
  constructor(readonly cb: IntersectionObserverCallback) {
    FakeObserver.all.push(this);
  }
  observe(el: Element) {
    this.els.add(el);
  }
  unobserve(el: Element) {
    this.els.delete(el);
  }
  disconnect() {
    this.els.clear();
  }
  static fire(el: Element, isIntersecting: boolean) {
    for (const o of FakeObserver.all) if (o.els.has(el)) o.cb([{ target: el, isIntersecting } as IntersectionObserverEntry], o as unknown as IntersectionObserver);
  }
}

function Tile({ src, loader }: { src: string; loader: ThumbLoader }) {
  const { target, url, failed } = useThumbnail(src, loader);
  return (
    <div ref={target} data-testid={`tile-${src}`}>
      {/* eslint-disable-next-line @next/next/no-img-element -- a test page */}
      {url ? <img alt="" src={url} data-testid={`img-${src}`} /> : <span>{failed ? "icon (none)" : "icon"}</span>}
    </div>
  );
}

describe("useThumbnail", () => {
  // (The hook keeps one observer for the whole module: made in the first test.)
  beforeEach(() => vi.stubGlobal("IntersectionObserver", FakeObserver));
  afterEach(() => vi.unstubAllGlobals());

  it("fetches only tiles near the screen, a few at a time, and drops the ones scrolled away before their turn", async () => {
    const answers: Record<string, (r: Response) => void> = {};
    const fetchFn = vi.fn((u: string) => new Promise<Response>((resolve) => (answers[u] = resolve)));
    const loader = new ThumbLoader({ concurrency: 2, fetch: fetchFn as unknown as typeof fetch });
    const srcs = Array.from({ length: 10 }, (_, i) => `/t/${i}`);
    render(
      <>
        {srcs.map((s) => (
          <Tile key={s} src={s} loader={loader} />
        ))}
      </>,
    );
    // Nothing is on screen yet: nothing is asked.
    await act(async () => {});
    expect(fetchFn).not.toHaveBeenCalled();
    // Four come into view: two are fetched, two wait.
    act(() => srcs.slice(0, 4).forEach((s) => FakeObserver.fire(screen.getByTestId(`tile-${s}`), true)));
    await act(async () => {});
    expect(fetchFn.mock.calls.map(([u]) => u)).toEqual(["/t/0", "/t/1"]);
    expect(loader.waiting).toBe(2);
    // One waiting scrolls away again: out of the queue.
    act(() => FakeObserver.fire(screen.getByTestId("tile-/t/3"), false));
    await act(async () => {});
    expect(loader.waiting).toBe(1);
    await act(async () => answers["/t/0"](new Response(new Uint8Array([1]), { headers: { "content-type": "image/png" } })));
    expect(screen.getByTestId("img-/t/0").getAttribute("src")).toMatch(/^blob:/);
    expect(fetchFn.mock.calls.map(([u]) => u)).toEqual(["/t/0", "/t/1", "/t/2"]);
    await act(async () => answers["/t/1"](new Response("{}", { status: 415 })));
    expect(screen.getByTestId("tile-/t/1").textContent).toBe("icon (none)");
    // A tile with its thumbnail is no longer watched.
    expect(FakeObserver.all[0].els.has(screen.getByTestId("tile-/t/0"))).toBe(false);
    expect(fetchFn).toHaveBeenCalledTimes(3);
  });

  it("frees the object URL when the tile goes", async () => {
    const revoke = vi.spyOn(URL, "revokeObjectURL");
    const loader = new ThumbLoader({ fetch: (async () => new Response(new Uint8Array([1]), { headers: { "content-type": "image/png" } })) as unknown as typeof fetch });
    const { unmount } = render(<Tile src="/t/x" loader={loader} />);
    act(() => FakeObserver.fire(screen.getByTestId("tile-/t/x"), true));
    const img = await screen.findByTestId("img-/t/x");
    const url = img.getAttribute("src");
    unmount();
    expect(revoke).toHaveBeenCalledWith(url);
  });
});

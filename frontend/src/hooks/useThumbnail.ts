"use client";

import { useCallback, useEffect, useState } from "react";
import { thumbLoader, type ThumbLoader } from "@/lib/thumbLoader";

/** How far outside the screen a thumbnail is fetched ahead of a scroll. */
export const NEAR_MARGIN = "300px";

type NearListener = (near: boolean) => void;
let observer: IntersectionObserver | null = null;
const listeners = new Map<Element, NearListener>();

/**
 * Tell `listener` whenever `el` comes near the screen or leaves it, through
 * one observer for all thumbnails. Without IntersectionObserver (old
 * browsers, tests) everything counts as near. Returns the stop.
 */
export function observeNear(el: Element, listener: NearListener): () => void {
  if (typeof IntersectionObserver === "undefined") {
    listener(true);
    return () => {};
  }
  observer ??= new IntersectionObserver(
    (entries) => {
      for (const e of entries) listeners.get(e.target)?.(e.isIntersecting);
    },
    { rootMargin: NEAR_MARGIN },
  );
  listeners.set(el, listener);
  observer.observe(el);
  return () => {
    listeners.delete(el);
    observer?.unobserve(el);
  };
}

type State = { src: string; url: string | null; failed: boolean };

/**
 * A server thumbnail at `src` (null: none), fetched only once its element
 * (`target`, a callback ref) is on or near the screen, through the shared queue (a few at a
 * time, a 429 asked again later). `url` is an object URL for the `<img>`
 * once it is here; `failed` when there is none (the type's icon then).
 * Leaving the screen before its turn takes it out of the queue.
 */
export function useThumbnail(src: string | null, loader: ThumbLoader = thumbLoader) {
  const [el, setEl] = useState<Element | null>(null);
  const [near, setNear] = useState(false);
  const [state, setState] = useState<State | null>(null);
  const current = state?.src === src ? state : null;
  const settled = !!current && (current.url !== null || current.failed);

  useEffect(() => {
    if (!el || !src || settled) return;
    return observeNear(el, setNear);
  }, [el, src, settled]);

  useEffect(() => {
    if (!src || !near || settled) return;
    const ctl = new AbortController();
    void loader.load(src, ctl.signal).then((blob) => {
      if (ctl.signal.aborted) return;
      const url = blob && typeof URL.createObjectURL === "function" ? URL.createObjectURL(blob) : null;
      setState({ src, url, failed: !url });
    });
    return () => ctl.abort();
  }, [src, near, settled, loader]);

  // The object URL goes with the thumbnail it was made for.
  const url = current?.url ?? null;
  useEffect(() => {
    if (!url) return;
    return () => URL.revokeObjectURL(url);
  }, [url]);

  /** The `<img>` could not show what came (not a picture after all). */
  const onError = useCallback(() => setState((s) => (s && s.src === src ? { ...s, url: null, failed: true } : s)), [src]);

  return { target: setEl, url, failed: !!src && !!current?.failed, onError };
}

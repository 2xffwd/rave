"use client";

import { useCallback, useEffect, useRef, useState, type ReactNode, type RefObject } from "react";
import { createPortal } from "react-dom";
import { Quote } from "lucide-react";
import { isTypingTarget } from "@/lib/shortcuts/engine";
import { useTranslations } from "@/lib/i18n";

/** A message's text that can be quoted carries this attribute (RoomView: MessageText and captions). */
export const QUOTABLE_ATTR = "data-chat-quotable";

/** Selected text inside one message's text: which message, where it shows, and whether in the thread panel. */
export interface QuoteSelection {
  eventId: string;
  text: string;
  inThread: boolean;
  rect: { top: number; bottom: number; left: number; width: number };
}

const elementOf = (n: Node | null): Element | null => (n ? (n.nodeType === Node.ELEMENT_NODE ? (n as Element) : n.parentElement) : null);

/**
 * The selection when it lies inside one message's text within `scope`
 * (not across messages, not in the composer), else null.
 */
export function quotableSelection(scope: HTMLElement | null): QuoteSelection | null {
  if (!scope || typeof window === "undefined") return null;
  const sel = window.getSelection();
  if (!sel || sel.isCollapsed || sel.rangeCount === 0) return null;
  const text = sel.toString();
  if (!text.trim()) return null;
  const range = sel.getRangeAt(0);
  const body = elementOf(range.startContainer)?.closest(`[${QUOTABLE_ATTR}]`);
  if (!body || !scope.contains(body)) return null;
  const end = elementOf(range.endContainer);
  if (!end || !body.contains(end)) return null;
  const eventId = body.closest("[data-event-id]")?.getAttribute("data-event-id");
  if (!eventId) return null;
  // jsdom has no layout for ranges: the message text's box stands in.
  const box = typeof range.getBoundingClientRect === "function" ? range.getBoundingClientRect() : body.getBoundingClientRect();
  return {
    eventId,
    text,
    inThread: !!body.closest('[data-testid="chat-thread"]'),
    rect: { top: box.top, bottom: box.bottom, left: box.left, width: box.width },
  };
}

/**
 * A small floating "Quote" button over text selected in one message of the
 * room or its thread panel (below it on a phone, where the system's own
 * selection menu sits above). A click, or `q` while the selection is there,
 * hands the message and the text to `onQuote`. Hidden when the selection
 * changes or goes, on scroll and with Esc.
 */
export function useQuoteSelection(
  scope: RefObject<HTMLElement | null>,
  onQuote: (q: QuoteSelection) => void,
  { below = false }: { below?: boolean } = {},
): ReactNode {
  const t = useTranslations("chat");
  const [shown, setShownState] = useState<QuoteSelection | null>(null);
  const shownRef = useRef<QuoteSelection | null>(null);
  const setShown = useCallback((q: QuoteSelection | null) => {
    shownRef.current = q;
    setShownState(q);
  }, []);
  const mouseDown = useRef(false);
  const onQuoteRef = useRef(onQuote);
  useEffect(() => {
    onQuoteRef.current = onQuote;
  });

  const quote = useCallback((q: QuoteSelection) => {
    setShown(null);
    onQuoteRef.current(q);
    window.getSelection()?.removeAllRanges();
  }, [setShown]);

  useEffect(() => {
    const update = () => setShown(mouseDown.current ? null : quotableSelection(scope.current));
    const onDown = (e: PointerEvent) => {
      if ((e.target as Element | null)?.closest?.("[data-chat-quote-button]")) return;
      // While a mouse drags out a selection the button waits for the release.
      if (e.pointerType === "mouse" || e.pointerType === "") mouseDown.current = true;
    };
    const onUp = () => {
      if (!mouseDown.current) return;
      mouseDown.current = false;
      // The selection is final once the release has been handled.
      requestAnimationFrame(update);
    };
    const onScroll = () => setShown(null);
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || e.altKey || e.ctrlKey || e.metaKey) return;
      if (e.key === "Escape") {
        // Only the button goes; Esc does nothing else then.
        if (!shownRef.current) return;
        e.stopPropagation();
        setShown(null);
        return;
      }
      if (e.key.toLowerCase() !== "q" || e.shiftKey || isTypingTarget(document.activeElement)) return;
      if (document.querySelector('[role="dialog"], [role="alertdialog"]')) return;
      const q = quotableSelection(scope.current);
      if (!q) return;
      e.preventDefault();
      e.stopPropagation();
      quote(q);
    };
    document.addEventListener("selectionchange", update);
    document.addEventListener("pointerdown", onDown, true);
    document.addEventListener("pointerup", onUp, true);
    document.addEventListener("pointercancel", onUp, true);
    document.addEventListener("scroll", onScroll, true);
    document.addEventListener("keydown", onKey, true);
    return () => {
      document.removeEventListener("selectionchange", update);
      document.removeEventListener("pointerdown", onDown, true);
      document.removeEventListener("pointerup", onUp, true);
      document.removeEventListener("pointercancel", onUp, true);
      document.removeEventListener("scroll", onScroll, true);
      document.removeEventListener("keydown", onKey, true);
    };
  }, [scope, quote, setShown]);

  if (!shown || typeof document === "undefined") return null;
  const height = 32;
  const gap = 6;
  const vw = window.innerWidth || 1024;
  const vh = window.innerHeight || 768;
  const placeBelow = below || shown.rect.top - height - gap < 4;
  const top = Math.min(vh - height - 4, placeBelow ? shown.rect.bottom + gap : shown.rect.top - height - gap);
  const left = Math.max(4, Math.min(vw - 100, shown.rect.left + shown.rect.width / 2 - 40));
  return createPortal(
    <button
      type="button"
      data-chat-quote-button=""
      data-testid="chat-quote-selection"
      aria-label={t("quoteSelection")}
      title={`${t("quoteSelection")} (Q)`}
      aria-keyshortcuts="Q"
      className="fixed z-50 flex items-center gap-1.5 rounded-full border border-border bg-popover px-3 py-1.5 text-xs font-medium text-popover-foreground shadow-md hover:bg-accent focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
      style={{ top, left }}
      // Keep the selection: the press must not clear it before the click.
      onMouseDown={(e) => e.preventDefault()}
      onPointerDown={(e) => e.preventDefault()}
      onClick={() => quote(shown)}
    >
      <Quote className="size-3.5" aria-hidden />
      {t("quote")}
    </button>,
    document.body,
  );
}

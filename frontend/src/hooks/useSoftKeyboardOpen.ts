"use client";

import { useEffect, useState } from "react";

/** Inputs that bring up the soft keyboard (not checkboxes, buttons, ranges...). */
const TEXT_INPUTS = new Set(["text", "search", "email", "tel", "url", "password", "number", ""]);

/** Whether an element takes typing (so a phone shows its keyboard while it has focus). */
export function isTextEntry(el: Element | null): boolean {
  if (!el) return false;
  if (el instanceof HTMLTextAreaElement) return !el.readOnly && !el.disabled;
  if (el instanceof HTMLInputElement) return TEXT_INPUTS.has(el.type) && !el.readOnly && !el.disabled;
  return el instanceof HTMLElement && el.isContentEditable;
}

/**
 * Whether the soft keyboard is (most likely) up: a text field has focus, or
 * the visual viewport is much shorter than the window (Chrome shrinks only
 * the visual viewport; the app's WebView resizes the window, which focus covers).
 */
export function useSoftKeyboardOpen(): boolean {
  const [open, setOpen] = useState(false);
  useEffect(() => {
    const vv = window.visualViewport;
    const update = () => {
      const squeezed = vv ? vv.height < window.innerHeight * 0.75 : false;
      setOpen(isTextEntry(document.activeElement) || squeezed);
    };
    // Focus moves after focusout: look once it has landed.
    const later = () => setTimeout(update, 0);
    update();
    document.addEventListener("focusin", update);
    document.addEventListener("focusout", later);
    vv?.addEventListener("resize", update);
    return () => {
      document.removeEventListener("focusin", update);
      document.removeEventListener("focusout", later);
      vv?.removeEventListener("resize", update);
    };
  }, []);
  return open;
}

"use client";

import { useEffect, useRef } from "react";
import type { ShortcutAction } from "./presets";

/**
 * Shortcut actions that components on screen carry out with their own code, so
 * a key does exactly what the button does (reply with an existing reply draft,
 * the move menu, Undo toasts): the reading pane's action bar ("reader"), the
 * bar for selected messages ("bulk"), the conversation list ("thread") and
 * the Notes view's tabs ("notes").
 */
export type ShortcutScope = "reader" | "bulk" | "thread" | "notes";

/** A handler; returning false means it did nothing (the key then keeps its usual meaning). */
type Handlers = Partial<Record<ShortcutAction, () => unknown>>;

const registry: Record<ShortcutScope, { current: Handlers } | null> = { reader: null, bulk: null, thread: null, notes: null };

/** Offer these handlers while the component is mounted (the latest render's handlers are used). */
export function useShortcutHandlers(scope: ShortcutScope, handlers: Handlers): void {
  const ref = useRef(handlers);
  useEffect(() => {
    ref.current = handlers;
  });
  useEffect(() => {
    registry[scope] = ref;
    return () => {
      if (registry[scope] === ref) registry[scope] = null;
    };
  }, [scope]);
}

/** Run a component's handler for this action; false when no component on screen offers it. */
export function runShortcutHandler(scope: ShortcutScope, action: ShortcutAction): boolean {
  const fn = registry[scope]?.current[action];
  if (!fn) return false;
  return fn() !== false;
}

// ----- The last Undo offered -----

let lastUndo: { run: () => void; until: number } | null = null;

/**
 * Remember the Undo of the toast just shown, for the undo shortcut (Gmail's z).
 * It lapses when the toast would have closed.
 */
export function rememberUndo(run: () => void, durationMs = 5000): void {
  lastUndo = { run, until: Date.now() + durationMs };
}

/** Undo the last action that offered Undo, once. False when there is none (or it lapsed). */
export function runLastUndo(): boolean {
  const u = lastUndo;
  lastUndo = null;
  if (!u || Date.now() > u.until) return false;
  u.run();
  return true;
}

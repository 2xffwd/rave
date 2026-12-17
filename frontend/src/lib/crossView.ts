"use client";

/**
 * Commands that belong to one product but run from anywhere (the command
 * palette, keys): switch to the product's view first, wait until what the
 * command needs is on screen, then act. Without this a command such as
 * "Search mail" did nothing outside Mail: the field it focuses is only there
 * while Mail is shown.
 *
 * Views offer the actions that need their own state (Files' New and Upload,
 * New contact, New task) with useViewActions while they are mounted, and
 * runViewAction goes to the view and runs it once it is offered.
 */
import { useEffect, useRef } from "react";
import { parsePlace } from "@/lib/filesPlace";
import { isPhoneLayout } from "@/lib/layout";
import { useUiStore, type UiState } from "@/stores/useUiStore";

export type ViewMode = UiState["viewMode"];

/** How long a command waits for its view (a lazily loaded panel included). */
export const VIEW_WAIT_MS = 4000;
const POLL_MS = 30;

/**
 * Act on what `find` returns once it returns something, checked from the
 * next tick (after the render a view switch starts) until `timeoutMs`. The
 * action runs in the same tick as the check that found it. Resolves false
 * when it never came.
 */
export function whenFound<T>(find: () => T | null | undefined | false, act: (found: T) => void, timeoutMs = VIEW_WAIT_MS): Promise<boolean> {
  return new Promise((resolve) => {
    const deadline = Date.now() + timeoutMs;
    const tick = () => {
      const found = find();
      if (found) {
        act(found);
        resolve(true);
      } else if (Date.now() >= deadline) resolve(false);
      else setTimeout(tick, POLL_MS);
    };
    setTimeout(tick, 0);
  });
}

/** Show a view (unless it is shown). */
export function goToView(view: ViewMode): void {
  const ui = useUiStore.getState();
  if (ui.viewMode !== view) ui.setViewMode(view);
}

/** Go to `view`, then act on what `find` returns once the view shows it. False when it never came. */
export function inView<T>(view: ViewMode, find: () => T | null | undefined | false, act: (found: T) => void): Promise<boolean> {
  goToView(view);
  return whenFound(find, act);
}

/**
 * The element on screen that matches: one with a layout box, as a view may
 * keep a hidden copy (the phone's and the wide layout's search fields). In a
 * page without layout (tests) the first match.
 */
export function visibleElement<E extends HTMLElement = HTMLElement>(selector: string): E | null {
  const all = Array.from(document.querySelectorAll<E>(selector));
  const shown = all.find((el) => el.getClientRects().length > 0);
  if (shown) return shown;
  const laidOut = document.documentElement.getClientRects().length > 0;
  return laidOut ? null : (all[0] ?? null);
}

/** Go to Mail and put the cursor in its search field (on a phone, open the search bar first). */
export function focusMailSearch(): Promise<boolean> {
  const ui = useUiStore.getState();
  if (isPhoneLayout()) {
    ui.setMobileSearchOpen(true);
    ui.setMobilePanelView("list");
  }
  return inView("mail", () => visibleElement("[data-search-input]"), (el) => el.focus());
}

/** Open a section of Settings (after the switch: on a phone the switch itself shows the list of sections). */
export function openSettingsTab(tab: string): void {
  goToView("settings");
  useUiStore.getState().setSettingsTab(tab);
}

// ----- Actions offered by a view while it is mounted -----

/** The actions views offer, each with the view it belongs to. */
const VIEW_OF = {
  "files.newDocument": "files",
  "files.newSpreadsheet": "files",
  "files.newPresentation": "files",
  "files.upload": "files",
  "notes.new": "notes",
  "notes.today": "notes",
  "notes.jump": "notes",
  "contacts.new": "contacts",
  "tasks.new": "tasks",
} as const satisfies Record<string, ViewMode>;

export type ViewActionId = keyof typeof VIEW_OF;
export type ViewActions = Partial<Record<ViewActionId, () => void>>;

const offered: { current: ViewActions }[] = [];

/**
 * Offer these actions while the component is mounted (the latest render's).
 * Leave one out while it cannot run yet (lists still loading, no folder to
 * upload to): runViewAction waits for it.
 */
export function useViewActions(actions: ViewActions): void {
  const ref = useRef(actions);
  useEffect(() => {
    ref.current = actions;
  });
  useEffect(() => {
    offered.push(ref);
    return () => {
      const i = offered.indexOf(ref);
      if (i !== -1) offered.splice(i, 1);
    };
  }, []);
}

/** The action as a mounted view offers it now, or undefined. */
export function viewAction(id: ViewActionId): (() => void) | undefined {
  for (let i = offered.length - 1; i >= 0; i--) {
    const fn = offered[i].current[id];
    if (fn) return fn;
  }
  return undefined;
}

/** New and Upload work in a folder of My files: from Recent, Trash or a search, its top. */
function toFilesFolder() {
  const ui = useUiStore.getState();
  if (parsePlace(ui.filesPlace).kind !== "folder") ui.setFilesPlace(null);
}

/** What an action needs of its view before the view offers it. */
const PREPARE: Partial<Record<ViewActionId, () => void>> = {
  "files.newDocument": toFilesFolder,
  "files.newSpreadsheet": toFilesFolder,
  "files.newPresentation": toFilesFolder,
  "files.upload": toFilesFolder,
};

/** Go to the action's view and run it once the view offers it. False when it never did. */
export function runViewAction(id: ViewActionId): Promise<boolean> {
  PREPARE[id]?.();
  return inView(VIEW_OF[id], () => viewAction(id), (fn) => fn());
}

import type { MouseEvent } from "react";

/**
 * How a note is opened: in the tab shown ("here"; a pinned tab keeps its
 * note and it opens in a new tab), in a new tab made active ("tab"), or in
 * a new tab behind the one shown ("background").
 */
export type OpenHow = "here" | "tab" | "background";

/** A click's way of opening: Ctrl/⌘+click or a middle click opens a new tab behind, with Shift in front (as in a browser). */
export function openHowFromEvent(e: Pick<MouseEvent, "button" | "ctrlKey" | "metaKey" | "shiftKey">): OpenHow {
  if (e.button === 1 || e.ctrlKey || e.metaKey) return e.shiftKey ? "tab" : "background";
  return "here";
}

/** The props that make an element open a note the way it is clicked (left, Ctrl/⌘, middle). */
export function openNoteProps(open: (how: OpenHow) => void) {
  return {
    onClick: (e: MouseEvent) => open(openHowFromEvent(e)),
    // A middle click: no autoscroll (nor a paste on Linux) first.
    onMouseDown: (e: MouseEvent) => {
      if (e.button === 1) e.preventDefault();
    },
    onAuxClick: (e: MouseEvent) => {
      if (e.button !== 1) return;
      e.preventDefault();
      open(openHowFromEvent(e));
    },
  };
}

"use client";

import { useInsertionEffect, useMemo, useRef, type ReactNode, type RefObject } from "react";
import { Dialog as RDialog } from "radix-ui";
import { AnimatePresence } from "framer-motion";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import { createFadeSlideVariants, createSheetVariants } from "@/lib/motion/variants";
import { useUiStore } from "@/stores/useUiStore";
import { cn } from "@/lib/utils";

/*
 * A modal sheet: a panel from the bottom of the screen (actions, a picker) or
 * a drawer from the left (a tab's menu). The same guarantees as the shared
 * Dialog (ui/Dialog), on the same Radix Dialog: focus kept in it and given
 * back to the opener, Escape and a tap outside close it (only it, when it is
 * the top one), aria-modal and a name, the page behind kept from scrolling and
 * hidden from screen readers, Android's Back closes it. It draws no chrome of
 * its own beyond the panel: the content is the caller's, the look is kept.
 */

export type SheetSide = "bottom" | "left";

interface SheetBaseProps {
  /** Shown when true (default): a sheet rendered only while it is open needs nothing. */
  open?: boolean;
  onClose: () => void;
  side?: SheetSide;
  /** The grab bar at the top of a bottom sheet (default on there). */
  handle?: boolean;
  children?: ReactNode;
  /** Where focus starts: an element, false for the panel; default the first button or field. */
  initialFocus?: RefObject<HTMLElement | null> | false;
  /** The panel's look (background, width, height, padding); merged over the side's defaults. */
  className?: string;
  overlayClassName?: string;
  /** data-testid of the panel and the overlay. */
  testId?: string;
  overlayTestId?: string;
  /** Keys on the panel. */
  onKeyDown?: React.KeyboardEventHandler<HTMLDivElement>;
}

export type SheetProps = SheetBaseProps &
  (
    | {
        /** Its name, for screen readers only (a sheet shows its own content). */
        title: ReactNode;
        header?: never;
      }
    | {
        /** A visible header holding a <SheetTitle> (and a <SheetClose> if wanted). */
        header: ReactNode;
        title?: never;
      }
  );

const SIDE: Record<SheetSide, string> = {
  bottom:
    "inset-x-0 bottom-0 max-h-[85dvh] overflow-y-auto rounded-t-2xl border border-b-0 border-border bg-popover pb-[max(0.5rem,env(safe-area-inset-bottom))]",
  // Under the demo banner (--demo-banner-h is 0 without it).
  left: "bottom-0 left-0 top-[var(--demo-banner-h,0px)] w-[min(72vw,260px)] bg-sidebar pb-[env(safe-area-inset-bottom)] pl-[env(safe-area-inset-left)] pt-[env(safe-area-inset-top)]",
};

const TABBABLE =
  'button:not([disabled]), input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), a[href], [tabindex]:not([tabindex="-1"])';

export function Sheet({
  open = true,
  onClose,
  side = "bottom",
  handle,
  title,
  header,
  children,
  initialFocus,
  className,
  overlayClassName,
  testId,
  overlayTestId,
  onKeyDown,
}: SheetProps) {
  const mode = useUiStore((s) => s.effectiveAnimationMode);
  const overlayMotion = useMemo(() => createFadeSlideVariants(mode, "y"), [mode]);
  const panelMotion = useMemo(() => createSheetVariants(mode, side), [mode, side]);
  const panelRef = useRef<HTMLDivElement>(null);
  // Where focus was before opening (see ui/Dialog: before autoFocus moves it in).
  const opener = useRef<HTMLElement | null>(null);
  useInsertionEffect(() => {
    if (open) opener.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  }, [open]);
  const showHandle = handle ?? side === "bottom";

  return (
    <RDialog.Root open={open} onOpenChange={(o) => !o && onClose()}>
      <RDialog.Portal forceMount>
        <AnimatePresence>
          {open ? (
            <RDialog.Overlay asChild forceMount key="overlay">
              <AnimatedDiv
                data-testid={overlayTestId}
                variants={overlayMotion}
                initial="initial"
                animate="animate"
                exit="exit"
                className={cn("fixed inset-0 z-50 bg-black/40", overlayClassName)}
              />
            </RDialog.Overlay>
          ) : null}
          {open ? (
            <RDialog.Content
              asChild
              forceMount
              key="content"
              aria-modal="true"
              aria-describedby={undefined}
              onOpenAutoFocus={(e) => {
                e.preventDefault();
                const panel = panelRef.current;
                if (panel?.contains(document.activeElement)) return;
                const target =
                  initialFocus === false ? null : (initialFocus?.current ?? panel?.querySelector<HTMLElement>(TABBABLE));
                (target ?? panel)?.focus({ preventScroll: true });
              }}
              onCloseAutoFocus={(e) => {
                e.preventDefault();
                // Not when what closed it put focus somewhere on purpose.
                const active = document.activeElement;
                if (active && active !== document.body && !panelRef.current?.contains(active)) return;
                if (opener.current?.isConnected) opener.current.focus({ preventScroll: true });
              }}
              onEscapeKeyDown={(e) => {
                // The sheet's Escape only, not the page's shortcuts as well.
                e.stopPropagation();
              }}
              onKeyDown={onKeyDown}
            >
              <AnimatedDiv
                ref={panelRef}
                data-testid={testId}
                tabIndex={-1}
                variants={panelMotion}
                initial="initial"
                animate="animate"
                exit="exit"
                className={cn("fixed z-50 flex flex-col text-foreground shadow-2xl outline-none", SIDE[side], className)}
              >
                {showHandle ? <div className="mx-auto my-2 h-1 w-10 shrink-0 rounded-full bg-muted-foreground/30" aria-hidden /> : null}
                {header !== undefined ? header : <RDialog.Title className="sr-only">{title}</RDialog.Title>}
                {children}
              </AnimatedDiv>
            </RDialog.Content>
          ) : null}
        </AnimatePresence>
      </RDialog.Portal>
    </RDialog.Root>
  );
}

/** The sheet's name inside a `header` of its own. */
export const SheetTitle = RDialog.Title;
/** A button that closes its sheet: `<SheetClose asChild><button…/></SheetClose>`. */
export const SheetClose = RDialog.Close;

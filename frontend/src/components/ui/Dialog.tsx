"use client";

import { useCallback, useInsertionEffect, useMemo, useRef, type ReactNode, type RefObject } from "react";
import { Dialog as RDialog } from "radix-ui";
import { AnimatePresence } from "framer-motion";
import { X } from "lucide-react";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import { createFadeSlideVariants, createScaleFadeVariants } from "@/lib/motion/variants";
import { useUiStore } from "@/stores/useUiStore";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";

/*
 * Rave's one modal dialog. Radix's Dialog underneath (already used for the
 * app's popovers and older dialogs) gives the focus trap, focus back to the
 * opener, Escape and outside click in the right order for a dialog opened
 * from a dialog, the page behind kept from scrolling and hidden from screen
 * readers; this adds the look, sizes, phone layout and the close guard.
 *
 * Use it open (`{x && <Dialog … />}`) or with `open`; a confirmation is
 * AlertDialog (ui/AlertDialog) or `useConfirm()`.
 */

export type DialogSize = "sm" | "md" | "lg" | "full";
/** Below the md breakpoint: a sheet from the bottom, the whole screen, or a centred box. */
export type DialogMobile = "sheet" | "full" | "center";

interface DialogBaseProps {
  /** Shown when true (default): a dialog rendered only while it is open needs nothing. */
  open?: boolean;
  /** Called when the dialog asks to close (Escape, a click outside, ×, DialogClose), after confirmClose said yes. */
  onClose: () => void;
  /** A line under the title; the dialog is described by it. */
  description?: ReactNode;
  /** The title (and description) only for screen readers: a dialog that draws its own heading. */
  hideTitle?: boolean;
  /** The buttons at the bottom (they stay in view while the body scrolls). */
  footer?: ReactNode;
  children?: ReactNode;
  /** sm 24rem, md 28rem (default), lg 42rem, full: the window less a margin. */
  size?: DialogSize;
  /** Phones (below md): "sheet" (default for sm/md), "full" (default for lg/full) or "center". */
  mobile?: DialogMobile;
  /** False: Escape, a click outside and × do nothing (a running job); close with your own button. */
  dismissable?: boolean;
  /** False: a click outside does nothing (a long form a stray click must not throw away); Escape and × still close. */
  dismissOnOutside?: boolean;
  /**
   * Asked before closing by Escape, outside click, × or DialogClose (unsaved
   * changes): close only when it gives true, e.g. `() => confirm({ message })`.
   */
  confirmClose?: () => boolean | Promise<boolean>;
  /** The × in the corner (default on; never while not dismissable). */
  showClose?: boolean;
  /** Where focus starts: an element, false for the dialog itself; default the first field or button of the body. */
  initialFocus?: RefObject<HTMLElement | null> | false;
  /** Overrides for the panel (width, z-index…), the body and the overlay. */
  className?: string;
  bodyClassName?: string;
  overlayClassName?: string;
  /** data-testid of the panel. */
  testId?: string;
  /** Keys on the panel (e.g. stopPropagation so the page's shortcuts don't see typing). */
  onKeyDown?: React.KeyboardEventHandler<HTMLDivElement>;
  /** Escape before the dialog handles it: preventDefault() keeps it open (e.g. clear a filter first). */
  onEscapeKeyDown?: (e: KeyboardEvent) => void;
}

export type DialogProps = DialogBaseProps &
  (
    | {
        /** The dialog's name: its heading, and what it is labelled by. */
        title: ReactNode;
        header?: never;
      }
    | {
        /**
         * A header of its own instead of the title row (a viewer's toolbar, a
         * coloured strip): it must hold a <DialogTitle>, which names the
         * dialog, and its own close button (<DialogClose>) if it wants one.
         */
        header: ReactNode;
        title?: never;
      }
  );

const SIZE: Record<DialogSize, string> = {
  sm: "md:max-w-sm",
  md: "md:max-w-md",
  lg: "md:max-w-2xl",
  full: "md:inset-4 md:w-auto md:max-w-none md:translate-x-0 md:translate-y-0",
};

// Phone layouts (mobile first), then the desktop box from md up. A full-screen
// dialog starts under the demo banner (--demo-banner-h is 0 without it).
const MOBILE: Record<DialogMobile, string> = {
  sheet:
    "inset-x-0 bottom-0 max-h-[85dvh] rounded-t-xl border-b-0 pb-[env(safe-area-inset-bottom)]",
  full: "inset-x-0 bottom-0 top-[var(--demo-banner-h,0px)] rounded-none border-0",
  center:
    "left-1/2 top-1/2 max-h-[90dvh] w-[calc(100%-2rem)] -translate-x-1/2 -translate-y-1/2 rounded-xl",
};
const DESKTOP =
  "md:inset-auto md:bottom-auto md:left-1/2 md:top-1/2 md:max-h-[90dvh] md:w-[calc(100%-2rem)] md:-translate-x-1/2 md:-translate-y-1/2 md:rounded-xl md:border md:pb-0";

const TABBABLE =
  'input:not([disabled]):not([type="hidden"]), select:not([disabled]), textarea:not([disabled]), button:not([disabled]), a[href], [tabindex]:not([tabindex="-1"]), [contenteditable="true"]';

export function Dialog({
  open = true,
  onClose,
  title,
  header,
  description,
  hideTitle,
  footer,
  children,
  size = "md",
  mobile,
  dismissable = true,
  dismissOnOutside = true,
  confirmClose,
  showClose = true,
  initialFocus,
  className,
  bodyClassName,
  overlayClassName,
  testId,
  onKeyDown,
  onEscapeKeyDown,
}: DialogProps) {
  const tc = useTranslations("common");
  const mode = useUiStore((s) => s.effectiveAnimationMode);
  const overlayMotion = useMemo(() => createFadeSlideVariants(mode, "y"), [mode]);
  const contentMotion = useMemo(() => createScaleFadeVariants(mode), [mode]);
  const panelRef = useRef<HTMLDivElement>(null);
  const bodyRef = useRef<HTMLDivElement>(null);
  const footerRef = useRef<HTMLDivElement>(null);
  const asking = useRef(false);
  // The element focused before opening gets focus back (Radix would give it
  // to a Dialog.Trigger, which these dialogs don't use). An insertion effect:
  // it runs before the panel is in the page, so before Radix or a field's
  // autoFocus moves focus in (also when an always-rendered dialog opens).
  const opener = useRef<HTMLElement | null>(null);
  useInsertionEffect(() => {
    if (open) opener.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  }, [open]);
  const phone = mobile ?? (size === "lg" || size === "full" ? "full" : "sheet");

  const requestClose = useCallback(async () => {
    if (!dismissable || asking.current) return;
    if (confirmClose) {
      asking.current = true;
      try {
        if (!(await confirmClose())) return;
      } finally {
        asking.current = false;
      }
    }
    onClose();
  }, [dismissable, confirmClose, onClose]);

  return (
    <RDialog.Root open={open} onOpenChange={(o) => !o && void requestClose()}>
      <RDialog.Portal forceMount>
        <AnimatePresence>
          {open ? (
            <RDialog.Overlay asChild forceMount key="overlay">
              <AnimatedDiv
                data-testid="dialog-overlay-transition"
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
              {...(description ? {} : { "aria-describedby": undefined })}
              onOpenAutoFocus={(e) => {
                e.preventDefault();
                const panel = panelRef.current;
                // A field with autoFocus already has it.
                if (panel?.contains(document.activeElement)) return;
                const target =
                  initialFocus === false
                    ? null
                    : (initialFocus?.current ??
                      bodyRef.current?.querySelector<HTMLElement>(TABBABLE) ??
                      footerRef.current?.querySelector<HTMLElement>(TABBABLE));
                (target ?? panel)?.focus({ preventScroll: true });
              }}
              onCloseAutoFocus={(e) => {
                e.preventDefault();
                // Not when what closed it put focus somewhere on purpose (a field
                // of the page, as the command palette's "Search" does).
                const active = document.activeElement;
                if (active && active !== document.body && !panelRef.current?.contains(active)) return;
                if (opener.current?.isConnected) opener.current.focus({ preventScroll: true });
              }}
              onEscapeKeyDown={(e) => {
                // The dialog's Escape: the page's own key handlers (shortcuts,
                // a panel or compose behind) don't see it as well.
                e.stopPropagation();
                onEscapeKeyDown?.(e);
                if (e.defaultPrevented) return;
                if (!dismissable) e.preventDefault();
              }}
              onPointerDownOutside={(e) => {
                if (!dismissable || !dismissOnOutside) e.preventDefault();
              }}
              onKeyDown={onKeyDown}
            >
              <AnimatedDiv
                ref={panelRef}
                data-testid={testId}
                tabIndex={-1}
                variants={contentMotion}
                initial="initial"
                animate="animate"
                exit="exit"
                className={cn(
                  "fixed z-50 flex flex-col border border-border bg-background text-foreground shadow-2xl outline-none",
                  MOBILE[phone],
                  DESKTOP,
                  SIZE[size],
                  size === "full" && "md:max-h-none",
                  className,
                )}
              >
                {header !== undefined ? (
                  header
                ) : (
                  <div className={cn("flex items-start gap-2 px-5 pt-5", hideTitle && "sr-only")}>
                    <div className="min-w-0 flex-1">
                      <RDialog.Title className="text-base font-semibold">{title}</RDialog.Title>
                      {description ? (
                        <RDialog.Description className="mt-1 text-sm text-muted-foreground">{description}</RDialog.Description>
                      ) : null}
                    </div>
                    {showClose && dismissable && !hideTitle ? (
                      <RDialog.Close
                        className="-mr-1 -mt-1 shrink-0 rounded p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
                        aria-label={tc("close")}
                        data-dialog-close=""
                      >
                        <X className="size-4" />
                      </RDialog.Close>
                    ) : null}
                  </div>
                )}
                <div
                  ref={bodyRef}
                  className={cn(
                    "min-h-0 flex-1 overflow-y-auto px-5 py-4",
                    hideTitle && "pt-5",
                    !footer && "pb-5",
                    bodyClassName,
                  )}
                >
                  {children}
                </div>
                {footer ? (
                  <div ref={footerRef} className="flex flex-wrap items-center justify-end gap-2 px-5 pb-5 pt-1">
                    {footer}
                  </div>
                ) : null}
              </AnimatedDiv>
            </RDialog.Content>
          ) : null}
        </AnimatePresence>
      </RDialog.Portal>
    </RDialog.Root>
  );
}

/** A button that closes its dialog (through confirmClose): `<DialogClose asChild><Button…/></DialogClose>`. */
export const DialogClose = RDialog.Close;

/** The dialog's name inside a `header` of its own. */
export const DialogTitle = RDialog.Title;

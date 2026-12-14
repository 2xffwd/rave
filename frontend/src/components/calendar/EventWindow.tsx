"use client";

import { useInsertionEffect, useMemo, useRef, type ReactNode } from "react";
import { Dialog as RDialog } from "radix-ui";
import { AnimatePresence } from "framer-motion";
import { X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogTitle } from "@/components/ui/Dialog";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import { createScaleFadeVariants } from "@/lib/motion/variants";
import { useFloatingWindow } from "@/hooks/useFloatingWindow";
import { useTranslations } from "@/lib/i18n";
import { useUiStore } from "@/stores/useUiStore";
import { cn } from "@/lib/utils";

/**
 * The window the event view and the event form open in. On a phone it is the
 * shared modal Dialog. On the desktop it is a movable, resizable window that
 * leaves the calendar behind usable (not modal), but otherwise behaves like
 * the Dialog: a dialog named by its title, focus moves in and back to where it
 * was, Escape closes it (only it, and only when nothing is open over it), and
 * Android's Back finds it.
 */
export function EventWindow({
  open,
  onClose,
  isMobile,
  title,
  titleClassName,
  colorClass,
  testId,
  padClassName,
  bodyClassName,
  panelClassName,
  mobileClassName,
  onEscapeKeyDown,
  children,
}: {
  open: boolean;
  onClose: () => void;
  isMobile: boolean;
  title: ReactNode;
  titleClassName?: string;
  /** The event colour's strip at the top (its `dot` class). */
  colorClass?: string;
  /** data-testid prefix: `<testId>-content-transition` (as before the move). */
  testId: string;
  /** Side padding of the header and the body. */
  padClassName: string;
  /** More for the body (its bottom padding). */
  bodyClassName?: string;
  /** Desktop window classes (overflow). */
  panelClassName?: string;
  /** Phone dialog classes (width). */
  mobileClassName?: string;
  /** Escape before it closes: preventDefault() keeps it open (close an inner question first). */
  onEscapeKeyDown?: (e: KeyboardEvent) => void;
  children: ReactNode;
}) {
  const tc = useTranslations("common");
  const { attachWindow, ...floating } = useFloatingWindow("event", 520, 560);
  const mode = useUiStore((s) => s.effectiveAnimationMode);
  const contentMotion = useMemo(() => createScaleFadeVariants(mode), [mode]);
  const panelRef = useRef<HTMLDivElement | null>(null);
  // Where focus was (see ui/Dialog: before autoFocus moves it in).
  const opener = useRef<HTMLElement | null>(null);
  useInsertionEffect(() => {
    if (open) opener.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  }, [open]);

  const drag = isMobile
    ? {}
    : {
        onPointerDown: floating.dragProps.onPointerDown,
        onDoubleClick: floating.dragProps.onDoubleClick,
        style: floating.dragProps.style,
      };
  const header = (
    <>
      <div className={cn("shrink-0 rounded-t-lg", colorClass, isMobile ? "h-2" : "h-3")} {...drag} />
      <div className={cn("flex shrink-0 items-start justify-between gap-2 pt-3", padClassName)} {...drag}>
        <DialogTitle className={titleClassName}>{title}</DialogTitle>
        <Button variant="ghost" size="icon-sm" onClick={onClose} className="shrink-0 text-muted-foreground" aria-label={tc("close")}>
          <X className="size-4" />
        </Button>
      </div>
    </>
  );

  if (isMobile) {
    return (
      <Dialog
        open={open}
        onClose={onClose}
        header={header}
        mobile="center"
        testId={`${testId}-content-transition`}
        className={cn("rounded-lg", mobileClassName)}
        // A field with autoFocus (the form's title) has focus; else the dialog itself.
        initialFocus={false}
        bodyClassName={cn("pt-3", padClassName, bodyClassName)}
        onEscapeKeyDown={onEscapeKeyDown}
      >
        {children}
      </Dialog>
    );
  }

  if (typeof document === "undefined") return null;
  return (
    <RDialog.Root open={open} modal={false} onOpenChange={(o) => !o && onClose()}>
      <RDialog.Portal forceMount>
        <AnimatePresence>
          {open ? (
            <RDialog.Content
              asChild
              forceMount
              key="content"
              aria-describedby={undefined}
              // The calendar behind stays usable: a click or focus there leaves it open.
              onInteractOutside={(e) => e.preventDefault()}
              onEscapeKeyDown={(e) => {
                // Its Escape only, not the page's shortcuts as well.
                e.stopPropagation();
                onEscapeKeyDown?.(e);
              }}
              onOpenAutoFocus={(e) => {
                e.preventDefault();
                // A field with autoFocus already has it; else the window itself.
                if (!panelRef.current?.contains(document.activeElement)) panelRef.current?.focus({ preventScroll: true });
              }}
              onCloseAutoFocus={(e) => {
                e.preventDefault();
                // Back to the opener, unless focus has moved on (the form that replaced the view).
                const active = document.activeElement;
                if (active && active !== document.body && !panelRef.current?.contains(active)) return;
                if (opener.current?.isConnected) opener.current.focus({ preventScroll: true });
              }}
            >
              <AnimatedDiv
                data-testid={`${testId}-content-transition`}
                ref={(el) => {
                  panelRef.current = el;
                  attachWindow(el);
                }}
                tabIndex={-1}
                variants={contentMotion}
                initial="initial"
                animate="animate"
                exit="exit"
                className={cn(
                  "fixed z-50 flex flex-col rounded-lg border border-border bg-background shadow-xl outline-none",
                  panelClassName,
                )}
                style={floating.style}
              >
                {floating.resizeHandle}
                {header}
                <div className={cn("pt-3", padClassName, bodyClassName)}>{children}</div>
              </AnimatedDiv>
            </RDialog.Content>
          ) : null}
        </AnimatePresence>
      </RDialog.Portal>
    </RDialog.Root>
  );
}

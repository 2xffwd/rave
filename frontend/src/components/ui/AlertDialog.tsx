"use client";

import { useLayoutEffect, useMemo, useRef, type ReactNode } from "react";
import { AlertDialog as RAlert } from "radix-ui";
import { AnimatePresence } from "framer-motion";
import { Loader2 } from "lucide-react";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import { createFadeSlideVariants, createScaleFadeVariants } from "@/lib/motion/variants";
import { useUiStore } from "@/stores/useUiStore";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";

/*
 * A question that needs an answer (role="alertdialog"): Cancel and one action.
 * Escape cancels; a click outside does nothing. For a question asked from code
 * (`if (!(await confirm({ message }))) return;`) use useConfirm(), re-exported
 * here; this is for one with its own state (a running job, extra content).
 */

export { useConfirm, confirmDialog, choose } from "@/components/shared/confirmStore";
export type { ConfirmOptions, ChooseOptions, ChoiceButton } from "@/components/shared/confirmStore";

/** The look of the alert's buttons, for actions passed in `actions`. */
export function alertButtonClass(kind: "cancel" | "primary" | "destructive" | "secondary"): string {
  return cn(
    "inline-flex items-center gap-2 rounded-lg px-4 py-2 text-sm font-medium disabled:opacity-60",
    kind === "cancel" && "text-muted-foreground hover:bg-accent hover:text-foreground",
    kind === "primary" && "bg-primary text-primary-foreground hover:bg-primary/90",
    kind === "destructive" && "bg-destructive text-destructive-foreground hover:bg-destructive/90",
    kind === "secondary" && "border border-border hover:bg-accent",
  );
}

export interface AlertDialogProps {
  /** Shown when true (default). */
  open?: boolean;
  /** Cancel, Escape (not while pending). */
  onCancel: () => void;
  title: ReactNode;
  description?: ReactNode;
  /** More content between the description and the buttons. */
  children?: ReactNode;
  /** The action; the dialog stays open until the caller closes it (so it can show `pending`). */
  onConfirm?: () => void;
  /** Name the action ("Delete", "Discard"); default "OK". */
  confirmLabel?: ReactNode;
  cancelLabel?: ReactNode;
  /** A red action, and focus starts on Cancel. */
  destructive?: boolean;
  /** A job runs: buttons off, Escape ignored, a spinner on the action (and pendingLabel). */
  pending?: boolean;
  pendingLabel?: ReactNode;
  confirmDisabled?: boolean;
  /** Buttons instead of the single action (see alertButtonClass); Cancel stays first. */
  actions?: ReactNode;
  /** data-testid of the panel. */
  testId?: string;
  /** z-index and width overrides. */
  className?: string;
}

export function AlertDialog({
  open = true,
  onCancel,
  title,
  description,
  children,
  onConfirm,
  confirmLabel,
  cancelLabel,
  destructive,
  pending,
  pendingLabel,
  confirmDisabled,
  actions,
  testId,
  className,
}: AlertDialogProps) {
  const tc = useTranslations("common");
  const mode = useUiStore((s) => s.effectiveAnimationMode);
  const overlayMotion = useMemo(() => createFadeSlideVariants(mode, "y"), [mode]);
  const contentMotion = useMemo(() => createScaleFadeVariants(mode), [mode]);
  const main = useRef<HTMLButtonElement>(null);
  // The element focused before opening gets focus back (Radix would give it
  // to a Dialog.Trigger, which these dialogs don't use). Layout effect: it runs
  // before Radix moves focus in.
  const opener = useRef<HTMLElement | null>(null);
  useLayoutEffect(() => {
    if (open) opener.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  }, [open]);

  return (
    <RAlert.Root open={open} onOpenChange={(o) => !o && !pending && onCancel()}>
      <RAlert.Portal forceMount>
        <AnimatePresence>
          {open ? (
            <RAlert.Overlay asChild forceMount key="overlay">
              <AnimatedDiv
                data-testid="alert-dialog-overlay-transition"
                variants={overlayMotion}
                initial="initial"
                animate="animate"
                exit="exit"
                className="fixed inset-0 z-50 bg-black/40"
              />
            </RAlert.Overlay>
          ) : null}
          {open ? (
            <RAlert.Content
              asChild
              forceMount
              key="content"
              aria-modal="true"
              {...(description ? {} : { "aria-describedby": undefined })}
              onOpenAutoFocus={(e) => {
                // A harmless question starts on its action (Enter says yes),
                // a destructive one on Cancel (Radix's own default).
                if (destructive || actions || !main.current) return;
                e.preventDefault();
                main.current.focus();
              }}
              onCloseAutoFocus={(e) => {
                e.preventDefault();
                if (opener.current?.isConnected) opener.current.focus({ preventScroll: true });
              }}
              onEscapeKeyDown={(e) => {
                if (pending) e.preventDefault();
              }}
            >
              <AnimatedDiv
                data-testid={testId}
                variants={contentMotion}
                initial="initial"
                animate="animate"
                exit="exit"
                className={cn(
                  "fixed left-1/2 top-1/2 z-50 w-[calc(100%-2rem)] max-w-md -translate-x-1/2 -translate-y-1/2 rounded-xl border border-border bg-background p-6 text-foreground shadow-2xl",
                  className,
                )}
              >
                <RAlert.Title className="text-base font-semibold">{title}</RAlert.Title>
                {description ? (
                  <RAlert.Description className="mt-2 whitespace-pre-line text-sm text-muted-foreground">
                    {description}
                  </RAlert.Description>
                ) : null}
                {children ? <div className="mt-3">{children}</div> : null}
                <div className="mt-6 flex flex-wrap justify-end gap-3">
                  <RAlert.Cancel asChild>
                    <button type="button" disabled={pending} className={alertButtonClass("cancel")}>
                      {cancelLabel ?? tc("cancel")}
                    </button>
                  </RAlert.Cancel>
                  {actions ??
                    (onConfirm ? (
                      // Not RAlert.Action: that would close at once, before `pending` shows.
                      <button
                        ref={main}
                        type="button"
                        onClick={onConfirm}
                        disabled={pending || confirmDisabled}
                        aria-busy={pending || undefined}
                        data-destructive={destructive ? "" : undefined}
                        className={alertButtonClass(destructive ? "destructive" : "primary")}
                      >
                        {pending ? <Loader2 className="size-4 animate-spin" aria-hidden /> : null}
                        {pending && pendingLabel ? pendingLabel : (confirmLabel ?? tc("ok"))}
                      </button>
                    ) : null)}
                </div>
              </AnimatedDiv>
            </RAlert.Content>
          ) : null}
        </AnimatePresence>
      </RAlert.Portal>
    </RAlert.Root>
  );
}

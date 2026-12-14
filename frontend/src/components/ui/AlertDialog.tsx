"use client";

import { useEffect, useInsertionEffect, useLayoutEffect, useMemo, useRef, type ReactNode, type RefObject } from "react";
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
  /**
   * Where focus starts: the action (default for a harmless one) or Cancel
   * (default when destructive, and with `actions`; "confirm" there is the last of them).
   */
  initialFocus?: "cancel" | "confirm";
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
  /** A click outside cancels too (not while pending); by default it does nothing. */
  dismissOnOutside?: boolean;
  /**
   * Which question it shows, for a queue of them in one open dialog: a new key
   * puts focus where a newly opened one would start; focus goes back to the
   * opener only when the last one is answered.
   */
  contentKey?: React.Key;
  /** Where focus goes after closing when the opener has gone meanwhile (a Save button the answer hides). */
  fallbackFocus?: RefObject<HTMLElement | null>;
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
  initialFocus,
  pending,
  pendingLabel,
  confirmDisabled,
  actions,
  testId,
  className,
  dismissOnOutside,
  contentKey,
  fallbackFocus,
}: AlertDialogProps) {
  const tc = useTranslations("common");
  const mode = useUiStore((s) => s.effectiveAnimationMode);
  const overlayMotion = useMemo(() => createFadeSlideVariants(mode, "y"), [mode]);
  const contentMotion = useMemo(() => createScaleFadeVariants(mode), [mode]);
  const main = useRef<HTMLButtonElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const buttons = useRef<HTMLDivElement>(null);
  // The element focused before opening gets focus back (Radix would give it
  // to a Dialog.Trigger, which these dialogs don't use). An insertion effect:
  // it runs before the panel is in the page, so before Radix or a field's
  // autoFocus moves focus in (also when an always-rendered dialog opens).
  const opener = useRef<HTMLElement | null>(null);
  useInsertionEffect(() => {
    if (open) opener.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
  }, [open]);

  // A harmless question starts on its action (Enter says yes), a destructive
  // one on Cancel; with both off (pending), the panel.
  const focusStart = () => {
    const startOnCancel = (initialFocus ?? (destructive || actions ? "cancel" : "confirm")) === "cancel";
    const usable = (b: HTMLButtonElement | null) => (b && !b.disabled ? b : null);
    const lastAction = () => {
      const all = buttons.current?.querySelectorAll<HTMLButtonElement>("button:not([disabled])");
      return all && all.length > 1 ? all[all.length - 1] : null;
    };
    const target = startOnCancel
      ? (usable(cancel.current) ?? panel.current?.querySelector<HTMLElement>("button:not([disabled])"))
      : (usable(main.current) ?? (actions ? lastAction() : null) ?? usable(cancel.current));
    (target ?? panel.current)?.focus({ preventScroll: true });
  };
  const focusStartRef = useRef(focusStart);
  useLayoutEffect(() => {
    focusStartRef.current = focusStart;
  });
  // The next question of a queue (contentKey) starts where a new one would.
  const shownKey = useRef(contentKey);
  useEffect(() => {
    if (!open) return;
    if (shownKey.current !== contentKey && panel.current) focusStartRef.current();
    shownKey.current = contentKey;
  }, [open, contentKey]);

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
                onClick={dismissOnOutside ? () => !pending && onCancel() : undefined}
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
                e.preventDefault();
                focusStart();
              }}
              onCloseAutoFocus={(e) => {
                e.preventDefault();
                // Not when what closed it put focus somewhere on purpose.
                const active = document.activeElement;
                if (active && active !== document.body && !panel.current?.contains(active)) return;
                const back = opener.current?.isConnected ? opener.current : fallbackFocus?.current;
                back?.focus({ preventScroll: true });
              }}
              onEscapeKeyDown={(e) => {
                // The question's Escape only (not the page's shortcuts too).
                e.stopPropagation();
                if (pending) e.preventDefault();
              }}
            >
              <AnimatedDiv
                ref={panel}
                tabIndex={-1}
                data-testid={testId}
                variants={contentMotion}
                initial="initial"
                animate="animate"
                exit="exit"
                className={cn(
                  "fixed left-1/2 top-1/2 z-50 w-[calc(100%-2rem)] outline-none max-w-md -translate-x-1/2 -translate-y-1/2 rounded-xl border border-border bg-background p-6 text-foreground shadow-2xl",
                  className,
                )}
              >
                <RAlert.Title className="break-words text-base font-semibold">{title}</RAlert.Title>
                {description ? (
                  <RAlert.Description className="mt-2 whitespace-pre-line break-words text-sm text-muted-foreground">
                    {description}
                  </RAlert.Description>
                ) : null}
                {children ? <div className="mt-3">{children}</div> : null}
                <div ref={buttons} className="mt-6 flex flex-wrap justify-end gap-3">
                  <RAlert.Cancel asChild>
                    <button ref={cancel} type="button" disabled={pending} className={alertButtonClass("cancel")}>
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

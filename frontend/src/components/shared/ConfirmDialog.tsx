"use client";

import { useLayoutEffect, useMemo, useRef } from "react";
import { AlertDialog } from "radix-ui";
import { AnimatePresence } from "framer-motion";
import { createFadeSlideVariants, createScaleFadeVariants } from "@/lib/motion/variants";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import { useUiStore } from "@/stores/useUiStore";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { answer, useConfirmStore, type Request } from "./confirmStore";

export { cancelAllConfirms, choose, confirmDialog, useConfirm } from "./confirmStore";
export type { ChoiceButton, ChooseOptions, ConfirmOptions } from "./confirmStore";

/** Shows the questions asked with confirmDialog/choose; mounted once at the app's root. */
export function ConfirmDialogHost() {
  const current = useConfirmStore((s) => s.queue[0] ?? null);
  return (
    <AlertDialog.Root open={current !== null} onOpenChange={(open) => !open && current && answer(current.id, null)}>
      <AlertDialog.Portal>
        {/* "wait": the next question waits until the last one has gone. */}
        <AnimatePresence mode="wait">{current ? <ConfirmContent key={current.id} request={current} /> : null}</AnimatePresence>
      </AlertDialog.Portal>
    </AlertDialog.Root>
  );
}

function ConfirmContent({ request }: { request: Request }) {
  const tc = useTranslations("common");
  const { title, message, choices, cancelLabel } = request.options;
  const effectiveAnimationMode = useUiStore((s) => s.effectiveAnimationMode);
  const overlayMotionProps = useMemo(() => createFadeSlideVariants(effectiveAnimationMode, "y"), [effectiveAnimationMode]);
  const contentMotionProps = useMemo(() => createScaleFadeVariants(effectiveAnimationMode), [effectiveAnimationMode]);
  const main = useRef<HTMLButtonElement>(null);
  // Focus goes back to where it was when the question was asked (Radix would
  // give it to a Dialog.Trigger, which there isn't).
  const opener = useRef<HTMLElement | null>(null);
  useLayoutEffect(() => {
    if (document.activeElement instanceof HTMLElement) opener.current = document.activeElement;
  }, []);
  // A harmless question starts on its main button (Enter says yes); one with a
  // red button starts on Cancel, as AlertDialog does by itself.
  const startOnMain = !choices.some((c) => c.destructive);

  return (
    <>
      <AlertDialog.Overlay asChild>
        <AnimatedDiv
          data-testid="confirm-dialog-overlay-transition"
          variants={overlayMotionProps}
          initial="initial"
          animate="animate"
          exit="exit"
          className="fixed inset-0 z-50 bg-black/40"
          onClick={() => answer(request.id, null)}
        />
      </AlertDialog.Overlay>
      <AlertDialog.Content
        asChild
        onOpenAutoFocus={(e) => {
          if (!startOnMain) return;
          e.preventDefault();
          main.current?.focus();
        }}
        onCloseAutoFocus={(e) => {
          e.preventDefault();
          if (opener.current?.isConnected) opener.current.focus({ preventScroll: true });
        }}
        aria-modal="true"
        {...(title ? {} : { "aria-describedby": undefined })}
      >
        <AnimatedDiv
          data-testid="confirm-dialog-content-transition"
          variants={contentMotionProps}
          initial="initial"
          animate="animate"
          exit="exit"
          className="fixed left-1/2 top-1/2 z-50 w-[calc(100%-2rem)] max-w-md -translate-x-1/2 -translate-y-1/2 rounded-xl border border-border bg-background p-6 shadow-2xl"
        >
          {title ? (
            <>
              <AlertDialog.Title className="text-base font-semibold">{title}</AlertDialog.Title>
              <AlertDialog.Description className="mt-2 whitespace-pre-line text-sm text-muted-foreground">
                {message}
              </AlertDialog.Description>
            </>
          ) : (
            <AlertDialog.Title className="whitespace-pre-line text-sm font-medium">{message}</AlertDialog.Title>
          )}
          <div className="mt-6 flex flex-wrap justify-end gap-3">
            <AlertDialog.Cancel asChild>
              <button
                type="button"
                className="rounded-lg px-4 py-2 text-sm font-medium text-muted-foreground hover:bg-accent hover:text-foreground"
              >
                {cancelLabel ?? tc("cancel")}
              </button>
            </AlertDialog.Cancel>
            {choices.map((c, i) => {
              const last = i === choices.length - 1;
              return (
                <button
                  key={i}
                  ref={last ? main : undefined}
                  type="button"
                  data-destructive={c.destructive ? "" : undefined}
                  onClick={() => answer(request.id, c.value)}
                  className={cn(
                    "rounded-lg px-4 py-2 text-sm font-medium",
                    c.destructive
                      ? "bg-destructive text-destructive-foreground hover:bg-destructive/90"
                      : last
                        ? "bg-primary text-primary-foreground hover:bg-primary/90"
                        : "border border-border hover:bg-accent",
                  )}
                >
                  {c.label || tc("ok")}
                </button>
              );
            })}
          </div>
        </AnimatedDiv>
      </AlertDialog.Content>
    </>
  );
}

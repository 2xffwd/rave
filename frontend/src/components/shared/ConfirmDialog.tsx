"use client";

import { AlertDialog, alertButtonClass } from "@/components/ui/AlertDialog";
import { useTranslations } from "@/lib/i18n";
import { answer, useConfirmStore } from "./confirmStore";

export { cancelAllConfirms, choose, confirmDialog, useConfirm } from "./confirmStore";
export type { ChoiceButton, ChooseOptions, ConfirmOptions } from "./confirmStore";

/**
 * Shows the questions asked with confirmDialog/choose, one at a time in the
 * order asked; mounted once at the app's root. The shared AlertDialog: a
 * harmless question starts on its main button (Enter says yes), one with a red
 * button on Cancel; Cancel, Escape and a click outside answer null.
 */
export function ConfirmDialogHost() {
  const tc = useTranslations("common");
  const current = useConfirmStore((s) => s.queue[0] ?? null);
  const options = current?.options;
  const choices = options?.choices ?? [];
  const cancel = () => current && answer(current.id, null);

  return (
    <AlertDialog
      open={current !== null}
      contentKey={current?.id}
      onCancel={cancel}
      dismissOnOutside
      // Without a title the question is the heading.
      title={
        options?.title ?? <span className="whitespace-pre-line text-sm font-medium">{options?.message}</span>
      }
      description={options?.title ? options.message : undefined}
      cancelLabel={options?.cancelLabel}
      initialFocus={choices.some((c) => c.destructive) ? "cancel" : "confirm"}
      testId="confirm-dialog-content-transition"
      actions={choices.map((c, i) => (
        <button
          key={i}
          type="button"
          data-destructive={c.destructive ? "" : undefined}
          onClick={() => current && answer(current.id, c.value)}
          className={alertButtonClass(c.destructive ? "destructive" : i === choices.length - 1 ? "primary" : "secondary")}
        >
          {c.label || tc("ok")}
        </button>
      ))}
    />
  );
}

"use client";

import type { ReactNode } from "react";
import { Loader2 } from "lucide-react";
import { cn } from "@/lib/utils";
import { useTranslations } from "@/lib/i18n";

/**
 * The building blocks every settings tab uses, so they all look alike:
 *
 *   SettingsPage     the tab: title, description, optional actions, sections
 *   SettingsSection  a heading with a card of rows (or free content)
 *   SettingsRow      label and description on the left, the control on the right
 *                    (wrapped below it when there is no room); its id is what
 *                    search scrolls to
 */

export function SettingsPage({
  title,
  description,
  actions,
  children,
}: {
  title: string;
  description?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="w-full max-w-3xl space-y-8">
      <header className="flex flex-wrap items-start justify-between gap-3">
        <div className="min-w-0 flex-1">
          {/* On phones the header above the page already names the tab. */}
          <h2 className="text-lg font-semibold max-md:sr-only">{title}</h2>
          {description && <p className="mt-1 text-sm text-muted-foreground">{description}</p>}
        </div>
        {actions && <div className="flex flex-wrap items-center gap-2">{actions}</div>}
      </header>
      {children}
    </div>
  );
}

export function SettingsSection({
  id,
  title,
  description,
  actions,
  card = true,
  children,
}: {
  id?: string;
  title?: string;
  description?: ReactNode;
  actions?: ReactNode;
  /** Put the children in a bordered card with dividers (rows); false for free content. */
  card?: boolean;
  children: ReactNode;
}) {
  return (
    <section id={id} className="scroll-mt-6 space-y-3">
      {(title || actions) && (
        // Actions sit at the top, level with the title (as in the page's own
        // header): aligned to the bottom, a demo note under a locked button
        // pushed the title down beside the note.
        <div className="flex flex-wrap items-start justify-between gap-3">
          <div className="flex min-h-8 min-w-0 flex-1 flex-col justify-center">
            {title && <h3 className="text-sm font-semibold">{title}</h3>}
            {description && <p className="mt-0.5 text-xs text-muted-foreground">{description}</p>}
          </div>
          {actions && <div className="flex flex-wrap items-center gap-2">{actions}</div>}
        </div>
      )}
      {card ? <SettingsCard>{children}</SettingsCard> : children}
    </section>
  );
}

export function SettingsCard({ className, children }: { className?: string; children: ReactNode }) {
  return <div className={cn("divide-y divide-border rounded-lg border border-border bg-card/40", className)}>{children}</div>;
}

export function SettingsRow({
  id,
  label,
  description,
  children,
  className,
}: {
  id?: string;
  label: ReactNode;
  description?: ReactNode;
  children?: ReactNode;
  className?: string;
}) {
  return (
    <div
      id={id}
      className={cn(
        "flex scroll-mt-6 flex-wrap items-center justify-between gap-x-6 gap-y-3 p-4",
        className,
      )}
    >
      <div className="min-w-48 flex-1 basis-48">
        <div className="text-sm font-medium">{label}</div>
        {description && <p className="mt-0.5 text-xs text-muted-foreground">{description}</p>}
      </div>
      {/* Beside the label when it fits, else wrapped below it. */}
      {children !== undefined && <div className="max-w-full shrink-0">{children}</div>}
    </div>
  );
}

/** A row whose content goes below the label at every width (lists, forms). */
export function SettingsBlock({
  id,
  label,
  description,
  children,
}: {
  id?: string;
  label?: ReactNode;
  description?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div id={id} className="scroll-mt-6 space-y-3 p-4">
      {label && (
        <div>
          <div className="text-sm font-medium">{label}</div>
          {description && <p className="mt-0.5 text-xs text-muted-foreground">{description}</p>}
        </div>
      )}
      {children}
    </div>
  );
}

export function SegmentedControl<T extends string>({
  value,
  options,
  onChange,
  ariaLabel,
}: {
  value: T;
  options: { value: T; label: string; icon?: ReactNode }[];
  onChange: (value: T) => void;
  ariaLabel?: string;
}) {
  return (
    <div role="group" aria-label={ariaLabel} className="inline-flex max-w-full flex-wrap rounded-lg border border-border bg-muted/50 p-0.5">
      {options.map((opt) => (
        <button
          key={opt.value}
          type="button"
          aria-pressed={value === opt.value}
          onClick={() => onChange(opt.value)}
          className={cn(
            "flex items-center gap-1.5 whitespace-nowrap rounded-md px-3 py-1.5 text-xs font-medium transition-colors",
            value === opt.value ? "bg-background text-foreground shadow-sm" : "text-muted-foreground hover:text-foreground",
          )}
        >
          {opt.icon}
          {opt.label}
        </button>
      ))}
    </div>
  );
}

export const selectClass =
  "max-w-full rounded-md border border-border bg-background px-2 py-1.5 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50";

export const inputClass =
  "w-full rounded-md border border-border bg-background px-3 py-2 text-sm focus:outline-none focus:ring-2 focus:ring-primary/50";

export const fieldLabelClass = "mb-1 block text-xs font-medium text-muted-foreground";

/** A small check box drawn like the rest of the app (lists of choices). */
export function CheckRow({
  checked,
  disabled,
  onChange,
  children,
  hint,
}: {
  checked: boolean;
  disabled?: boolean;
  onChange: () => void;
  children: ReactNode;
  hint?: ReactNode;
}) {
  return (
    <button
      type="button"
      role="checkbox"
      aria-checked={checked}
      disabled={disabled}
      onClick={onChange}
      className={cn(
        "flex w-full items-center gap-3 py-2 text-left text-sm transition-colors",
        disabled ? "cursor-not-allowed opacity-50" : "cursor-pointer",
      )}
    >
      <span
        className={cn(
          "flex size-4 shrink-0 items-center justify-center rounded border transition-colors",
          checked ? "border-primary bg-primary text-primary-foreground" : "border-muted-foreground/40 bg-transparent",
          !disabled && !checked && "hover:border-primary",
        )}
      >
        {checked && (
          <svg className="size-3" viewBox="0 0 12 12" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
            <path d="M2.5 6l2.5 2.5 4.5-5" />
          </svg>
        )}
      </span>
      {/* The hint under the label, so a long one never runs over it on a narrow screen. */}
      <span className="min-w-0 flex-1">
        <span className="block">{children}</span>
        {hint && <span className="mt-0.5 block text-xs text-muted-foreground">{hint}</span>}
      </span>
    </button>
  );
}

export function SettingsLoading({ label }: { label: string }) {
  return (
    <div className="flex items-center gap-2 py-2 text-sm text-muted-foreground">
      <Loader2 className="size-4 animate-spin" />
      {label}
    </div>
  );
}

/** "Reset to defaults" at the foot of a tab: resets that tab's settings. */
export function ResetButton({ onClick }: { onClick: () => void }) {
  const t = useTranslations("common");
  return (
    <button
      type="button"
      onClick={onClick}
      className="text-sm text-muted-foreground underline-offset-4 hover:text-foreground hover:underline"
    >
      {t("resetToDefaults")}
    </button>
  );
}

/** Coloured status pill (Active, Off, ...). */
export function StatusBadge({ tone, children }: { tone: "ok" | "warn" | "error" | "muted"; children: ReactNode }) {
  return (
    <span
      className={cn(
        "inline-flex shrink-0 items-center rounded-full px-2 py-0.5 text-xs font-medium",
        tone === "ok" && "bg-green-500/10 text-green-700 dark:text-green-400",
        tone === "warn" && "bg-amber-500/10 text-amber-700 dark:text-amber-400",
        tone === "error" && "bg-destructive/10 text-destructive",
        tone === "muted" && "bg-muted text-muted-foreground",
      )}
    >
      {children}
    </span>
  );
}

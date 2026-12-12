"use client";

import { createContext, useContext, useEffect, useId, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { Popover } from "radix-ui";
import { Check, Plus } from "lucide-react";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { TaskPatch } from "@/types/task";

/** The task panel's small popovers: a searchable picker and a menu (docs/tasks.md "The task panel"). */

/** A property of the open card as a chip (assignees, labels, due date...). */
export const CHIP_CLASS = "inline-flex max-w-full min-h-7 items-center gap-1 rounded-full border border-border bg-background px-2 py-0.5 text-xs text-foreground";
/** A chip that opens its picker. */
export const CHIP_BUTTON = `${CHIP_CLASS} transition-colors hover:bg-accent focus-visible:outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50`;

/** The card properties with a picker of their own, opened from their chip, from + Add or by a key. */
export type PropertyKey = "assignees" | "labels" | "milestone" | "due" | "priority" | "links";

/**
 * How the open card saves a change (each one at once): `save` sends the
 * change, and with `undo` offers to take it back; `offerUndo` offers that
 * for changes already sent (several picks in a picker, offered as one).
 */
export interface CardSave {
  save: (patch: TaskPatch, undo?: TaskPatch) => void;
  /**
   * A change to send back, or what undoes it (a move back to the card's
   * column). `saved`: what the user changed; Undo does nothing (and says so)
   * once the card no longer shows it.
   */
  offerUndo: (undo: TaskPatch | (() => void), saved?: TaskPatch) => void;
}

const CardSaveContext = createContext<CardSave | null>(null);
export const CardSaveProvider = CardSaveContext.Provider;

export function useCardSave(): CardSave {
  const ctx = useContext(CardSaveContext);
  if (!ctx) throw new Error("useCardSave outside the task panel");
  return ctx;
}

/**
 * While a picker is open: what the property was when it opened. When it
 * closes having changed, Undo is offered once for all its picks (`undo`
 * from the value before and after; `saved`: the change as the user made it,
 * so Undo is skipped once the card no longer shows it).
 */
export function useUndoWhenClosed<T>(
  open: boolean,
  current: T,
  same: (a: T, b: T) => boolean,
  undo: (before: T, after: T) => TaskPatch,
  saved?: (before: T, after: T) => TaskPatch,
): void {
  const { offerUndo } = useCardSave();
  const latest = useRef({ current, same, undo, saved, offerUndo });
  const before = useRef<{ value: T } | null>(null);
  useEffect(() => {
    latest.current = { current, same, undo, saved, offerUndo };
  });
  useEffect(() => {
    const l = latest.current;
    if (open) {
      before.current = { value: l.current };
    } else if (before.current) {
      const was = before.current.value;
      before.current = null;
      if (!l.same(was, l.current)) l.offerUndo(l.undo(was, l.current), l.saved?.(was, l.current));
    }
  }, [open]);
}

/** The ids in `a` that are not in `b`. */
export function idsMissing(a: readonly string[], b: readonly string[]): string[] {
  return a.filter((x) => !b.includes(x));
}

/** Two lists of ids with the same members. */
export function sameIds(a: readonly string[], b: readonly string[]): boolean {
  return a.length === b.length && a.every((x) => b.includes(x));
}

const CONTENT_CLASS = "z-[60] rounded-lg border border-border bg-background p-1 text-sm shadow-lg";

/** A popover under its trigger (a chip or a button), opened and closed by its owner. */
export function PanelPopover({
  open,
  onOpenChange,
  trigger,
  children,
  className,
  label,
  align = "start",
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  trigger: ReactNode;
  children: ReactNode;
  className?: string;
  /** The popover's name for screen readers. */
  label: string;
  align?: "start" | "center" | "end";
}) {
  return (
    <Popover.Root open={open} onOpenChange={onOpenChange}>
      <Popover.Trigger asChild>{trigger}</Popover.Trigger>
      <Popover.Portal>
        <Popover.Content
          side="bottom"
          align={align}
          sideOffset={6}
          collisionPadding={8}
          aria-label={label}
          className={cn(CONTENT_CLASS, "w-72 max-w-[calc(100vw-1rem)]", className)}
          // The panel's own keys (e, c, a...) are not for what is typed here.
          onKeyDown={(e) => e.stopPropagation()}
        >
          {children}
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}

export interface PickerItem {
  id: string;
  label: string;
  /** Searched too, shown in smaller text (a Matrix ID, a date). */
  hint?: string;
  /** Shown before the label (an avatar, a colour). */
  leading?: ReactNode;
  disabled?: boolean;
}

/** Options shown at once; typing narrows a long list (a large board's members). */
const SHOWN = 100;

/**
 * A text field that filters a list of options below it (a combobox): the
 * arrow keys move, Enter picks, a click picks. With `multiple` each pick
 * toggles; otherwise picking calls `onToggle` once. `onCreate` adds an
 * option to make a new one of the text typed (a label).
 */
export function SearchPicker({
  label,
  placeholder,
  items,
  selected,
  multiple,
  onToggle,
  onCreate,
  createLabel,
  empty,
  testId,
}: {
  label: string;
  placeholder?: string;
  items: PickerItem[];
  selected: ReadonlySet<string>;
  multiple?: boolean;
  onToggle: (id: string) => void;
  onCreate?: (text: string) => void;
  createLabel?: (text: string) => string;
  /** Said when there is nothing to pick at all. */
  empty?: string;
  testId?: string;
}) {
  const t = useTranslations("tasks.panel");
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const listId = useId();
  const q = query.trim().toLowerCase();
  const matches = useMemo(
    () => (q ? items.filter((i) => i.label.toLowerCase().includes(q) || (i.hint ?? "").toLowerCase().includes(q)) : items),
    [items, q],
  );
  const shown = matches.slice(0, SHOWN);
  const canCreate = !!onCreate && q !== "" && !items.some((i) => i.label.trim().toLowerCase() === q);
  const count = shown.length + (canCreate ? 1 : 0);
  const at = Math.min(active, Math.max(0, count - 1));
  const optionId = (i: number) => `${listId}-o${i}`;

  const pick = (i: number) => {
    if (i < shown.length) {
      const item = shown[i];
      if (!item.disabled) onToggle(item.id);
    } else if (canCreate) {
      onCreate?.(query.trim());
      setQuery("");
    }
  };

  const onKey = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (count === 0) return;
      const next = e.key === "ArrowDown" ? (at + 1) % count : (at - 1 + count) % count;
      setActive(next);
      document.getElementById(optionId(next))?.scrollIntoView?.({ block: "nearest" });
    } else if (e.key === "Enter") {
      e.preventDefault();
      if (count > 0) pick(at);
    }
  };

  return (
    <div className="flex flex-col gap-1" data-testid={testId}>
      <input
        role="combobox"
        aria-label={label}
        aria-expanded
        aria-controls={listId}
        aria-autocomplete="list"
        aria-activedescendant={count > 0 ? optionId(at) : undefined}
        placeholder={placeholder ?? t("search")}
        value={query}
        autoFocus
        onChange={(e) => {
          setQuery(e.target.value);
          setActive(0);
        }}
        onKeyDown={onKey}
        className="h-8 w-full rounded-md border border-input bg-background px-2 text-sm outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 dark:bg-input/30"
      />
      <ul id={listId} role="listbox" aria-label={label} aria-multiselectable={multiple || undefined} className="max-h-64 overflow-y-auto">
        {shown.map((item, i) => {
          const on = selected.has(item.id);
          return (
            <li
              key={item.id}
              id={optionId(i)}
              role="option"
              aria-selected={on}
              aria-disabled={item.disabled || undefined}
              onMouseDown={(e) => e.preventDefault()}
              onMouseEnter={() => setActive(i)}
              onClick={() => pick(i)}
              className={cn(
                "flex cursor-pointer items-center gap-2 rounded px-2 py-1.5",
                i === at && "bg-accent",
                item.disabled && "cursor-default opacity-50",
              )}
            >
              <span className="flex size-4 shrink-0 items-center justify-center">{on && <Check className="size-4" aria-hidden />}</span>
              {item.leading}
              <span className="min-w-0 flex-1 truncate">{item.label}</span>
              {item.hint && <span className="max-w-[45%] shrink-0 truncate text-xs text-muted-foreground">{item.hint}</span>}
            </li>
          );
        })}
        {canCreate && (
          <li
            id={optionId(shown.length)}
            role="option"
            aria-selected={false}
            onMouseDown={(e) => e.preventDefault()}
            onMouseEnter={() => setActive(shown.length)}
            onClick={() => pick(shown.length)}
            className={cn("flex cursor-pointer items-center gap-2 rounded px-2 py-1.5", at === shown.length && "bg-accent")}
            data-testid="picker-create"
          >
            <Plus className="size-4 shrink-0" aria-hidden />
            <span className="min-w-0 flex-1 truncate">{createLabel ? createLabel(query.trim()) : query.trim()}</span>
          </li>
        )}
      </ul>
      {count === 0 && <p className="px-2 py-1.5 text-xs text-muted-foreground">{items.length === 0 && empty ? empty : t("noMatch")}</p>}
      {matches.length > shown.length && <p className="px-2 py-1 text-xs text-muted-foreground">{t("narrow", { count: matches.length - shown.length })}</p>}
    </div>
  );
}

export interface MenuItem {
  key: string;
  label: string;
  icon?: ReactNode;
  onSelect: () => void;
  disabled?: boolean;
  destructive?: boolean;
  /** A choice of several (a status, a priority): the current one is checked. */
  checked?: boolean;
  testId?: string;
}

/** A menu of buttons in a popover: the arrow keys move between them, Escape closes it. */
export function MenuPopover({
  open,
  onOpenChange,
  trigger,
  label,
  items,
  align = "start",
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  trigger: ReactNode;
  label: string;
  items: MenuItem[];
  align?: "start" | "center" | "end";
}) {
  const radio = items.some((i) => i.checked !== undefined);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const picked = useRef(false);
  const onKey = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp" && e.key !== "Home" && e.key !== "End") return;
    const list = Array.from(e.currentTarget.querySelectorAll<HTMLButtonElement>("[data-menu-item]")).filter((b) => !b.disabled);
    if (list.length === 0) return;
    e.preventDefault();
    const i = list.indexOf(document.activeElement as HTMLButtonElement);
    const next = e.key === "Home" ? 0 : e.key === "End" ? list.length - 1 : e.key === "ArrowDown" ? (i + 1) % list.length : (i <= 0 ? list.length : i) - 1;
    list[next]?.focus();
  };
  return (
    <Popover.Root open={open} onOpenChange={onOpenChange}>
      <Popover.Trigger asChild ref={triggerRef} aria-haspopup="menu">
        {trigger}
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content
          side="bottom"
          align={align}
          sideOffset={6}
          collisionPadding={8}
          className={cn(CONTENT_CLASS, "min-w-44")}
          onCloseAutoFocus={(e) => {
            // A pick may open another popover (+ Add → Labels), which keeps the focus.
            if (!picked.current) return;
            picked.current = false;
            e.preventDefault();
            requestAnimationFrame(() => {
              if (document.activeElement === document.body) triggerRef.current?.focus();
            });
          }}
          onKeyDown={(e) => {
            e.stopPropagation();
            onKey(e);
          }}
        >
          <div role="menu" aria-label={label}>
            {items.map((item) => (
              <button
                key={item.key}
                type="button"
                role={radio ? "menuitemradio" : "menuitem"}
                aria-checked={radio ? !!item.checked : undefined}
                data-menu-item
                disabled={item.disabled}
                data-testid={item.testId}
                onClick={() => {
                  picked.current = true;
                  onOpenChange(false);
                  item.onSelect();
                }}
                className={cn(
                  "flex w-full items-center gap-2 rounded px-2 py-1.5 text-left transition-colors hover:bg-accent focus-visible:bg-accent focus-visible:outline-none disabled:pointer-events-none disabled:opacity-40",
                  item.destructive && "text-destructive",
                )}
              >
                {radio && <span className="flex size-4 shrink-0 items-center justify-center">{item.checked && <Check className="size-4" aria-hidden />}</span>}
                {item.icon}
                <span className="min-w-0 flex-1 truncate">{item.label}</span>
              </button>
            ))}
          </div>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}

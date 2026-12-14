"use client";

import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { badgeText } from "@/lib/unreadBadge";
import { cn } from "@/lib/utils";
import { useLongPress } from "@/hooks/useLongPress";
import { useMenuKeyboard } from "@/hooks/useMenuKeyboard";
import { useTranslations } from "@/lib/i18n";
import { AlertDialog } from "@/components/ui/AlertDialog";

/**
 * The unread count on a navigation icon (the rail's, the phone's bottom bar's):
 * a small accent pill at the icon's top right, "99+" above 99, nothing at 0.
 * Hidden from screen readers: the button's label says the count
 * (`navUnreadLabel`). `className` sets the ring, the colour of the bar behind.
 */
export function NavBadge({ count, className }: { count: number; className?: string }) {
  if (count <= 0) return null;
  return (
    <span
      aria-hidden
      data-nav-badge
      className={cn(
        "pointer-events-none absolute -right-1.5 -top-1 h-[18px] min-w-[18px] rounded-full bg-primary px-1 text-center text-[10px] font-semibold leading-[18px] tabular-nums text-primary-foreground ring-2 ring-sidebar",
        className,
      )}
    >
      {badgeText(count)}
    </span>
  );
}

/** "Mail, 12 unread" (or just "Mail" at 0): a navigation button's label with its badge. */
export function useNavUnreadLabel(): (label: string, count: number) => string {
  const t = useTranslations("nav");
  return useCallback((label: string, count: number) => (count > 0 ? t("unreadLabel", { label, count }) : label), [t]);
}

/** An entry of a navigation icon's menu. */
export interface NavMenuItem {
  key: string;
  label: string;
  icon?: ReactNode;
  disabled?: boolean;
  /** One of a choice (a radio item): whether it is the one chosen. */
  checked?: boolean;
  onSelect: () => void;
}

/** Props a navigation button spreads to open its menu. */
export interface NavMenuTriggerProps {
  "aria-haspopup"?: "menu";
  "aria-keyshortcuts"?: string;
  onContextMenu?: (e: React.MouseEvent<HTMLElement>) => void;
  onKeyDown?: (e: React.KeyboardEvent<HTMLElement>) => void;
  onPointerDown?: (e: React.PointerEvent) => void;
  onPointerUp?: () => void;
  onPointerMove?: (e: React.PointerEvent) => void;
  onPointerCancel?: () => void;
}

/**
 * A navigation icon's own menu: opened by a right-click, a long press (touch),
 * or from the keyboard with the context-menu key or Shift+F10. The arrow keys
 * move in it, Escape closes it and gives the focus back to the icon.
 * `consumeLongPress()` in the button's click handler tells a click that ended a
 * long press (which must not also switch views).
 */
export function useNavItemMenu(items: NavMenuItem[] | undefined): {
  triggerProps: NavMenuTriggerProps;
  menu: ReactNode;
  consumeLongPress: () => boolean;
  /** Open the menu by an element (a button of its own, such as ⋮). */
  openAt: (el: HTMLElement) => void;
} {
  const [pos, setPos] = useState<{ x: number; y: number } | null>(null);
  const ref = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLElement | null>(null);
  const close = useCallback(() => {
    const hadFocus = !!ref.current?.contains(document.activeElement);
    setPos(null);
    if (hadFocus) trigger.current?.focus();
  }, []);
  useMenuKeyboard(ref, !!pos, close);
  const longPress = useLongPress((e) => {
    // The saved event's currentTarget is gone by now; the button is the target's.
    trigger.current = (e.target as HTMLElement | null)?.closest("button") ?? null;
    setPos({ x: e.clientX, y: e.clientY });
  });

  useEffect(() => {
    if (!pos) return;
    const onDown = (e: MouseEvent) => {
      if (ref.current && !ref.current.contains(e.target as Node)) setPos(null);
    };
    document.addEventListener("mousedown", onDown);
    return () => document.removeEventListener("mousedown", onDown);
  }, [pos]);

  const consumeLongPress = useCallback(() => {
    if (!longPress.triggered.current) return false;
    longPress.resetTriggered();
    return true;
  }, [longPress]);

  const openAtElement = (el: HTMLElement) => {
    trigger.current = el;
    const r = el.getBoundingClientRect();
    setPos({ x: r.right, y: r.top });
  };
  if (!items || items.length === 0) return { triggerProps: {}, menu: null, consumeLongPress, openAt: () => {} };

  const triggerProps: NavMenuTriggerProps = {
    "aria-haspopup": "menu",
    "aria-keyshortcuts": "Shift+F10",
    onContextMenu: (e) => {
      e.preventDefault();
      // From the keyboard (the context-menu key) a browser may give no position.
      if (e.clientX === 0 && e.clientY === 0) openAtElement(e.currentTarget);
      else {
        trigger.current = e.currentTarget;
        setPos({ x: e.clientX, y: e.clientY });
      }
    },
    onKeyDown: (e) => {
      if (e.key === "ContextMenu" || (e.shiftKey && e.key === "F10")) {
        e.preventDefault();
        openAtElement(e.currentTarget);
      }
    },
    ...longPress.handlers,
  };

  const width = 240;
  const height = items.length * 34 + 10;
  const menu =
    pos && typeof document !== "undefined"
      ? createPortal(
          <div
            ref={ref}
            role="menu"
            className="fixed z-50 min-w-[180px] max-w-[240px] rounded-md border border-border bg-popover py-1 text-popover-foreground shadow-md"
            style={{
              left: Math.max(4, Math.min(pos.x, window.innerWidth - width)),
              top: Math.max(4, Math.min(pos.y, window.innerHeight - height)),
            }}
          >
            {items.map((item) => (
              <button
                key={item.key}
                type="button"
                role={item.checked === undefined ? "menuitem" : "menuitemradio"}
                aria-checked={item.checked}
                data-menu-item
                disabled={item.disabled}
                onClick={() => {
                  close();
                  item.onSelect();
                }}
                className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent focus-visible:bg-accent focus-visible:outline-none active:bg-accent/70 disabled:pointer-events-none disabled:opacity-50"
              >
                {item.icon}
                {item.label}
              </button>
            ))}
          </div>,
          document.body,
        )
      : null;
  return { triggerProps, menu, consumeLongPress, openAt: openAtElement };
}

interface ConfirmReadDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: string;
  description: string;
  confirmLabel: string;
  pendingLabel: string;
  pending: boolean;
  onConfirm: () => void;
}

/**
 * Asks before marking everything read (mail or chats): what and how many; it
 * stays open, its buttons off, until the server is done.
 */
export function ConfirmReadDialog({ open, onOpenChange, title, description, confirmLabel, pendingLabel, pending, onConfirm }: ConfirmReadDialogProps) {
  return (
    <AlertDialog
      open={open}
      onCancel={() => onOpenChange(false)}
      title={title}
      description={description}
      confirmLabel={confirmLabel}
      pendingLabel={pendingLabel}
      pending={pending}
      initialFocus="cancel"
      onConfirm={() => !pending && onConfirm()}
    />
  );
}

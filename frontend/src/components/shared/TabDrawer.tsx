"use client";

import { useEffect, useState, type ReactNode } from "react";
import { Menu, Search, Settings } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Sheet } from "@/components/ui/Sheet";
import type { SettingsTabId } from "@/lib/settingsRegistry";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { useUiStore } from "@/stores/useUiStore";

/** Opens Settings, at `tab` when given (else where it opens anyway). */
export function openSettings(tab?: SettingsTabId) {
  const ui = useUiStore.getState();
  ui.setViewMode("settings");
  if (tab) ui.setSettingsTab(tab);
}

/** An entry in a tab's drawer: icon, label and an optional count. */
export function DrawerItem({
  icon,
  label,
  count,
  onClick,
}: {
  icon: ReactNode;
  label: string;
  count?: number;
  onClick: () => void;
}) {
  return (
    <Button variant="ghost" size="sm" className="h-10 w-full justify-start gap-2" onClick={onClick}>
      {icon}
      <span className="min-w-0 flex-1 truncate text-left">{label}</span>
      {count ? <span className="text-xs text-muted-foreground">{count}</span> : null}
    </Button>
  );
}

/**
 * "Search everything" at the top of a phone's menu (the rail's search button
 * is not there below `lg:`): opens the global search.
 */
export function SearchEverythingItem({ onDone, className }: { onDone?: () => void; className?: string }) {
  const tn = useTranslations("nav");
  return (
    <div className={className}>
      <DrawerItem
        icon={<Search className="size-4" />}
        label={tn("searchEverythingMenu")}
        onClick={() => {
          onDone?.();
          useUiStore.getState().setGlobalSearchOpen(true);
        }}
      />
    </div>
  );
}

/**
 * The ☰ at the top left of a tab where the nav rail is hidden (phones and the
 * compact desktop layout, below `lg:`), like Mail's folder drawer button. It
 * opens a drawer from the left with the tab's own entries (`children`, given
 * a `close`) and Settings at the bottom (at `settingsTab` when given). The
 * drawer closes on a tap outside it, Escape, or a choice.
 */
export function TabDrawer({
  title,
  settingsTab,
  className,
  children,
}: {
  title: string;
  settingsTab?: SettingsTabId;
  className?: string;
  children?: (close: () => void) => ReactNode;
}) {
  const t = useTranslations("shell");
  const tn = useTranslations("nav");
  const [open, setOpen] = useState(false);
  const close = () => setOpen(false);

  // Gone with the ☰ when the window grows to the nav rail's width (lg).
  useEffect(() => {
    if (!open || typeof window.matchMedia !== "function") return;
    const wide = window.matchMedia("(width >= 64rem)");
    const onChange = () => wide.matches && setOpen(false);
    wide.addEventListener?.("change", onChange);
    return () => wide.removeEventListener?.("change", onChange);
  }, [open]);

  // The shared Sheet from the left: focus moves in (to the first entry) and
  // back to ☰, Escape and a tap outside close it, the page behind stays put.
  const drawer = (
    <Sheet
      open={open}
      onClose={close}
      side="left"
      title={title}
      testId="tab-drawer"
      overlayTestId="tab-drawer-backdrop"
      overlayClassName="bg-black/50"
      className="shadow-xl"
    >
      {/* No heading: the tab's own header already names it (the sheet's title does here). */}
      <div className="min-h-0 flex-1 overflow-y-auto px-2 pt-3">
        <SearchEverythingItem onDone={close} className="mb-1 border-b border-sidebar-border pb-1" />
        {children?.(close)}
      </div>
      <div className="border-t border-sidebar-border p-2">
        <Button
          variant="ghost"
          size="sm"
          className="w-full justify-start gap-2 text-muted-foreground hover:text-foreground"
          onClick={() => {
            close();
            openSettings(settingsTab);
          }}
        >
          <Settings className="size-4" />
          {tn("settings")}
        </Button>
      </div>
    </Sheet>
  );

  return (
    <>
      <button
        type="button"
        aria-label={t("openMenu")}
        aria-expanded={open}
        aria-haspopup="dialog"
        onClick={() => setOpen(true)}
        className={cn(
          "flex size-11 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground active:bg-accent/70 lg:hidden",
          className,
        )}
      >
        <Menu className="size-6" />
      </button>
      {drawer}
    </>
  );
}

"use client";

import { useState } from "react";
import { Popover } from "radix-ui";
import { BellRing, Check } from "lucide-react";
import { cn } from "@/lib/utils";
import { FOLLOW_UP_DAYS } from "@/hooks/useFollowUps";
import { useTranslations } from "@/lib/i18n";

interface FollowUpMenuProps {
  /** The chosen days; null: no reminder. */
  days: number | null;
  onChange: (days: number | null) => void;
}

/**
 * Compose's "Remind me if no reply in N days": when nobody has replied by
 * then, the sent message comes back to the top of the inbox.
 */
export function FollowUpMenu({ days, onChange }: FollowUpMenuProps) {
  const t = useTranslations("followUp");
  const [open, setOpen] = useState(false);
  const label = days ? t("composeOn", { days }) : t("composeOff");

  const pick = (d: number | null) => {
    setOpen(false);
    onChange(d);
  };

  const item = "flex w-full items-center justify-between gap-2 rounded-md px-2 py-1.5 text-left text-sm hover:bg-accent";
  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <Popover.Trigger asChild>
        <button
          type="button"
          aria-label={label}
          title={label}
          className={cn(
            "inline-flex items-center gap-1 rounded-lg p-2 text-sm hover:bg-accent hover:text-foreground",
            days ? "text-primary" : "text-muted-foreground",
          )}
        >
          <BellRing className="size-4" />
          {days ? <span className="text-xs font-medium">{t("short", { days })}</span> : null}
        </button>
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content
          side="top"
          align="start"
          sideOffset={6}
          className="z-[60] w-64 rounded-lg border border-border bg-background p-1 shadow-lg"
        >
          <p className="px-2 py-1.5 text-xs font-medium text-muted-foreground">{t("remindIfNoReply")}</p>
          {FOLLOW_UP_DAYS.map((d) => (
            <button key={d} type="button" onClick={() => pick(d)} className={item}>
              <span>{t("inDays", { days: d })}</span>
              {days === d && <Check className="size-4 text-primary" />}
            </button>
          ))}
          <div className="my-1 border-t border-border" />
          <button type="button" onClick={() => pick(null)} className={item}>
            <span>{t("noReminder")}</span>
            {!days && <Check className="size-4 text-primary" />}
          </button>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}

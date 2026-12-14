"use client";

import { useState } from "react";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/Dialog";
import { useTranslations } from "@/lib/i18n";

interface GroupDialogProps {
  open: boolean;
  onClose: () => void;
  onSubmit: (name: string) => void;
  isPending: boolean;
  initialName?: string;
  title?: string;
}

/** Inner form that resets state naturally via remount when `open` toggles. */
function GroupForm({
  onClose,
  onSubmit,
  isPending,
  initialName,
  title,
}: Omit<GroupDialogProps, "open">) {
  const t = useTranslations("contacts");
  const tc = useTranslations("common");
  const [name, setName] = useState(initialName ?? "");

  return (
    <Dialog
      onClose={onClose}
      title={title}
      size="sm"
      testId="group-dialog-content-transition"
      footer={
        <>
          <Button type="button" variant="outline" size="sm" onClick={onClose}>
            {tc("cancel")}
          </Button>
          <Button type="submit" form="group-dialog-form" size="sm" disabled={!name.trim() || isPending}>
            {isPending ? tc("saving") : tc("save")}
          </Button>
        </>
      }
    >
      <form
        id="group-dialog-form"
        onSubmit={(e) => {
          e.preventDefault();
          if (name.trim()) {
            onSubmit(name.trim());
          }
        }}
      >
        <label htmlFor="group-name" className="block text-sm font-medium text-foreground">
          {t("group.name")}
        </label>
        <input
          id="group-name"
          type="text"
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder={t("group.namePlaceholder")}
          autoFocus
          className="mt-1 h-9 w-full rounded-md border border-input bg-transparent px-3 text-sm placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-ring/50 focus-visible:ring-[3px] outline-none dark:bg-input/30"
        />
      </form>
    </Dialog>
  );
}

export function GroupDialog({ open, ...rest }: GroupDialogProps) {
  return open ? <GroupForm {...rest} /> : null;
}

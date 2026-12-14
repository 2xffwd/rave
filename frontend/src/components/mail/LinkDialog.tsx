"use client";

import { useEffect, useId, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/Dialog";
import { Input } from "@/components/ui/input";
import { useTranslations } from "@/lib/i18n";

interface LinkDialogProps {
  /** The link the selection already has ("" for none): filled in, and Remove link shown. */
  current: string;
  /** The address, "" to take the link off, or null when cancelled. */
  onDone: (url: string | null) => void;
}

/** Asks for a link's address in the editor (instead of the browser's prompt). */
export function LinkDialog({ current, onDone }: LinkDialogProps) {
  const t = useTranslations("compose.editor");
  const tc = useTranslations("common");
  const [url, setUrl] = useState(current);
  const input = useRef<HTMLInputElement>(null);
  const id = useId();

  useEffect(() => {
    input.current?.focus();
    input.current?.select();
  }, []);

  // Over compose or the task notes: the shared Dialog stacks above them, so
  // Escape and a click outside close only this.
  return (
    <Dialog
      title={t("link")}
      onClose={() => onDone(null)}
      size="sm"
      // Phones: a centred card, not a bottom sheet over the text being edited.
      mobile="center"
      initialFocus={input}
      footer={
        <>
          {current && (
            <Button type="button" variant="ghost" size="sm" className="mr-auto text-destructive" onClick={() => onDone("")}>
              {t("removeLink")}
            </Button>
          )}
          <Button type="button" variant="outline" size="sm" onClick={() => onDone(null)}>
            {tc("cancel")}
          </Button>
          <Button type="button" size="sm" disabled={!url.trim()} onClick={() => onDone(url.trim())}>
            {tc("ok")}
          </Button>
        </>
      }
    >
      <label className="block text-xs text-muted-foreground" htmlFor={id}>
        {t("linkPrompt")}
      </label>
      <Input
        ref={input}
        id={id}
        type="text"
        inputMode="url"
        autoComplete="off"
        value={url}
        onChange={(e) => setUrl(e.target.value)}
        onKeyDown={(e) => {
          if (e.key !== "Enter") return;
          // Not a <form>: the editor may sit in one (events bubble through the
          // portal in React). Enter here sends nothing else.
          e.preventDefault();
          e.stopPropagation();
          if (url.trim()) onDone(url.trim());
        }}
        placeholder="https://"
        className="mt-1"
      />
    </Dialog>
  );
}

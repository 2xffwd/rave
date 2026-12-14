"use client";

import { useState, useRef, useEffect, useCallback } from "react";
import { Loader2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog, DialogClose } from "@/components/ui/Dialog";
import { useCreateFolder } from "@/hooks/useFolders";
import { cn } from "@/lib/utils";
import { encodeImapUtf7 } from "@/lib/imapUtf7";
import { useTranslations } from "@/lib/i18n";

/** The folder a new subfolder goes in. */
export interface CreateFolderParent {
  /** The parent's full IMAP name, as the server lists it (already IMAP UTF-7). */
  name: string;
  /** The server's hierarchy delimiter for it (the folder list's `delimiter`). */
  delimiter: string;
  /** The parent's name as the folder list shows it. */
  label: string;
}

interface CreateFolderDialogProps {
  open: boolean;
  onClose: () => void;
  /** Create a subfolder of this folder; without it, a top-level folder. */
  parent?: CreateFolderParent | null;
  /** Called with the new folder's full IMAP name once it exists. */
  onCreated?: (name: string) => void;
}

export function CreateFolderDialog({ open, onClose, parent, onCreated }: CreateFolderDialogProps) {
  const t = useTranslations("folderTree");
  const tc = useTranslations("common");
  const [name, setName] = useState("");
  const inputRef = useRef<HTMLInputElement>(null);
  const createFolder = useCreateFolder();

  // Reset state when the dialog opens (initialFocus puts focus in the field).
  useEffect(() => {
    if (open) {
      setName(""); // eslint-disable-line react-hooks/set-state-in-effect -- intentional reset on dialog open
      createFolder.reset();
    }
  }, [open]); // eslint-disable-line react-hooks/exhaustive-deps

  // A subfolder's name is one level: the delimiter would make another folder in between.
  const hasDelimiter = !!parent && name.includes(parent.delimiter);

  const handleSubmit = useCallback(
    (e: React.FormEvent) => {
      e.preventDefault();
      const trimmed = name.trim();
      if (!trimmed || hasDelimiter) return;

      // The parent's name is already the server's; only the new part is encoded.
      const full = parent
        ? parent.name + parent.delimiter + encodeImapUtf7(trimmed)
        : encodeImapUtf7(trimmed);
      createFolder.mutate(
        { name: full },
        {
          onSuccess: () => {
            onCreated?.(full);
            onClose();
          },
        },
      );
    },
    [name, hasDelimiter, parent, createFolder, onCreated, onClose],
  );

  return (
    <Dialog
      open={open}
      onClose={onClose}
      title={parent ? t("createInTitle", { folder: parent.label }) : t("createTitle")}
      size="sm"
      dismissable={!createFolder.isPending}
      initialFocus={inputRef}
      testId="create-folder-content-transition"
      footer={
        <>
          <DialogClose asChild>
            <Button type="button" variant="outline" size="sm" disabled={createFolder.isPending}>
              {tc("cancel")}
            </Button>
          </DialogClose>
          <Button
            type="submit"
            form="create-folder-form"
            size="sm"
            disabled={!name.trim() || hasDelimiter || createFolder.isPending}
          >
            {createFolder.isPending && <Loader2 className="size-3.5 animate-spin" />}
            {tc("create")}
          </Button>
        </>
      }
    >
      <form id="create-folder-form" onSubmit={handleSubmit}>
        <input
          ref={inputRef}
          type="text"
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder={t("folderName")}
          aria-label={t("folderName")}
          className={cn(
            "w-full rounded-md border border-input bg-background px-3 py-2 text-sm text-foreground",
            "placeholder:text-muted-foreground",
            "outline-none focus:border-ring focus:ring-2 focus:ring-ring/50",
          )}
          disabled={createFolder.isPending}
          autoComplete="off"
        />

        {hasDelimiter && parent && (
          <p className="mt-2 text-sm text-destructive">{t("nameHasDelimiter", { delimiter: parent.delimiter })}</p>
        )}

        {createFolder.isError && (
          <p className="mt-2 text-sm text-destructive">{createFolder.error?.message ?? t("createFailed")}</p>
        )}
      </form>
    </Dialog>
  );
}

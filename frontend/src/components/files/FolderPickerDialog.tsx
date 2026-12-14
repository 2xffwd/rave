"use client";

import { useState, type FormEvent, type ReactNode } from "react";
import { ChevronRight, FolderPlus, Home, Loader2 } from "lucide-react";
import { Dialog } from "@/components/ui/Dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useCreateFolder, useFileList } from "@/hooks/useFiles";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { FileTypeIcon } from "./parts";

/**
 * A folder of My files to move into or save to: its folders are walked
 * down by a click, back up by the path; a new folder can be made where one
 * is. `exclude`: folders that cannot be chosen (one being moved, and so
 * what is in it).
 */
export function FolderPickerDialog({
  title,
  confirmLabel,
  initial = null,
  exclude = [],
  onPick,
  onClose,
  pending = false,
  children,
  testId = "folder-picker",
}: {
  title: string;
  /** The button's text, or a text for the folder chosen. */
  confirmLabel: string | ((folder: number | null) => string);
  initial?: number | null;
  exclude?: number[];
  onPick: (folder: number | null) => void;
  onClose: () => void;
  pending?: boolean;
  /** More fields above the folders (Save to Files: the name). */
  children?: ReactNode;
  testId?: string;
}) {
  const t = useTranslations("files");
  const tc = useTranslations("common");
  const [at, setAt] = useState<number | null>(initial);
  const { data, isLoading } = useFileList(at);
  const folders = (data?.items ?? []).filter((f) => f.kind === "folder");
  const path = data?.path ?? [];
  const create = useCreateFolder();
  const [adding, setAdding] = useState(false);
  const [name, setName] = useState("");
  const blocked = at !== null && (exclude.includes(at) || path.some((c) => exclude.includes(c.id)));
  const here = path.length ? path[path.length - 1].name : t("myFiles");

  const add = (e: FormEvent) => {
    e.preventDefault();
    const n = name.trim();
    if (!n) return;
    create.mutate(
      { parent: at, name: n },
      {
        onSuccess: (f) => {
          setAdding(false);
          setName("");
          setAt(f.id);
        },
      },
    );
  };

  return (
    <Dialog
      title={title}
      onClose={onClose}
      size="md"
      testId={testId}
      bodyClassName="flex flex-col gap-3"
      footer={
        <>
          <Button variant="outline" onClick={onClose}>
            {tc("cancel")}
          </Button>
          <Button onClick={() => onPick(at)} disabled={blocked || pending} data-testid="folder-picker-confirm">
            {pending && <Loader2 className="size-4 animate-spin" />}
            {typeof confirmLabel === "function" ? confirmLabel(at) : confirmLabel}
          </Button>
        </>
      }
    >
      {children}
      <nav aria-label={t("path")} className="flex min-w-0 flex-wrap items-center gap-0.5 text-sm">
        <button
          type="button"
          onClick={() => setAt(null)}
          className={cn("inline-flex items-center gap-1 rounded px-1.5 py-0.5 hover:bg-accent", at === null && "font-semibold")}
          aria-current={at === null ? "location" : undefined}
        >
          <Home className="size-3.5" aria-hidden />
          {t("myFiles")}
        </button>
        {path.map((c, i) => (
          <span key={c.id} className="inline-flex min-w-0 items-center gap-0.5">
            <ChevronRight className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
            <button
              type="button"
              onClick={() => setAt(c.id)}
              className={cn("max-w-40 truncate rounded px-1.5 py-0.5 hover:bg-accent", i === path.length - 1 && "font-semibold")}
              aria-current={i === path.length - 1 ? "location" : undefined}
            >
              {c.name}
            </button>
          </span>
        ))}
      </nav>
      <div className="min-h-40 rounded-md border border-border">
        {isLoading ? (
          <div className="flex justify-center p-6">
            <Loader2 className="size-5 animate-spin text-muted-foreground" />
          </div>
        ) : folders.length === 0 ? (
          <p className="p-4 text-center text-sm text-muted-foreground">{t("noSubfolders", { folder: here })}</p>
        ) : (
          <ul className="max-h-64 overflow-y-auto py-1" aria-label={t("foldersIn", { folder: here })}>
            {folders.map((f) => {
              const disabled = exclude.includes(f.id);
              return (
                <li key={f.id}>
                  <button
                    type="button"
                    disabled={disabled}
                    onClick={() => setAt(f.id)}
                    className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm hover:bg-accent disabled:opacity-40"
                  >
                    <FileTypeIcon type="folder" />
                    <span className="min-w-0 flex-1 truncate">{f.name}</span>
                    <ChevronRight className="size-3.5 text-muted-foreground" aria-hidden />
                  </button>
                </li>
              );
            })}
          </ul>
        )}
      </div>
      {adding ? (
        <form onSubmit={add} className="flex gap-2">
          <Input
            autoFocus
            aria-label={t("folderName")}
            placeholder={t("folderName")}
            value={name}
            maxLength={255}
            onChange={(e) => setName(e.target.value)}
          />
          <Button type="submit" size="sm" disabled={!name.trim() || create.isPending}>
            {t("create")}
          </Button>
        </form>
      ) : (
        <Button variant="ghost" size="sm" className="self-start" onClick={() => setAdding(true)}>
          <FolderPlus className="size-4" />
          {t("newFolder")}
        </Button>
      )}
      {blocked && <p className="text-xs text-destructive">{t("cannotMoveIntoItself")}</p>}
    </Dialog>
  );
}

"use client";

import { useEffect, useState, type FormEvent, type ReactNode } from "react";
import { DropdownMenu } from "radix-ui";
import {
  Check,
  File as FileIcon,
  Loader2,
  FileImage,
  FileSpreadsheet,
  FileText,
  Folder,
  Presentation,
  Tag,
} from "lucide-react";
import { Dialog } from "@/components/ui/Dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Chip } from "@/components/ui/Chip";
import { useTags } from "@/hooks/useTags";
import { formatFileSize, formatListDate } from "@/lib/i18n/format";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { MessageTag } from "@/types/generated/MessageTag";

const TYPE_COLOUR: Record<string, string> = {
  folder: "text-sky-600 dark:text-sky-400",
  docs: "text-blue-600 dark:text-blue-400",
  sheets: "text-emerald-600 dark:text-emerald-400",
  slides: "text-orange-600 dark:text-orange-400",
  pdf: "text-red-600 dark:text-red-400",
  images: "text-violet-600 dark:text-violet-400",
};

export function FileTypeIcon({ type, className }: { type: string; className?: string }) {
  const props = { className: cn("size-4 shrink-0", TYPE_COLOUR[type] ?? "text-muted-foreground", className), "aria-hidden": true };
  switch (type) {
    case "folder":
      return <Folder {...props} />;
    case "docs":
    case "pdf":
      return <FileText {...props} />;
    case "sheets":
      return <FileSpreadsheet {...props} />;
    case "slides":
      return <Presentation {...props} />;
    case "images":
      return <FileImage {...props} />;
    default:
      return <FileIcon {...props} />;
  }
}

/** Bytes as "512 kB", "3.4 MB". */
export function fileSize(n: number): string {
  return formatFileSize(n, [0, 1, 1, 2]);
}

/** Seconds since the epoch as a list date ("14:05", "Mon 14:05", "3 Dec 14:05"). */
export function fileDate(seconds: number): string {
  return formatListDate(new Date(seconds * 1000));
}

/** A name to type: a new folder, or a new name for an item. */
export function NameDialog({
  title,
  label,
  initial = "",
  confirmLabel,
  onSubmit,
  onClose,
  pending = false,
}: {
  title: string;
  label: string;
  initial?: string;
  confirmLabel: string;
  onSubmit: (name: string) => void;
  onClose: () => void;
  pending?: boolean;
}) {
  const tc = useTranslations("common");
  const [name, setName] = useState(initial);
  const submit = (e?: FormEvent) => {
    e?.preventDefault();
    const n = name.trim();
    if (n) onSubmit(n);
  };
  return (
    <Dialog
      title={title}
      onClose={onClose}
      size="sm"
      testId="files-name-dialog"
      footer={
        <>
          <Button variant="outline" onClick={onClose}>
            {tc("cancel")}
          </Button>
          <Button onClick={() => submit()} disabled={!name.trim() || pending}>
            {confirmLabel}
          </Button>
        </>
      }
    >
      <form onSubmit={submit}>
        <label className="text-sm font-medium" htmlFor="files-name-input">
          {label}
        </label>
        <Input
          id="files-name-input"
          className="mt-1.5"
          value={name}
          maxLength={255}
          autoFocus
          onFocus={(e) => {
            // The name without its extension is what one usually changes.
            const dot = e.currentTarget.value.lastIndexOf(".");
            if (dot > 0) e.currentTarget.setSelectionRange(0, dot);
            else e.currentTarget.select();
          }}
          onChange={(e) => setName(e.target.value)}
        />
      </form>
    </Dialog>
  );
}

/**
 * The tags of the mail, to put on files or take off (the same list and
 * colours). `applied`: on all the items; `partly`: on some of them.
 */
export function TagMenu({
  applied,
  partly = new Set<string>(),
  onToggle,
  trigger,
  align = "start",
}: {
  applied: Set<string>;
  partly?: Set<string>;
  onToggle: (tag: MessageTag, on: boolean) => void;
  trigger: ReactNode;
  align?: "start" | "end";
}) {
  const tr = useTranslations("tags");
  const { data } = useTags();
  const tags = data?.tags ?? [];
  return (
    <DropdownMenu.Root>
      <DropdownMenu.Trigger asChild>{trigger}</DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content
          align={align}
          sideOffset={4}
          className="z-50 max-h-72 min-w-48 overflow-y-auto rounded-md border border-border bg-popover p-1 shadow-md"
          data-testid="files-tag-menu"
        >
          {tags.length === 0 && <div className="px-2 py-1.5 text-sm text-muted-foreground">{tr("noTagsYet")}</div>}
          {tags.map((tag) => {
            const on = applied.has(tag.id);
            return (
              <DropdownMenu.CheckboxItem
                key={tag.id}
                checked={on ? true : partly.has(tag.id) ? "indeterminate" : false}
                onSelect={(e) => {
                  e.preventDefault();
                  onToggle(tag, !on);
                }}
                className="flex cursor-pointer items-center gap-2 rounded px-2 py-1.5 text-sm outline-none data-[highlighted]:bg-accent"
              >
                <span className="size-2.5 shrink-0 rounded-full" style={{ backgroundColor: tag.color }} aria-hidden />
                <span className="min-w-0 flex-1 truncate">{tag.name}</span>
                <DropdownMenu.ItemIndicator>
                  <Check className="size-3.5 text-primary" />
                </DropdownMenu.ItemIndicator>
              </DropdownMenu.CheckboxItem>
            );
          })}
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

/** A file's tags as chips; `onRemove` gives each an ×, `inherited` marks them as the message's. */
export function FileTags({
  tags,
  onRemove,
  inherited = false,
  className,
}: {
  tags: MessageTag[];
  onRemove?: (tag: MessageTag) => void;
  inherited?: boolean;
  className?: string;
}) {
  const t = useTranslations("files");
  if (tags.length === 0) return null;
  return (
    <span className={cn("flex min-w-0 flex-wrap items-center gap-1", className)}>
      {tags.map((tag) => (
        <Chip
          key={tag.id}
          variant="muted"
          className={cn("max-w-32 text-foreground", inherited && "border border-dashed border-muted-foreground/40 bg-transparent")}
          icon={<Tag className="size-3 shrink-0" style={{ color: tag.color }} aria-hidden />}
          onRemove={onRemove ? () => onRemove(tag) : undefined}
          removeLabel={onRemove ? t("removeTag", { tag: tag.name }) : undefined}
        >
          <span className="truncate" title={inherited ? t("inheritedTag", { tag: tag.name }) : tag.name}>
            {tag.name}
          </span>
        </Chip>
      ))}
      {inherited && <span className="sr-only">{t("inheritedTags")}</span>}
    </span>
  );
}

const KINDS = ["folder", "docs", "sheets", "slides", "pdf", "images", "other"] as const;

/** "Document", "Spreadsheet" … for a `file_type`. */
export function useFileTypeLabel(): (type: string) => string {
  const t = useTranslations("files.types");
  return (type: string) => t((KINDS as readonly string[]).includes(type) ? (type as (typeof KINDS)[number]) : "other");
}

/**
 * Under a list that came a page at a time: how many of how many are shown,
 * and the next page (by the button, or by itself once it scrolls into view).
 */
export function LoadMore({
  shown,
  total,
  hasMore,
  loading,
  onMore,
}: {
  shown: number;
  total: number;
  hasMore: boolean;
  loading: boolean;
  onMore: () => void;
}) {
  const t = useTranslations("files");
  const [sentinel, setSentinel] = useState<HTMLDivElement | null>(null);
  useEffect(() => {
    if (!sentinel || !hasMore || loading || typeof IntersectionObserver === "undefined") return;
    const io = new IntersectionObserver((entries) => entries.some((e) => e.isIntersecting) && onMore());
    io.observe(sentinel);
    return () => io.disconnect();
  }, [sentinel, hasMore, loading, onMore]);
  if (total <= shown && !hasMore) return null;
  return (
    <div ref={setSentinel} className="flex items-center justify-center gap-3 p-3 text-sm text-muted-foreground" data-testid="files-load-more">
      <span aria-live="polite">{t("shownOf", { shown, total })}</span>
      {hasMore && (
        <Button variant="outline" size="sm" onClick={onMore} disabled={loading}>
          {loading && <Loader2 className="size-4 animate-spin" aria-hidden />}
          {t("loadMore")}
        </Button>
      )}
    </div>
  );
}

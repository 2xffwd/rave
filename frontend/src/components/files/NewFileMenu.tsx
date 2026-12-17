"use client";

import { DropdownMenu } from "radix-ui";
import { ChevronDown, Plus, Upload } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Sheet } from "@/components/ui/Sheet";
import { DemoLocked, LOCKED_CLASS } from "@/components/shared/DemoLocked";
import { useTranslations } from "@/lib/i18n";
import { editorOfKind, type NewFileKind } from "@/lib/newFiles";

const ITEM_CLASS = "flex cursor-pointer items-center gap-2 rounded px-2 py-1.5 text-sm outline-none data-[highlighted]:bg-accent";

/** The editor's app icon (a coloured tile, the same in light and dark mode). */
function KindIcon({ kind, className = "size-5" }: { kind: NewFileKind; className?: string }) {
  // eslint-disable-next-line @next/next/no-img-element -- a 64 px icon shown at 20 px; next/image adds nothing (static export)
  return <img src={kind.icon} alt="" aria-hidden className={`${className} shrink-0 rounded-[3px]`} />;
}

/** "Document" with "WordCraft" under it. */
function KindLabel({ kind }: { kind: NewFileKind }) {
  const t = useTranslations("files.new");
  return (
    <span className="flex min-w-0 flex-col leading-tight">
      <span>{t(kind.type)}</span>
      <span className="text-xs text-muted-foreground">{editorOfKind(kind).label}</span>
    </span>
  );
}

/**
 * *New* beside Upload in the Files header (wide screens): a menu of the
 * documents Rave can create and open in their editor. The demo shows it
 * locked, as Upload.
 */
export function NewFileMenu({ kinds, demo, onPick }: { kinds: readonly NewFileKind[]; demo: boolean; onPick: (kind: NewFileKind) => void }) {
  const t = useTranslations("files.new");
  if (kinds.length === 0) return null;
  if (demo) {
    return (
      <DemoLocked reason="lockedUploads" note="popover">
        {(locked) => (
          <Button variant="outline" size="sm" className={LOCKED_CLASS} {...locked}>
            <Plus className="size-4" />
            {t("button")}
          </Button>
        )}
      </DemoLocked>
    );
  }
  return (
    <DropdownMenu.Root>
      <DropdownMenu.Trigger asChild>
        <Button variant="outline" size="sm" title={t("menu")} aria-label={t("menu")} data-testid="files-new-button">
          <Plus className="size-4" />
          {/* The label where the header has room (not beside an open side panel on a narrow screen). */}
          <span className="hidden @2xl/fileshead:inline">{t("button")}</span>
          <ChevronDown className="size-3.5" />
        </Button>
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content align="end" sideOffset={4} className="z-50 min-w-52 rounded-md border border-border bg-popover p-1 text-popover-foreground shadow-md" data-testid="files-new-menu">
          {kinds.map((kind) => (
            <DropdownMenu.Item key={kind.type} onSelect={() => onPick(kind)} className={ITEM_CLASS} data-testid={`files-new-${kind.type}`}>
              <KindIcon kind={kind} />
              <KindLabel kind={kind} />
            </DropdownMenu.Item>
          ))}
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

/**
 * What the round ＋ offers on a phone when documents can be created there:
 * Upload files, then each kind of new document.
 */
export function NewFileSheet({ kinds, onUpload, onPick, onClose }: { kinds: readonly NewFileKind[]; onUpload: () => void; onPick: (kind: NewFileKind) => void; onClose: () => void }) {
  const t = useTranslations("files");
  const choose = (then: () => void) => () => {
    onClose();
    then();
  };
  return (
    <Sheet open onClose={onClose} title={t("new.fabLabel")} testId="files-new-sheet">
      <ul className="py-1">
        <li>
          <button type="button" onClick={choose(onUpload)} className="flex min-h-12 w-full items-center gap-3 px-4 text-left text-sm hover:bg-accent">
            <Upload className="size-5 shrink-0" aria-hidden />
            {t("uploadFiles")}
          </button>
        </li>
        {kinds.map((kind) => (
          <li key={kind.type}>
            <button
              type="button"
              onClick={choose(() => onPick(kind))}
              className="flex min-h-12 w-full items-center gap-3 px-4 text-left text-sm hover:bg-accent"
              data-testid={`files-new-${kind.type}`}
            >
              <KindIcon kind={kind} />
              <KindLabel kind={kind} />
            </button>
          </li>
        ))}
      </ul>
    </Sheet>
  );
}

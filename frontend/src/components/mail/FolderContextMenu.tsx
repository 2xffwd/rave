"use client";

import { useState, useRef, useEffect, useLayoutEffect, useCallback, useMemo, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { AnimatePresence } from "framer-motion";
import { FileArchive, FolderPlus, MailOpen, Pencil, Pin, Tags, Trash2 } from "lucide-react";
import { useDeleteFolder, useMarkAllRead } from "@/hooks/useFolders";
import { useQueryClient } from "@tanstack/react-query";
import { resolveFolderId } from "@/lib/folders";
import { useExportMbox } from "@/hooks/useExportMbox";
import { toast } from "sonner";
import { useLongPress } from "@/hooks/useLongPress";
import { useServerCapability } from "@/hooks/usePgp";
import { DemoLockedMenuItem } from "@/components/shared/DemoLocked";
import { cn } from "@/lib/utils";
import { useUiStore } from "@/stores/useUiStore";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import { createScaleFadeVariants } from "@/lib/motion/variants";
import { useTranslations } from "@/lib/i18n";
import { useArchiveTagsStore } from "@/stores/useArchiveTagsStore";
import { EmptyFolderDialog } from "./EmptyFolderDialog";
import { CreateFolderDialog, type CreateFolderParent } from "./CreateFolderDialog";

/** System folders that cannot be renamed or deleted. */
const SYSTEM_FOLDERS = new Set([
  "INBOX",
  "Sent",
  "Drafts",
  "Trash",
  "Junk",
  "Spam",
]);

export function isSystemFolder(name: string): boolean {
  return SYSTEM_FOLDERS.has(name);
}

/** Folders that can be archived as tags: not the standard ones (the server checks too). */
function canArchiveAsTags(name: string): boolean {
  const lower = name.toLowerCase();
  return !isSystemFolder(name) && !["inbox", "archive", "archives", "snoozed", "outbox"].includes(lower) && !lower.startsWith("[gmail]");
}

interface FolderContextMenuProps {
  folderName: string;
  /** The trash or the spam folder: offers to empty it. */
  emptyKind?: "trash" | "spam" | null;
  /** The folder's name as shown and its message count, for the empty dialog. */
  folderLabel?: string;
  folderTotal?: number;
  onRename: () => void;
  pinned?: boolean;
  onTogglePin?: () => void;
  /** Offers "New subfolder…" in this folder; null when it can have none (`\NoInferiors`). */
  subfolderParent?: CreateFolderParent | null;
  /** Called with a new subfolder's full name once it exists. */
  onSubfolderCreated?: (name: string) => void;
  children: ReactNode;
  onDragOver?: (e: React.DragEvent) => void;
  onDragEnter?: (e: React.DragEvent) => void;
  onDragLeave?: (e: React.DragEvent) => void;
  onDrop?: (e: React.DragEvent) => void;
  /** Exposed so external callers (FolderRowMenu) can open the menu programmatically. */
  onOpenMenu?: (handler: (pos: { x: number; y: number }) => void) => void;
}

export function FolderContextMenu({
  folderName,
  emptyKind,
  folderLabel,
  folderTotal = 0,
  onRename,
  pinned,
  onTogglePin,
  subfolderParent,
  onSubfolderCreated,
  children,
  onDragOver,
  onDragEnter,
  onDragLeave,
  onDrop,
  onOpenMenu,
}: FolderContextMenuProps) {
  const t = useTranslations("folderTree");
  const tc = useTranslations("common");
  const tx = useTranslations("mboxExport");
  const exportMbox = useExportMbox();
  const queryClient = useQueryClient();
  const [menuPos, setMenuPos] = useState<{ x: number; y: number } | null>(
    null,
  );
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [emptyOpen, setEmptyOpen] = useState(false);
  const [subfolderOpen, setSubfolderOpen] = useState(false);
  const menuRef = useRef<HTMLDivElement>(null);
  const deleteFolder = useDeleteFolder();
  const openArchiveAsTags = useArchiveTagsStore((s) => s.open);
  const markAllRead = useMarkAllRead();
  // The public demo refuses archiving as tags (a job over many messages):
  // shown disabled with why.
  const demo = useServerCapability("demo", false);

  const isSystem = isSystemFolder(folderName);
  const effectiveAnimationMode = useUiStore((s) => s.effectiveAnimationMode);
  const motionProps = useMemo(() => createScaleFadeVariants(effectiveAnimationMode), [effectiveAnimationMode]);

  const closeMenu = useCallback(() => {
    setMenuPos(null);
    setConfirmDelete(false);
  }, []);

  const openFolderMenu = useCallback(
    (pos: { x: number; y: number }) => {
      setMenuPos(pos);
      setConfirmDelete(false);
    },
    [],
  );

  // Expose openFolderMenu to parent via callback ref pattern
  useEffect(() => {
    onOpenMenu?.(openFolderMenu);
  }, [onOpenMenu, openFolderMenu]);

  const handleContextMenu = useCallback(
    (e: React.MouseEvent) => {
      e.preventDefault();
      e.stopPropagation();
      openFolderMenu({ x: e.clientX, y: e.clientY });
    },
    [openFolderMenu],
  );

  const longPress = useLongPress((e) => {
    openFolderMenu({ x: e.clientX, y: e.clientY });
  });

  // Close on click outside
  useEffect(() => {
    if (!menuPos) return;
    function handleClick(e: MouseEvent) {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        closeMenu();
      }
    }
    document.addEventListener("mousedown", handleClick);
    return () => document.removeEventListener("mousedown", handleClick);
  }, [menuPos, closeMenu]);

  // Close on Escape
  useEffect(() => {
    if (!menuPos) return;
    function handleKeyDown(e: KeyboardEvent) {
      if (e.key === "Escape") {
        closeMenu();
      }
    }
    document.addEventListener("keydown", handleKeyDown);
    return () => document.removeEventListener("keydown", handleKeyDown);
  }, [menuPos, closeMenu]);

  const handleRename = useCallback(() => {
    closeMenu();
    onRename();
  }, [closeMenu, onRename]);

  const handleDelete = useCallback(() => {
    if (!confirmDelete) {
      setConfirmDelete(true);
      return;
    }
    deleteFolder.mutate(
      { name: folderName },
      { onSuccess: () => closeMenu() },
    );
  }, [confirmDelete, deleteFolder, folderName, closeMenu]);

  // The menu is drawn on <body> (a portal): inside the phone's folder drawer it was clipped by
  // the drawer, and `fixed` is relative to a transformed ancestor. Its real size keeps it on screen.
  const [menuSize, setMenuSize] = useState({ width: 204, height: 160 });
  useLayoutEffect(() => {
    const el = menuRef.current;
    if (!menuPos || !el) return;
    const r = el.getBoundingClientRect();
    const next = { width: Math.ceil(r.width) + 4, height: Math.ceil(r.height) + 4 };
    if (next.width !== menuSize.width || next.height !== menuSize.height) setMenuSize(next);
  }, [menuPos, menuSize]);

  return (
    <>
    <div
      onContextMenu={handleContextMenu}
      onDragOver={onDragOver}
      onDragEnter={onDragEnter}
      onDragLeave={onDragLeave}
      onDrop={onDrop}
      {...longPress.handlers}
      style={{ userSelect: "none", WebkitUserSelect: "none" }}
    >
      {children}

      {typeof document !== "undefined" && createPortal(
      <AnimatePresence>
        {menuPos && (
        <AnimatedDiv
          ref={menuRef}
          variants={motionProps}
          initial="initial"
          animate="animate"
          exit="exit"
          className="fixed z-50 min-w-[160px] rounded-md border border-border bg-popover py-1 shadow-md"
          style={{
            left: Math.max(4, Math.min(menuPos.x, window.innerWidth - menuSize.width)),
            top: Math.max(4, Math.min(menuPos.y, window.innerHeight - menuSize.height)),
          }}
        >
          {onTogglePin && (
            <button type="button" onClick={() => { closeMenu(); onTogglePin(); }}
              className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70">
              <Pin className="size-3.5" />
              {pinned ? t("unpin") : t("alwaysShow")}
            </button>
          )}
          <button
            type="button"
            onClick={() => {
              markAllRead.mutate({ folder: folderName });
              closeMenu();
            }}
            disabled={markAllRead.isPending}
            className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70"
          >
            <MailOpen className="size-3.5" />
            {markAllRead.isPending ? t("marking") : t("markAllRead")}
          </button>
          {demo && emptyKind && (
            <DemoLockedMenuItem reason="lockedJobs" icon={<Trash2 className="size-3.5" />}>
              {emptyKind === "trash" ? t("emptyTrash") : t("emptySpam")}
            </DemoLockedMenuItem>
          )}
          {!demo && emptyKind && (
          <button
            type="button"
            onClick={() => {
              closeMenu();
              setEmptyOpen(true);
            }}
            className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm text-destructive transition-colors hover:bg-accent active:bg-accent/70"
          >
            <Trash2 className="size-3.5" />
            {emptyKind === "trash" ? t("emptyTrash") : t("emptySpam")}
          </button>
          )}
          {subfolderParent && (
          <button
            type="button"
            onClick={() => {
              closeMenu();
              setSubfolderOpen(true);
            }}
            className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70"
          >
            <FolderPlus className="size-3.5" />
            {t("newSubfolder")}
          </button>
          )}
          {!isSystem && (
          <button
            type="button"
            onClick={handleRename}
            className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70"
          >
            <Pencil className="size-3.5" />
            {tc("rename")}
          </button>
          )}
          {demo ? (
            <DemoLockedMenuItem reason="lockedJobs" icon={<FileArchive className="size-3.5" />}>
              {tx("exportFolder")}
            </DemoLockedMenuItem>
          ) : (
          <button
            type="button"
            onClick={() => {
              closeMenu();
              let folder;
              try {
                folder = resolveFolderId(queryClient, folderName);
              } catch (e) {
                toast.error(String(e));
                return;
              }
              void exportMbox({ kind: "folder", folder });
            }}
            className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70"
          >
            <FileArchive className="size-3.5" />
            {tx("exportFolder")}
          </button>
          )}
          {demo && canArchiveAsTags(folderName) && (
            <DemoLockedMenuItem reason="lockedJobs" icon={<Tags className="size-3.5" />}>
              {t("archiveAsTags")}
            </DemoLockedMenuItem>
          )}
          {!demo && canArchiveAsTags(folderName) && (
          <button
            type="button"
            onClick={() => {
              closeMenu();
              openArchiveAsTags(folderName);
            }}
            className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70"
          >
            <Tags className="size-3.5" />
            {t("archiveAsTags")}
          </button>
          )}
          {!isSystem && (
          <button
            type="button"
            onClick={handleDelete}
            disabled={deleteFolder.isPending}
            className={cn(
              "flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70",
              confirmDelete
                ? "text-destructive font-medium"
                : "text-foreground",
            )}
          >
            <Trash2 className="size-3.5" />
            {deleteFolder.isPending
              ? t("deleting")
              : confirmDelete
                ? t("confirmDelete")
                : tc("delete")}
          </button>
          )}
        </AnimatedDiv>
        )}
      </AnimatePresence>,
      document.body,
      )}
      {emptyKind && (
        <EmptyFolderDialog
          folder={folderName}
          label={folderLabel ?? folderName}
          total={folderTotal}
          open={emptyOpen}
          onOpenChange={setEmptyOpen}
        />
      )}
    </div>
    {/* Outside the row: a long press or right-click in its field must not open this menu. */}
    {subfolderParent && (
      <CreateFolderDialog
        open={subfolderOpen}
        onClose={() => setSubfolderOpen(false)}
        parent={subfolderParent}
        onCreated={onSubfolderCreated}
      />
    )}
    </>
  );
}

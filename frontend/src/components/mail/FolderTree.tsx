"use client";

import { createContext, useContext, useState, useRef, useEffect, useCallback, useMemo } from "react";
import { SELECTED_BG_INTERACTIVE } from "@/lib/selectionTint";
import {
  Inbox,
  Send,
  FileText,
  Trash2,
  AlertCircle,
  Star,
  Folder,
  Loader2,
  FolderPlus,
  Check,
  X,
  ChevronRight,
  Settings,
  AlarmClock,
  CalendarDays,
  AtSign,
} from "lucide-react";
import { useIsFetching } from "@tanstack/react-query";
import { useFolders, useRenameFolder } from "@/hooks/useFolders";
import { useQuota } from "@/hooks/useQuota";
import { useMoveMessage } from "@/hooks/useMessages";
import { useUiStore } from "@/stores/useUiStore";
import { Button } from "@/components/ui/button";
import { FolderContextMenu } from "@/components/mail/FolderContextMenu";
import { FolderRowMenu } from "@/components/mail/FolderRowMenu";
import { CreateFolderDialog } from "@/components/mail/CreateFolderDialog";
import { AccountSwitcher } from "@/components/accounts/AccountSwitcher";
import { useAuthStore } from "@/stores/useAuthStore";
import { cn } from "@/lib/utils";
import { formatFileSize, formatNumber } from "@/lib/i18n/format";
import { decodeImapUtf7, encodeImapUtf7 } from "@/lib/imapUtf7";
import { TagSection } from "@/components/mail/TagSection";
import { UnreadBadge } from "@/components/mail/UnreadBadge";
import { FolderPinIcon } from "@/components/mail/FolderPinIcon";
import { ArchiveAsTagsDialog } from "@/components/mail/ArchiveAsTagsDialog";
import { SavedSearchSection } from "@/components/mail/SavedSearchSection";
import { OutboxFolderRow } from "@/components/shared/OutboxFolderRow";
import type { Folder as FolderType } from "@/types/folder";
import { translate, useTranslations } from "@/lib/i18n";
import { useSnoozedFolder } from "@/hooks/useSnooze";
import { snoozedFolderName } from "@/lib/snoozedFolder";
import { emptiableKind, findSpecialFolder } from "@/lib/swipe";
import { useSavePrefs } from "@/components/settings/useSavePrefs";
import { useDisplayPreferences } from "@/hooks/useDisplayPreferences";
import { useFolderYears } from "@/hooks/useFolderYears";
import { useFolderSources } from "@/hooks/useFolderSources";
import { ProviderIcon } from "@/components/settings/accounts/ProviderIcon";
import { accountLabels, providerOf, withAddress } from "@/components/settings/accounts/model";
import { useMailSourcesState } from "@/hooks/useMailSources";
import { fetchedFromValue } from "@/lib/replyIdentity";
import { ACCOUNT_DOT_CLASS, type AccountColour } from "@/lib/accountColours";
import { SearchEverythingItem } from "@/components/shared/TabDrawer";

// ---------------------------------------------------------------------------
// Public helpers (used by MessageList and other components)
// ---------------------------------------------------------------------------

/**
 * Map raw IMAP folder names to user-friendly display names: the special
 * folders get the app's own label in the language shown ("folders"
 * namespace); any other folder keeps its name from the server. Call it while
 * rendering (not at module load) so it follows a change of language.
 */
export function formatFolderName(name: string): string {
  const key = specialFolderKey(name);
  return key ? translate("folders")(key) : decodeImapUtf7(name);
}

function specialFolderKey(name: string): "inbox" | "drafts" | "sent" | "trash" | "spam" | "archive" | "starred" | "snoozed" | null {
  // Rave's own snooze folder only (as the server reports it), not any folder called Snoozed.
  if (name === snoozedFolderName()) return "snoozed";
  const lower = name.toLowerCase();
  if (lower === "inbox") return "inbox";
  if (lower === "drafts" || lower === "[gmail]/drafts") return "drafts";
  if (lower === "sent" || lower === "[gmail]/sent mail") return "sent";
  if (lower === "trash" || lower === "[gmail]/trash") return "trash";
  if (lower === "junk" || lower === "spam" || lower === "[gmail]/spam") return "spam";
  if (lower === "archive" || lower === "[gmail]/all mail") return "archive";
  if (lower === "starred" || lower === "flagged") return "starred";
  return null;
}

/** Returns true when the folder name refers to the Drafts mailbox. */
export function isDraftsFolder(name: string): boolean {
  const lower = name.toLowerCase();
  return lower === "drafts" || lower === "[gmail]/drafts";
}

// ---------------------------------------------------------------------------
// Folder tree builder
// ---------------------------------------------------------------------------

/** Sort priority for well-known folders — lower value sorts higher. */
function folderSortOrder(folder: FolderType, displayName: string): number {
  if (folder.name.toLowerCase() === "inbox") return 0;
  // Use IMAP special-use attributes first — more reliable than name matching.
  const attrs = folder.attributes.map((a) => a.toLowerCase());
  if (attrs.includes("\\drafts")) return 1;
  if (attrs.includes("\\sent")) return 2;
  if (attrs.includes("\\junk")) return 3;
  if (attrs.includes("\\trash")) return 4;
  if (attrs.includes("\\archive") || attrs.includes("\\all")) return 5;
  // Name-based fallback for servers that don't set special-use attributes.
  const lower = displayName.toLowerCase();
  if (lower === "drafts" || lower === "draft") return 1;
  if (lower === "sent" || lower === "sent mail" || lower === "sent items") return 2;
  if (lower === "junk" || lower === "spam") return 3;
  if (lower === "trash" || lower === "deleted" || lower === "deleted items") return 4;
  if (lower === "archive" || lower === "all mail") return 5;
  // Snoozed mail, right after Inbox and Drafts.
  if (lower === "snoozed") return 1.5;
  return 6;
}

type TreeNode = {
  folder: FolderType;
  /** Last path segment shown in the sidebar (e.g. "Work" for "Projects/Work"). */
  displayName: string;
  /**
   * Parent path prefix *including* the trailing delimiter (e.g. "Projects/").
   * Empty string for top-level folders.
   */
  parentPath: string;
  /** 0-based nesting depth. */
  depth: number;
  children: TreeNode[];
};

const SidebarContext = createContext<{
  filtered: boolean;
  /** Folders pinned by hand. */
  pins: ReadonlySet<string>;
  /** Inbox, Sent and Trash: always pinned, never unpinned. */
  alwaysPinned: ReadonlySet<string>;
  togglePin: (name: string) => void;
} | null>(null);

const SENT_NAMES = ["sent", "sent mail", "[gmail]/sent mail", "sent items", "sent messages"];

/**
 * Inbox, Sent and Trash, which the Unread & pinned view always shows: they
 * count as pinned and cannot be unpinned. Drafts and Spam stay optional.
 */
export function alwaysPinnedFolders(folders: FolderType[]): Set<string> {
  const names = new Set<string>();
  const inbox = folders.find((f) => f.name.toLowerCase() === "inbox");
  if (inbox) names.add(inbox.name);
  const sent = folders.find((f) => f.name === "Sent")
    ?? folders.find((f) => f.attributes.some((a) => a.toLowerCase() === "\\sent"))
    ?? folders.find((f) => SENT_NAMES.includes(f.name.toLowerCase()));
  if (sent) names.add(sent.name);
  const trash = findSpecialFolder(folders, "trash");
  if (trash) names.add(trash);
  return names;
}

function filterFolderTree(nodes: TreeNode[], pins: ReadonlySet<string>, active: string): TreeNode[] {
  return nodes.flatMap((node) => {
    const children = filterFolderTree(node.children, pins, active);
    const { name, unread_count, total_count } = node.folder;
    // Drafts counts its drafts, not unread mail (drafts are always read): one waiting shows it too.
    const waiting = unread_count > 0 || (isDraftsFolder(name) && total_count > 0);
    return children.length || waiting || name === active || pins.has(name)
      ? [{ ...node, children }] : [];
  });
}

/**
 * Converts a flat Folder[] (as returned by GET /api/folders) into a sorted tree.
 *
 * The tree respects the IMAP delimiter character (usually "/") stored on each
 * folder.  Folders without a matching parent in the list are treated as roots —
 * this handles edge cases where Dovecot doesn't emit a \Noselect ancestor.
 */
function buildFolderTree(folders: FolderType[]): TreeNode[] {
  if (folders.length === 0) return [];

  // Use the first non-null delimiter found; fall back to "/".
  const delimiter = folders.find((f) => f.delimiter)?.delimiter ?? "/";

  // Build a node for every folder.
  const nodeMap = new Map<string, TreeNode>();
  for (const folder of folders) {
    const parts = folder.name.split(delimiter);
    const displayName = decodeImapUtf7(parts[parts.length - 1]);
    const parentPath =
      parts.length > 1 ? parts.slice(0, -1).join(delimiter) + delimiter : "";
    nodeMap.set(folder.name, {
      folder,
      displayName,
      parentPath,
      depth: parts.length - 1,
      children: [],
    });
  }

  // Link each node to its parent, or add it as a root.
  const roots: TreeNode[] = [];
  for (const folder of folders) {
    const delimIdx = folder.name.lastIndexOf(delimiter);
    if (delimIdx === -1) {
      roots.push(nodeMap.get(folder.name)!);
    } else {
      const parentName = folder.name.slice(0, delimIdx);
      const parent = nodeMap.get(parentName);
      if (parent) {
        parent.children.push(nodeMap.get(folder.name)!);
      } else {
        // Parent not in list — treat as a root (shouldn't normally happen with Dovecot).
        roots.push(nodeMap.get(folder.name)!);
      }
    }
  }

  // Sort all levels: well-known order first, then alphabetically within siblings.
  function sortNodes(nodes: TreeNode[]): TreeNode[] {
    return nodes
      .sort(
        (a, b) =>
          folderSortOrder(a.folder, a.displayName) - folderSortOrder(b.folder, b.displayName) ||
          a.displayName.localeCompare(b.displayName),
      )
      .map((n) => ({ ...n, children: sortNodes(n.children) }));
  }

  return sortNodes(roots);
}

// ---------------------------------------------------------------------------
// Internal helpers
// ---------------------------------------------------------------------------

/** A folder row's left indent: 8px base + 8px per additional depth level. */
export function folderIndentPx(depth: number): number {
  return 8 + depth * 8;
}

/**
 * The folder's icon. A folder pinned by hand says so to screen readers; an
 * ordinary folder also shows it, as a pin in its folder icon. The special
 * folders' own icons never change.
 */
function getFolderIcon(name: string, pinnedLabel?: string) {
  const props = pinnedLabel
    ? { className: "size-4 shrink-0", role: "img", "aria-label": pinnedLabel }
    : { className: "size-4 shrink-0", "aria-hidden": true };
  const lower = name.toLowerCase();
  if (lower === "inbox") return <Inbox {...props} />;
  if (lower === "sent" || lower.includes("sent")) return <Send {...props} />;
  if (lower === "drafts" || lower.includes("draft")) return <FileText {...props} />;
  if (lower === "trash" || lower.includes("trash")) return <Trash2 {...props} />;
  if (lower === "junk" || lower === "spam" || lower.includes("junk") || lower.includes("spam"))
    return <AlertCircle {...props} />;
  if (lower === "starred" || lower === "flagged") return <Star {...props} />;
  if (lower === "snoozed" || /[/.]snoozed$/.test(lower)) return <AlarmClock {...props} />;
  return pinnedLabel ? <FolderPinIcon {...props} /> : <Folder {...props} />;
}

function SkeletonList() {
  return (
    <div className="flex flex-col gap-1 p-2">
      {Array.from({ length: 5 }).map((_, i) => (
        <div key={i} className="h-9 animate-pulse rounded-md bg-sidebar-accent" />
      ))}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Inline rename input
// ---------------------------------------------------------------------------

function InlineRenameInput({
  currentName,
  displayName,
  parentPath,
  onDone,
}: {
  /** Full IMAP path — used as the `name` argument to the rename mutation. */
  currentName: string;
  /** Last path segment shown in the text field. */
  displayName: string;
  /** Parent path prefix including trailing delimiter (e.g. "Projects/"). Empty for roots. */
  parentPath: string;
  onDone: () => void;
}) {
  const t = useTranslations("folderTree");
  const [value, setValue] = useState(displayName);
  const inputRef = useRef<HTMLInputElement>(null);
  const renameFolder = useRenameFolder();

  useEffect(() => {
    inputRef.current?.focus();
    inputRef.current?.select();
  }, []);

  const handleSubmit = useCallback(() => {
    const trimmed = value.trim();
    if (!trimmed || trimmed === displayName) {
      onDone();
      return;
    }
    // Don't re-fire while a request is already in flight (guards against onBlur retrigger).
    if (renameFolder.isPending) return;
    renameFolder.mutate(
      { name: currentName, newName: parentPath + encodeImapUtf7(trimmed) },
      {
        onSuccess: () => onDone(),
        onError: () => {
          // Keep input open so the user can correct and retry.
        },
      },
    );
  }, [value, displayName, currentName, parentPath, renameFolder, onDone]);

  const handleKeyDown = useCallback(
    (e: React.KeyboardEvent) => {
      if (e.key === "Enter") {
        e.preventDefault();
        handleSubmit();
      } else if (e.key === "Escape") {
        onDone();
      }
    },
    [handleSubmit, onDone],
  );

  return (
    <div className="flex w-full items-center gap-1 py-1 pr-2">
      <input
        ref={inputRef}
        type="text"
        value={value}
        onChange={(e) => setValue(e.target.value)}
        onKeyDown={handleKeyDown}
        onBlur={handleSubmit}
        className={cn(
          "flex-1 rounded border border-input bg-background px-2 py-1 text-sm text-foreground",
          "outline-none focus:border-ring focus:ring-1 focus:ring-ring/50",
        )}
        disabled={renameFolder.isPending}
        autoComplete="off"
        spellCheck={false}
      />
      {renameFolder.isPending ? (
        <Loader2 className="size-3.5 shrink-0 animate-spin text-muted-foreground" />
      ) : (
        <>
          <button
            type="button"
            onClick={handleSubmit}
            className="rounded p-0.5 text-muted-foreground hover:text-foreground"
            aria-label={t("confirmRename")}
          >
            <Check className="size-3.5" />
          </button>
          <button
            type="button"
            onClick={onDone}
            className="rounded p-0.5 text-muted-foreground hover:text-foreground"
            aria-label={t("cancelRename")}
          >
            <X className="size-3.5" />
          </button>
        </>
      )}
      {renameFolder.isError && (
        <span className="text-xs text-destructive" title={renameFolder.error?.message}>
          {t("renameError")}
        </span>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Single folder row
// ---------------------------------------------------------------------------

function FolderItem({
  folder,
  displayName,
  depth,
  hasChildren,
  isCollapsed,
  onToggleCollapse,
  isRenaming,
  onStartRename,
  onEndRename,
  emptyKind,
  parentPath,
}: {
  folder: FolderType;
  parentPath: string;
  /** Last path segment to display in the sidebar. */
  displayName: string;
  /** 0-based nesting depth — controls left indentation. */
  depth: number;
  hasChildren: boolean;
  isCollapsed: boolean;
  onToggleCollapse: () => void;
  isRenaming: boolean;
  onStartRename: () => void;
  onEndRename: () => void;
  /** The trash or the spam folder (its menu offers to empty it), else null. */
  emptyKind: "trash" | "spam" | null;
}) {
  const t = useTranslations("folderTree");
  const sidebar = useContext(SidebarContext);
  // Inbox, Sent and Trash are always pinned: no Unpin, and nothing marks them.
  const alwaysPinned = !!sidebar?.alwaysPinned.has(folder.name);
  const pinned = !alwaysPinned && !!sidebar?.pins.has(folder.name);
  // Re-render once the server has said which folder is the Snoozed one (its label).
  useSnoozedFolder();
  const openMenuRef = useRef<((pos: { x: number; y: number }) => void) | null>(null);
  const activeFolder = useUiStore((s) => s.activeFolder);
  const activeYear = useUiStore((s) => s.activeYear);
  const activeSource = useUiStore((s) => s.activeSource);
  const setActiveFolder = useUiStore((s) => s.setActiveFolder);
  const clearSearch = useUiStore((s) => s.clearSearch);
  const shouldAnimate = useUiStore((s) => s.effectiveAnimationMode) !== "off";
  // One of its years or accounts open: that row is the active one.
  const isActive = activeFolder === folder.name && activeYear === null && activeSource === null;
  // The folder's lists, not the archive's year counts or the accounts' unread counts.
  const isFetching = useIsFetching({
    queryKey: ["messages", folder.name],
    predicate: (q) => q.queryKey[2] !== "years" && q.queryKey[2] !== "sources",
  });
  const moveMessage = useMoveMessage();
  const [isDragOver, setIsDragOver] = useState(false);
  const dragCounter = useRef(0);

  // \Noselect folders are path-only containers — they hold no messages.
  const isNoSelect = folder.attributes.some(
    (a) => a.toLowerCase() === "\\noselect",
  );

  // Subfolders need the server's delimiter, and none under a \NoInferiors folder.
  const canHaveSubfolders =
    !!folder.delimiter && !folder.attributes.some((a) => a.toLowerCase() === "\\noinferiors");

  // Left indent: 8px base + 8px per additional depth level.
  // The chevron/spacer (24px wide) sits after this indent before the icon.
  const indentPx = folderIndentPx(depth);

  const handleDragOver = useCallback(
    (e: React.DragEvent) => {
      if (isNoSelect) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = "move";
    },
    [isNoSelect],
  );

  const handleDragEnter = useCallback(
    (e: React.DragEvent) => {
      if (isNoSelect) return;
      e.preventDefault();
      dragCounter.current += 1;
      setIsDragOver(true);
    },
    [isNoSelect],
  );

  const handleDragLeave = useCallback(() => {
    dragCounter.current -= 1;
    if (dragCounter.current <= 0) {
      dragCounter.current = 0;
      setIsDragOver(false);
    }
  }, []);

  const handleDrop = useCallback(
    (e: React.DragEvent) => {
      if (isNoSelect) return;
      e.preventDefault();
      dragCounter.current = 0;
      setIsDragOver(false);
      try {
        const raw = e.dataTransfer.getData("application/json");
        if (!raw) return;
        const data = JSON.parse(raw) as { uid: number; folder: string; subject: string };
        if (data.folder === folder.name) return;
        moveMessage.mutate({ fromFolder: data.folder, toFolder: folder.name, uid: data.uid });
      } catch {
        // ignore malformed drag payload
      }
    },
    [folder.name, isNoSelect, moveMessage],
  );

  const isDrafts = isDraftsFolder(folder.name);
  const badgeCount = isDrafts ? folder.total_count : folder.unread_count;

  // ----- Rename state -----
  if (isRenaming) {
    return (
      <div
        className="flex items-center rounded-md bg-sidebar-accent"
        style={{ paddingLeft: `${indentPx}px` }}
      >
        {/* Same-width spacer as the chevron so the icon aligns with the normal state. */}
        <span className="size-6 shrink-0" aria-hidden />
        {getFolderIcon(folder.name, pinned ? t("pinned") : undefined)}
        <InlineRenameInput
          currentName={folder.name}
          displayName={displayName}
          parentPath={parentPath}
          onDone={onEndRename}
        />
      </div>
    );
  }

  // ----- Normal state -----
  // Two-button layout keeps the collapse toggle and the folder navigation as
  // separate interactive elements (HTML does not allow nesting buttons).
  const row = (
    <div
      className={cn(
        "flex items-center rounded-md transition-colors",
        isDragOver || isActive
          ? SELECTED_BG_INTERACTIVE
          : "hover:bg-sidebar-foreground/10 active:bg-sidebar-foreground/15",
      )}
      style={{ paddingLeft: `${indentPx}px` }}
    >
      {/* Expand/collapse toggle, or an invisible spacer to keep icons aligned. */}
      {hasChildren ? (
        <button
          type="button"
          onClick={onToggleCollapse}
          aria-label={isCollapsed ? t("expandFolder") : t("collapseFolder")}
          aria-expanded={!isCollapsed}
          className="flex size-6 shrink-0 items-center justify-center rounded text-muted-foreground hover:text-foreground"
        >
          <ChevronRight
            className={cn(
              "size-3",
              shouldAnimate && "transition-transform duration-150",
              !isCollapsed && "rotate-90",
            )}
          />
        </button>
      ) : (
        <span className="size-6 shrink-0" aria-hidden />
      )}

      {/* Folder navigation button. */}
      <button
        type="button"
        onClick={() => {
          if (isNoSelect) return;
          // Search results span all folders and stay on screen while a
          // search is active; picking a folder means showing that folder.
          clearSearch();
          setActiveFolder(folder.name);
        }}
        aria-current={isActive ? "page" : undefined}
        className={cn(
          "flex flex-1 items-center gap-2 py-2 pr-3 text-sm",
          isDragOver || isActive
            ? "font-semibold text-primary"
            : isNoSelect
              ? "cursor-default text-muted-foreground"
              : "font-medium text-sidebar-foreground",
        )}
      >
        {getFolderIcon(folder.name, pinned ? t("pinned") : undefined)}
        <span className="flex-1 truncate text-left">
          {/*
           * Use formatFolderName on the full IMAP name first — this handles nested
           * system folders like [Gmail]/All Mail → "Archive". If the full name was
           * not recognised (function returns it unchanged), fall back to the last
           * path segment so custom subfolders show "Work" not "Projects/Work".
           */}
          {specialFolderKey(folder.name) ? formatFolderName(folder.name) : displayName}
        </span>
        {!isNoSelect && badgeCount > 0 ? (
          <UnreadBadge count={badgeCount} muted={isDrafts} />
        ) : isFetching > 0 && !isNoSelect ? (
          <Loader2 className="size-3.5 shrink-0 animate-spin text-muted-foreground" />
        ) : null}
      </button>
      {!isNoSelect && (
        <FolderRowMenu
          onOpen={(pos) => openMenuRef.current?.(pos)}
        />
      )}
    </div>
  );

  // \Noselect folders cannot receive drag-drops and have no context menu.
  if (isNoSelect) return row;

  return (
    <FolderContextMenu
      folderName={folder.name}
      emptyKind={emptyKind}
      folderLabel={formatFolderName(folder.name)}
      folderTotal={folder.total_count}
      pinned={pinned}
      onTogglePin={sidebar && !alwaysPinned ? () => sidebar.togglePin(folder.name) : undefined}
      onRename={onStartRename}
      subfolderParent={
        canHaveSubfolders && folder.delimiter
          ? {
              name: folder.name,
              delimiter: folder.delimiter,
              label: specialFolderKey(folder.name) ? formatFolderName(folder.name) : displayName,
            }
          : null
      }
      onSubfolderCreated={(name) => {
        // Open the parent so the new folder shows, and go to it.
        if (isCollapsed && !sidebar?.filtered) onToggleCollapse();
        clearSearch();
        setActiveFolder(name);
      }}
      onDragOver={handleDragOver}
      onDragEnter={handleDragEnter}
      onDragLeave={handleDragLeave}
      onDrop={handleDrop}
      onOpenMenu={(handler) => { openMenuRef.current = handler; }}
    >
      {row}
    </FolderContextMenu>
  );
}

// ---------------------------------------------------------------------------
// Recursive tree node renderer
// ---------------------------------------------------------------------------

function FolderTreeNodeItem({
  node,
  renamingFolder,
  setRenamingFolder,
  collapsed,
  onToggle,
  yearsFolder,
  yearsOpen,
  onToggleYears,
  sourcesFolder,
  sourcesOpen,
  onToggleSources,
  emptyKinds,
}: {
  node: TreeNode;
  renamingFolder: string | null;
  setRenamingFolder: (name: string | null) => void;
  collapsed: Set<string>;
  onToggle: (name: string) => void;
  /** The folder shown by year (the archive), or null. */
  yearsFolder: string | null;
  yearsOpen: boolean;
  onToggleYears: () => void;
  /** The folder shown per account (the inbox, when accounts deliver into it), or null. */
  sourcesFolder: string | null;
  sourcesOpen: boolean;
  onToggleSources: () => void;
  /** The trash and the spam folder by name (see `emptiableKind`). */
  emptyKinds: ReadonlyMap<string, "trash" | "spam">;
}) {
  const filtered = useContext(SidebarContext)?.filtered;
  const withYears = node.folder.name === yearsFolder;
  const withSources = !withYears && node.folder.name === sourcesFolder;
  // The archive's years start collapsed; opening a year (a link, Back) shows them.
  const yearShown = useUiStore((s) => withYears && s.activeFolder === node.folder.name && s.activeYear !== null);
  // Likewise the inbox's accounts.
  const sourceShown = useUiStore((s) => withSources && s.activeFolder === node.folder.name && s.activeSource !== null);
  // An open year or account keeps its list shown, until the chevron folds it
  // anyway (the list keeps showing that year or account); opening another
  // shows it again.
  const activeKey = useUiStore((s) => (withYears ? s.activeYear : withSources ? s.activeSource : null));
  const [foldedAnyway, setFoldedAnyway] = useState<string | number | null>(null);
  const shownByActive = (yearShown || sourceShown) && foldedAnyway !== activeKey;
  const isCollapsed = withYears
    ? !(yearsOpen || shownByActive)
    : withSources
      ? !(sourcesOpen || shownByActive)
      : collapsed.has(node.folder.name);
  const toggleRemembered = withYears ? onToggleYears : onToggleSources;
  const rememberedOpen = withYears ? yearsOpen : sourcesOpen;
  const toggleExpander = () => {
    if (!isCollapsed) {
      if (rememberedOpen) toggleRemembered();
      if (activeKey !== null) setFoldedAnyway(activeKey);
    } else {
      setFoldedAnyway(null);
      if (!rememberedOpen) toggleRemembered();
    }
  };
  const hasChildren = (!filtered && node.children.length > 0) || withYears || withSources;

  return (
    <>
      <FolderItem
        folder={node.folder}
        parentPath={node.parentPath}
        displayName={node.displayName}
        depth={node.depth}
        hasChildren={hasChildren}
        isCollapsed={isCollapsed}
        onToggleCollapse={() => (withYears || withSources ? toggleExpander() : onToggle(node.folder.name))}
        isRenaming={renamingFolder === node.folder.name}
        onStartRename={() => setRenamingFolder(node.folder.name)}
        onEndRename={() => setRenamingFolder(null)}
        emptyKind={emptyKinds.get(node.folder.name) ?? null}
      />
      {!isCollapsed && withYears && <ArchiveYears folder={node.folder.name} depth={node.depth + 1} />}
      {!isCollapsed && withSources && <InboxSources folder={node.folder.name} depth={node.depth + 1} />}
      {(filtered || !isCollapsed) &&
        node.children.map((child) => (
          <FolderTreeNodeItem
            key={child.folder.name}
            node={child}
            renamingFolder={renamingFolder}
            setRenamingFolder={setRenamingFolder}
            collapsed={collapsed}
            onToggle={onToggle}
            yearsFolder={yearsFolder}
            yearsOpen={yearsOpen}
            onToggleYears={onToggleYears}
            sourcesFolder={sourcesFolder}
            sourcesOpen={sourcesOpen}
            onToggleSources={onToggleSources}
            emptyKinds={emptyKinds}
          />
        ))}
    </>
  );
}

// ---------------------------------------------------------------------------
// Archive by year: virtual year entries under the archive folder
// ---------------------------------------------------------------------------

/**
 * The years of the archive folder, newest first, each opening the folder's
 * list limited to that year. Counted from Rave's cache: while that does not
 * hold the whole folder yet, a line says how far it has got (the server
 * fills it in the background and the counts follow).
 */
function ArchiveYears({ folder, depth }: { folder: string; depth: number }) {
  const t = useTranslations("folderTree");
  const activeFolder = useUiStore((s) => s.activeFolder);
  const activeYear = useUiStore((s) => s.activeYear);
  const setActiveYear = useUiStore((s) => s.setActiveYear);
  const clearSearch = useUiStore((s) => s.clearSearch);
  const { data, isPending } = useFolderYears(folder, true);
  const indentPx = folderIndentPx(depth);

  if (isPending) {
    return (
      <div className="flex items-center py-1.5" style={{ paddingLeft: `${indentPx + 24}px` }}>
        <Loader2 className="size-3.5 animate-spin text-muted-foreground" aria-hidden />
      </div>
    );
  }
  if (!data) return null;

  return (
    <div role="group" aria-label={t("archiveYears", { folder: formatFolderName(folder) })} className="flex flex-col gap-0.5">
      {data.years.map(({ year, count, unread }) => {
        const isActive = activeFolder === folder && activeYear === year;
        const label = [String(year), t("yearMessages", { count }), unread > 0 ? t("yearUnread", { count: unread }) : null]
          .filter(Boolean)
          .join(", ");
        return (
          <button
            key={year}
            type="button"
            data-year={year}
            aria-label={label}
            aria-current={isActive ? "page" : undefined}
            onClick={() => {
              clearSearch();
              setActiveYear(folder, year);
            }}
            className={cn(
              "flex items-center gap-2 rounded-md py-1.5 pr-3 text-sm transition-colors",
              isActive
                ? cn(SELECTED_BG_INTERACTIVE, "font-semibold text-primary")
                : "text-sidebar-foreground/80 hover:bg-sidebar-foreground/10 active:bg-sidebar-foreground/15",
            )}
            style={{ paddingLeft: `${indentPx + 24}px` }}
          >
            <CalendarDays className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
            <span className="flex-1 truncate text-left tabular-nums">{year}</span>
            {unread > 0 && (
              <span className="text-[11px] font-semibold tabular-nums text-primary" aria-hidden>
                {formatNumber(unread)}
              </span>
            )}
            <span className="text-xs tabular-nums text-muted-foreground" aria-hidden>
              {formatNumber(count)}
            </span>
          </button>
        );
      })}
      {!data.complete && (
        <div
          className="flex items-center gap-1.5 py-1 pr-3 text-[11px] leading-tight text-muted-foreground"
          style={{ paddingLeft: `${indentPx + 24}px` }}
          role="status"
        >
          <Loader2 className="size-3 shrink-0 animate-spin" aria-hidden />
          <span>{t("yearsSyncing", { cached: formatNumber(data.cached_count), total: formatNumber(data.total_count) })}</span>
        </div>
      )}
    </div>
  );
}

const ARCHIVE_YEARS_OPEN_KEY = "rav-archive-years-open";
const INBOX_ACCOUNTS_OPEN_KEY = "rav-inbox-accounts-open";

/** Whether an expander was left open on this device (collapsed by default). */
function loadOpen(key: string): boolean {
  try {
    return typeof window !== "undefined" && window.localStorage.getItem(key) === "1";
  } catch {
    return false;
  }
}

function saveOpen(key: string, open: boolean): void {
  try {
    window.localStorage.setItem(key, open ? "1" : "0");
  } catch {
    // Private mode or storage disabled: it starts collapsed next time.
  }
}

// ---------------------------------------------------------------------------
// Per-account inbox: virtual entries under the inbox
// ---------------------------------------------------------------------------

/**
 * The mail of the inbox by where it came from: the mailbox's own address
 * (mail that arrived directly), then each connected account delivering into
 * the inbox, with their unread messages. Each opens the inbox's list limited
 * to that mail.
 */
function InboxSources({ folder, depth }: { folder: string; depth: number }) {
  const t = useTranslations("folderTree");
  const activeFolder = useUiStore((s) => s.activeFolder);
  const activeSource = useUiStore((s) => s.activeSource);
  const setActiveSource = useUiStore((s) => s.setActiveSource);
  const clearSearch = useUiStore((s) => s.clearSearch);
  const mailbox = useAuthStore((s) => s.activeAccount()?.email);
  const { data } = useFolderSources(folder, true);
  const sources = useMailSourcesState();
  const indentPx = folderIndentPx(depth);
  if (!data) return null;
  const labelOf = accountLabels(data.accounts);
  // The same colour dots as the merged inbox's rows (Settings → Reading →
  // Account colours), so each entry shows which colour is its mail.
  const dots = sources.dots;
  const dotOf = (a: { name: string }): AccountColour | null =>
    dots ? (sources.accounts.get(fetchedFromValue(a.name))?.colour ?? null) : null;

  // Each connected account, then "Other": the mailbox's own mail that came
  // through no connected account (its address in the tooltip).
  const rows: { key: string; label: string; title: string; unread: number; icon: React.ReactNode; colour: AccountColour | null }[] = [
    ...data.accounts.map((a) => ({
      key: String(a.id),
      colour: dotOf(a),
      label: labelOf(a),
      // The address in the tooltip when the label is a name.
      title: withAddress(labelOf(a), a.username),
      unread: a.unread,
      icon: <ProviderIcon provider={providerOf(a, null)} className="size-3.5 border-0 bg-transparent [&_svg]:size-3.5" />,
    })),
    {
      key: "direct",
      colour: dots?.mailbox.colour ?? null,
      label: t("otherMail"),
      title: t("otherMailTitle", { address: mailbox ?? t("thisMailbox") }),
      unread: data.direct_unread,
      icon: <AtSign className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />,
    },
  ];

  return (
    <div role="group" aria-label={t("inboxAccounts", { folder: formatFolderName(folder) })} className="flex flex-col gap-0.5">
      {rows.map(({ key, label, title, unread, icon, colour }) => {
        const isActive = activeFolder === folder && activeSource === key;
        return (
          <button
            key={key}
            type="button"
            data-source={key}
            aria-label={unread > 0 ? `${label}, ${t("yearUnread", { count: unread })}` : label}
            aria-current={isActive ? "page" : undefined}
            title={title}
            onClick={() => {
              clearSearch();
              setActiveSource(folder, key);
            }}
            className={cn(
              "relative flex items-center gap-2 rounded-md py-1.5 pr-3 text-sm transition-colors",
              isActive
                ? cn(SELECTED_BG_INTERACTIVE, "font-semibold text-primary")
                : "text-sidebar-foreground/80 hover:bg-sidebar-foreground/10 active:bg-sidebar-foreground/15",
            )}
            style={{ paddingLeft: `${indentPx + 24}px` }}
          >
            {colour && (
              <span
                data-testid="account-dot"
                data-colour={colour}
                aria-hidden
                className={cn("absolute top-1/2 size-2 -translate-y-1/2 rounded-full", ACCOUNT_DOT_CLASS[colour])}
                style={{ left: `${indentPx + 10}px` }}
              />
            )}
            {icon}
            <span className="flex-1 truncate text-left">{label}</span>
            {unread > 0 && (
              <span className="text-[11px] font-semibold tabular-nums text-primary" aria-hidden>
                {formatNumber(unread)}
              </span>
            )}
          </button>
        );
      })}
      {data.unknown > 0 && (
        <div
          className="flex items-center gap-1.5 py-1 pr-3 text-[11px] leading-tight text-muted-foreground"
          style={{ paddingLeft: `${indentPx + 24}px` }}
          role="status"
        >
          <Loader2 className="size-3 shrink-0 animate-spin" aria-hidden />
          <span>{t("sourcesSorting", { count: formatNumber(data.unknown) })}</span>
        </div>
      )}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Mailbox space indicator
// ---------------------------------------------------------------------------


function MailboxSpace({
  usageBytes,
  limitBytes,
}: {
  usageBytes: number;
  limitBytes: number | null;
}) {
  const t = useTranslations("folderTree");
  const unlimited = !limitBytes || limitBytes <= 0;

  if (unlimited) {
    return (
      <div className="mt-1 px-1">
        <p className="text-[11px] leading-none text-muted-foreground">
          {t("spaceUsed", { used: formatFileSize(usageBytes) })}
        </p>
      </div>
    );
  }

  const pct = Math.min((usageBytes / limitBytes) * 100, 100);
  const isHigh = pct >= 90;
  const isMedium = pct >= 75;

  return (
    <div className="mt-1 px-1">
      <div className="h-1.5 w-full overflow-hidden rounded-full bg-muted">
        <div
          className={cn(
            "h-full rounded-full transition-all",
            isHigh ? "bg-destructive" : isMedium ? "bg-yellow-500" : "bg-primary/60",
          )}
          style={{ width: `${pct}%` }}
        />
      </div>
      <p
        className={cn(
          "mt-1 text-[11px] leading-none",
          isHigh ? "text-destructive" : "text-muted-foreground",
        )}
      >
        {t("spaceUsedOf", { used: formatFileSize(usageBytes), limit: formatFileSize(limitBytes) })}
      </p>
    </div>
  );
}

// ---------------------------------------------------------------------------
// Collapsed folders, remembered per browser
// ---------------------------------------------------------------------------

const COLLAPSED_FOLDERS_KEY = "rav-collapsed-folders";

function loadCollapsedFolders(): Set<string> {
  try {
    const raw = typeof window !== "undefined" ? window.localStorage.getItem(COLLAPSED_FOLDERS_KEY) : null;
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    return new Set(Array.isArray(parsed) ? parsed.filter((v): v is string => typeof v === "string") : []);
  } catch {
    return new Set();
  }
}

function saveCollapsedFolders(names: Set<string>): void {
  try {
    window.localStorage.setItem(COLLAPSED_FOLDERS_KEY, JSON.stringify([...names]));
  } catch {
    // Private mode or storage disabled: the tree just starts expanded next time.
  }
}

// ---------------------------------------------------------------------------
// FolderTree (root component)
// ---------------------------------------------------------------------------

export function FolderTree() {
  const t = useTranslations("folderTree");
  const tc = useTranslations("common");
  const tn = useTranslations("nav");
  const accountCount = useAuthStore((s) => s.accounts.length);
  const { data, isLoading, isError, refetch } = useFolders();
  const { data: quota } = useQuota();
  const setViewMode = useUiStore((s) => s.setViewMode);
  const [createDialogOpen, setCreateDialogOpen] = useState(false);
  const [renamingFolder, setRenamingFolder] = useState<string | null>(null);
  // Set of folder names that are currently collapsed.  Empty = all expanded.
  // Kept in localStorage so the tree looks the same after a reload.
  const [collapsed, setCollapsed] = useState<Set<string>>(loadCollapsedFolders);
  // Archive by year: on unless switched off; the years start collapsed.
  const { data: prefs } = useDisplayPreferences();
  const [yearsOpen, setYearsOpen] = useState<boolean>(() => loadOpen(ARCHIVE_YEARS_OPEN_KEY));
  const toggleYearsOpen = useCallback(() => {
    setYearsOpen((open) => {
      saveOpen(ARCHIVE_YEARS_OPEN_KEY, !open);
      return !open;
    });
  }, []);
  // Per-account inbox: only when other accounts deliver into the inbox; collapsed by default.
  const inboxName = useMemo(() => data?.folders.find((f) => f.name.toLowerCase() === "inbox")?.name ?? null, [data]);
  // Switched off in Settings → Reading: no entries, and nothing asked for.
  const inboxByAccount = prefs?.inbox_by_account !== false;
  const { data: inboxSources } = useFolderSources(inboxName, inboxByAccount);
  const sourcesFolder = inboxByAccount && inboxSources && inboxSources.accounts.length > 0 ? inboxName : null;
  const [sourcesOpen, setSourcesOpen] = useState<boolean>(() => loadOpen(INBOX_ACCOUNTS_OPEN_KEY));
  const toggleSourcesOpen = useCallback(() => {
    setSourcesOpen((open) => {
      saveOpen(INBOX_ACCOUNTS_OPEN_KEY, !open);
      return !open;
    });
  }, []);
  // The trash and the spam folder, which their menus offer to empty.
  const emptyKinds = useMemo(() => {
    const kinds = new Map<string, "trash" | "spam">();
    for (const f of data?.folders ?? []) {
      const kind = emptiableKind(f, data?.folders);
      if (kind) kinds.set(f.name, kind);
    }
    return kinds;
  }, [data]);
  const yearsFolder = useMemo(
    () => (data && prefs?.archive_by_year !== false ? findSpecialFolder(data.folders, "archive") : null),
    [data, prefs?.archive_by_year],
  );
  // Switched off while a year is open: show the whole folder.
  const archiveByYearOff = prefs?.archive_by_year === false;
  useEffect(() => {
    if (!archiveByYearOff) return;
    const { activeYear, activeFolder, setActiveFolder } = useUiStore.getState();
    if (activeYear !== null) setActiveFolder(activeFolder);
  }, [archiveByYearOff]);
  // The same for an account's mail in the inbox.
  useEffect(() => {
    if (inboxByAccount) return;
    const { activeSource, activeFolder, setActiveSource } = useUiStore.getState();
    if (activeSource !== null) setActiveSource(activeFolder, null);
  }, [inboxByAccount]);

  const toggleCollapsed = useCallback((name: string) => {
    setCollapsed((prev) => {
      const next = new Set(prev);
      if (next.has(name)) {
        next.delete(name);
      } else {
        next.add(name);
      }
      saveCollapsedFolders(next);
      return next;
    });
  }, []);

  // Build the folder tree only when the API data changes.
  const tree = useMemo(
    () => (data ? buildFolderTree(data.folders) : []),
    [data],
  );

  const active = useUiStore((s) => s.activeFolder);
  const save = useSavePrefs();
  const filtered = prefs?.folder_view === "unread_pinned";
  const pins = useMemo(() => new Set(prefs?.pinned_folders), [prefs?.pinned_folders]);
  const alwaysPinned = useMemo(() => alwaysPinnedFolders(data?.folders ?? []), [data]);
  const visible = useMemo(
    () => filtered ? filterFolderTree(tree, new Set([...pins, ...alwaysPinned]), active) : tree,
    [tree, filtered, pins, alwaysPinned, active]);
  const sidebar = { filtered, pins, alwaysPinned, togglePin: (name: string) =>
    save({ folder_pin: { name, pinned: !pins.has(name) } }) };

  return (
    <div className="flex h-full flex-col">
      {/* Phones and the compact layout have no rail: the global search from here. */}
      <SearchEverythingItem className="border-b border-sidebar-border p-2 lg:hidden" />
      {/* Account switcher (only with several accounts; otherwise no empty bar) */}
      {accountCount > 1 && (
        <div className="border-b border-sidebar-border p-2">
          <AccountSwitcher />
        </div>
      )}

      <div className="px-2 pt-2">
        <select aria-label={t("folderView")} value={filtered ? "unread_pinned" : "all"}
          className="w-full rounded border border-sidebar-border bg-sidebar px-2 py-1 text-sm"
          onChange={(e) => save({ folder_view: e.target.value === "all" ? "all" : "unread_pinned" })}>
          <option value="all">{t("allFolders")}</option>
          <option value="unread_pinned">{t("unreadPinned")}</option>
        </select>
      </div>
      {/* Folder list */}
      <nav className="flex-1 overflow-y-auto">
        {isLoading && <SkeletonList />}

        {isError && (
          <div className="flex flex-col items-center gap-3 px-4 py-8 text-center">
            <p className="text-sm text-muted-foreground">{t("loadFailed")}</p>
            <Button variant="outline" size="sm" onClick={() => refetch()}>
              {tc("retry")}
            </Button>
          </div>
        )}

        <div className="px-1 pt-1">
          <OutboxFolderRow />
        </div>

        {data && (
          <div className="flex flex-col gap-0.5 px-1 py-1">
            {filtered && !visible.length && <p className="px-2 text-sm text-muted-foreground">{t("noMatches")}</p>}
            <SidebarContext.Provider value={sidebar}>
              {visible.map((node) => (
                <FolderTreeNodeItem
                  key={node.folder.name}
                  node={node}
                  renamingFolder={renamingFolder}
                  setRenamingFolder={setRenamingFolder}
                  collapsed={collapsed}
                  onToggle={toggleCollapsed}
                  yearsFolder={yearsFolder}
                  yearsOpen={yearsOpen}
                  onToggleYears={toggleYearsOpen}
                  sourcesFolder={sourcesFolder}
                  sourcesOpen={sourcesOpen}
                  onToggleSources={toggleSourcesOpen}
                  emptyKinds={emptyKinds}
                />
              ))}
            </SidebarContext.Provider>
          </div>
        )}

        {/*
          * New folder, as the last row of the list: the same indent, chevron
          * spacer and icon/name gap as a top-level folder row, so its icon and
          * text line up with the folders' whether any have subfolders or not.
          */}
        <div className="px-1 pb-1">
          <button
            type="button"
            data-testid="new-folder-row"
            onClick={() => setCreateDialogOpen(true)}
            className="flex w-full items-center rounded-md text-muted-foreground transition-colors hover:bg-sidebar-foreground/10 hover:text-foreground active:bg-sidebar-foreground/15"
            style={{ paddingLeft: `${folderIndentPx(0)}px` }}
          >
            <span className="size-6 shrink-0" aria-hidden />
            <span className="flex flex-1 items-center gap-2 py-2 pr-3 text-sm">
              <FolderPlus className="size-4 shrink-0" />
              <span className="flex-1 truncate text-left">{t("newFolder")}</span>
            </span>
          </button>
        </div>

        {/* Saved searches */}
        <SavedSearchSection />

        {/* Tags section */}
        <TagSection />
      </nav>

      {/* New folder button + settings + mailbox space */}
      <div className="border-t border-sidebar-border p-2">
        {/* Where the nav rail is hidden (phones, the compact desktop layout), Settings is here. */}
        <Button
          variant="ghost"
          size="sm"
          className="lg:hidden w-full justify-start gap-2 text-muted-foreground hover:text-foreground"
          onClick={() => setViewMode("settings")}
        >
          <Settings className="size-4" />
          {tn("settings")}
        </Button>
        {quota?.usage_bytes != null && (
          <>
            <div className="my-1.5 border-t border-sidebar-border lg:hidden" />
            <MailboxSpace usageBytes={quota.usage_bytes} limitBytes={quota.limit_bytes} />
          </>
        )}
      </div>

      {/* Create folder dialog */}
      <CreateFolderDialog
        open={createDialogOpen}
        onClose={() => setCreateDialogOpen(false)}
      />
      {/* Archive a folder as tags (from a folder's menu) */}
      <ArchiveAsTagsDialog />
    </div>
  );
}

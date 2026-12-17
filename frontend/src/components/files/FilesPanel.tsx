"use client";

import { useCallback, useEffect, useMemo, useRef, useState, type ClipboardEvent, type DragEvent, type KeyboardEvent } from "react";
import { DropdownMenu } from "radix-ui";
import { toast } from "sonner";
import {
  ArrowLeft,
  ArrowUp,
  CheckSquare,
  ChevronDown,
  ChevronRight,
  Download,
  Eye,
  FilePen,
  FolderInput,
  FolderOpen,
  FolderPlus,
  FolderUp,
  Info,
  Loader2,
  Pencil,
  RotateCcw,
  Share2,
  Tag,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { Button } from "@/components/ui/button";
import { ResizeHandle } from "@/components/shared/ResizeHandle";
import { AlertDialog, choose } from "@/components/ui/AlertDialog";
import { Sheet } from "@/components/ui/Sheet";
import { AddFab } from "@/components/shared/AddFab";
import { TabDrawer } from "@/components/shared/TabDrawer";
import { useIsMobile } from "@/hooks/useIsMobile";
import { useWindowPlace } from "@/hooks/useDocumentTitle";
import { useEditFile } from "@/hooks/useEditor";
import {
  downloadFile,
  useCreateFolder,
  useCreateNewFile,
  useEmptyFileTrash,
  useFileList,
  useFileSearch,
  useFileTag,
  useFileTrash,
  useMoveFiles,
  useRecentFiles,
  useRenameFile,
  useRestoreFiles,
  useTrashFiles,
  type EachResult,
} from "@/hooks/useFiles";
import { errorMessage } from "@/lib/apiErrors";
import { collectDataTransfer, collectFileList, dragHasFiles } from "@/lib/filesUpload";
import { moveDropHandlers } from "@/lib/filesDrag";
import { defaultNewName, NEW_FILE_KINDS, type NewFileKind, type NewFileType } from "@/lib/newFiles";
import { useViewActions } from "@/lib/crossView";
import { parsePlace, placeKey, type FilesPlace } from "@/lib/filesPlace";
import { isTypingTarget } from "@/lib/shortcuts/engine";
import { translate, useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { setConflictAsk, setUploadsLocked, useUploadStore } from "@/stores/useUploadStore";
import { DemoLocked, LOCKED_CLASS, useDemo } from "@/components/shared/DemoLocked";
import { useUiStore } from "@/stores/useUiStore";
import type { FileEntry, FileSort, UploadConflict } from "@/types/files";
import { FileDetails } from "./FileDetails";
import { FileGrid, FilesViewToggle } from "./FileGrid";
import { announceDriveConnectReturn, driveConnectReturn, FilesImportDialog } from "./FilesImport";
import { FilePreview } from "./FilePreview";
import { FilesSearchBar } from "./FilesSearchBar";
import { FilesSidebar } from "./FilesSidebar";
import { FileTable, type FileAction, type RowMenu } from "./FileTable";
import { FolderPickerDialog } from "./FolderPickerDialog";
import { MailAttachmentsView } from "./MailAttachmentsView";
import { ChatFilesView } from "./ChatFilesView";
import { ImmichView } from "./ImmichView";
import { LoadMore, NameDialog, TagMenu } from "./parts";
import { NewFileMenu, NewFileSheet } from "./NewFileMenu";
import { UploadTray } from "./UploadTray";
import { ShareDialog } from "./ShareDialog";
import { SharedByMeView, SharedWithMeView } from "./SharedViews";
import { usePublicLinksEnabled, useSharingEnabled } from "@/hooks/useFileSharing";

type Pending =
  | { kind: "newFolder" }
  | { kind: "newFile"; file: NewFileKind }
  | { kind: "rename"; item: FileEntry }
  | { kind: "move"; ids: number[] }
  | { kind: "deleteForever"; ids: number[] }
  | { kind: "emptyTrash" }
  | { kind: "share"; item: FileEntry }
  | { kind: "shareId"; id: number; name: string }
  | null;

/** The conflict question of the upload tray, in the app's own dialog. */
function useUploadConflictQuestion() {
  const t = useTranslations("files.upload");
  useEffect(() => {
    setConflictAsk((name) =>
      choose<UploadConflict>({
        title: t("conflictTitle"),
        message: t("conflictMessage", { name }),
        cancelLabel: t("conflictSkip"),
        choices: [
          { value: "version", label: t("conflictVersion") },
          { value: "rename", label: t("conflictRename") },
        ],
      }),
    );
  }, [t]);
}

/**
 * The Files view (issue #79): the places (My files as a tree, Recent,
 * Trash, then mail attachments) beside the list of the place open, with
 * its search, upload (buttons, drag and drop of files and whole folders,
 * paste) and the open item's details. On a desktop rows are moved by
 * dragging them onto a folder (a row, the tree, My files or the path). On a
 * phone the places are in the ☰ drawer, a tap shows the preview, and the
 * actions are in a sheet.
 */
/** After a folder opens, clicks that would preview a file are ignored this long. */
const OPEN_GUARD_MS = 500;
/** Read only from event handlers (a click opening a file or folder). */
const clockMs = () => Date.now();

/** A pane's width: at least `min`, at most a share of the window. */
function clampPane(w: number, min: number, share: number): number {
  const max = typeof window === "undefined" ? 800 : window.innerWidth * share;
  return Math.round(Math.max(min, Math.min(w, Math.max(min, max))));
}

export function FilesPanel() {
  const t = useTranslations("files");
  const tc = useTranslations("common");
  const isMobile = useIsMobile();
  // The folder tree and the details can be dragged wider or narrower (a deep tree needs room), like Tasks' panes.
  const sidebarWidth = clampPane(useUiStore((s) => s.filesSidebarWidth), 180, 0.4);
  const detailWidth = clampPane(useUiStore((s) => s.filesDetailWidth), 260, 0.45);
  const setSidebarWidth = useUiStore((s) => s.setFilesSidebarWidth);
  const setDetailWidth = useUiStore((s) => s.setFilesDetailWidth);
  const getSidebarWidth = useCallback(() => sidebarWidth, [sidebarWidth]);
  const resizeSidebar = useCallback((w: number) => setSidebarWidth(clampPane(w, 180, 0.4)), [setSidebarWidth]);
  const getDetailWidth = useCallback(() => detailWidth, [detailWidth]);
  const resizeDetail = useCallback((w: number) => setDetailWidth(clampPane(w, 260, 0.45)), [setDetailWidth]);
  const rawPlace = useUiStore((s) => s.filesPlace);
  const setFilesPlace = useUiStore((s) => s.setFilesPlace);
  const asGrid = useUiStore((s) => s.filesView === "grid");
  const place = useMemo(() => parsePlace(rawPlace), [rawPlace]);
  const goTo = useCallback((p: FilesPlace) => setFilesPlace(placeKey(p)), [setFilesPlace]);
  const enqueue = useUploadStore((s) => s.enqueue);
  useUploadConflictQuestion();
  // The public demo: its example files can be arranged, nothing new uploaded.
  const demo = useDemo();
  useEffect(() => setUploadsLocked(demo), [demo]);

  const [sort, setSort] = useState<FileSort>("name");
  const [order, setOrder] = useState<"asc" | "desc">("asc");
  const [selected, setSelected] = useState<Set<number>>(new Set());
  const [selecting, setSelecting] = useState(false);
  // The details pane, on or off, kept across reloads.
  const showDetails = useUiStore((s) => s.filesShowDetails);
  const storeShowDetails = useUiStore((s) => s.setFilesShowDetails);
  const setShowDetails = useCallback(
    (v: boolean | ((prev: boolean) => boolean)) => storeShowDetails(typeof v === "function" ? v(useUiStore.getState().filesShowDetails) : v),
    [storeShowDetails],
  );
  const [detailsId, setDetailsId] = useState<number | null>(null);
  const [preview, setPreview] = useState<{ files: FileEntry[]; id: number } | null>(null);
  const [pending, setPending] = useState<Pending>(null);
  // Back from Google's consent for a Drive import: the import dialog again,
  // with the account just connected (Files → Import started it).
  const [driveReturn, setDriveReturn] = useState<string | null>(() => driveConnectReturn()?.email ?? null);
  const driveAnnounced = useRef(false);
  useEffect(() => {
    if (driveAnnounced.current) return;
    driveAnnounced.current = true;
    const r = driveConnectReturn();
    if (r) announceDriveConnectReturn(r);
  }, []);
  const [dragOver, setDragOver] = useState(false);
  const [crumbOver, setCrumbOver] = useState<number | "top" | null>(null);
  // The search of a virtual place (mail attachments, chat files, Immich).
  const [mailQuery, setMailQuery] = useState("");
  const virtual = place.kind === "mail" || place.kind === "chat" || place.kind === "immich" || place.kind === "shared" || place.kind === "sharing";
  const sharingOn = useSharingEnabled();
  const linksOn = usePublicLinksEnabled();
  const canShare = sharingOn || linksOn;
  const fileInput = useRef<HTMLInputElement>(null);
  const folderInput = useRef<HTMLInputElement>(null);
  const dragDepth = useRef(0);

  // A new place starts without a selection, except the file "Show in
  // folder" went to.
  const [reveal, setReveal] = useState<number | null>(null);
  const [selFor, setSelFor] = useState(rawPlace);
  if (selFor !== rawPlace) {
    setSelFor(rawPlace);
    setSelected(reveal !== null ? new Set([reveal]) : new Set());
    setReveal(null);
    setSelecting(false);
  }

  const folderId = place.kind === "folder" ? place.id : null;
  const list = useFileList(folderId, sort, order, place.kind === "folder");
  const recent = useRecentFiles(place.kind === "recent");
  const trash = useFileTrash(place.kind === "trash");
  const search = useFileSearch(place.kind === "search" ? place.query : "", place.kind === "search");
  const current = place.kind === "folder" ? list : place.kind === "recent" ? recent : place.kind === "trash" ? trash : place.kind === "search" ? search : null;
  const items = useMemo(() => current?.data?.items ?? [], [current?.data]);
  const path = place.kind === "folder" ? (list.data?.path ?? []) : [];

  // A file opened from global search: selected, its preview open, once its folder has loaded.
  const focus = useUiStore((s) => s.filesFocus);
  const [focusShown, setFocusShown] = useState<number | null>(null);
  if (focus !== null && focus !== focusShown && !current?.isPlaceholderData) {
    const item = items.find((i) => i.id === focus);
    if (item) {
      setFocusShown(focus);
      setSelected(new Set([focus]));
      if (item.kind === "file") setPreview({ files: items.filter((i) => i.kind === "file"), id: focus });
    }
  }
  useEffect(() => {
    if (focus !== null && focus === focusShown) useUiStore.getState().setFilesFocus(null);
  }, [focus, focusShown]);
  const inTrash = place.kind === "trash";

  const createFolder = useCreateFolder();
  const rename = useRenameFile();
  const move = useMoveFiles();
  const trashFiles = useTrashFiles();
  const restore = useRestoreFiles();
  const emptyTrash = useEmptyFileTrash();
  const tag = useFileTag();
  const { editorOf, edit } = useEditFile();
  const createNew = useCreateNewFile();
  const [newSheet, setNewSheet] = useState(false);

  // A double click on a folder opens it with the first click; the second
  // lands on whatever row is now under the pointer. Not a preview then.
  const folderOpenedAt = useRef(0);
  const open = (item: FileEntry) => {
    if (item.kind === "folder") {
      if (item.trashed_at === null) {
        folderOpenedAt.current = clockMs();
        goTo({ kind: "folder", id: item.id });
      }
      return;
    }
    if (clockMs() - folderOpenedAt.current < OPEN_GUARD_MS) return;
    setPreview({ files: items.filter((i) => i.kind === "file"), id: item.id });
  };

  /** The items of a change that were refused, and why (the first reason). */
  const notAllToast = ({ failed }: EachResult) => {
    if (failed.length > 0) toast.error(t("notAll", { count: failed.length, reason: errorMessage(failed[0].error) }));
  };

  const toTrash = (ids: number[]) =>
    trashFiles.mutate(ids, {
      onSuccess: (result) => {
        setSelected(new Set());
        toast.success(t("trashed", { count: result.done.length }), {
          action: { label: tc("undo"), onClick: () => restore.mutate(result.done) },
        });
        notAllToast(result);
      },
    });

  /** "Moved N items" with Undo: each moved item back to the folder it came from; then what was refused. */
  const movedToast = (result: EachResult) => {
    const back = new Map<number | null, number[]>();
    for (const id of result.done) {
      const from = items.find((i) => i.id === id);
      if (from) back.set(from.parent_id, [...(back.get(from.parent_id) ?? []), id]);
    }
    toast.success(t("moved", { count: result.done.length }), {
      action:
        back.size > 0
          ? { label: tc("undo"), onClick: () => back.forEach((group, parent) => move.mutate({ ids: group, parent })) }
          : undefined,
    });
    notAllToast(result);
  };

  /** Items dragged onto a folder (null: My files). */
  const moveInto = (ids: number[], parent: number | null) =>
    move.mutate(
      { ids, parent },
      {
        onSuccess: (result) => {
          setSelected((s) => new Set([...s].filter((id) => !result.done.includes(id))));
          movedToast(result);
        },
      },
    );

  /** A folder of the path as a drop target; `chain`: it and the folders above it. */
  const crumbDrop = (target: number | null, chain: number[]) => {
    const key = target ?? "top";
    const h = moveDropHandlers(target, chain, moveInto, (on) => setCrumbOver((c) => (on ? key : c === key ? null : c)));
    return {
      onDragOver: (e: DragEvent) => void h.onDragOver(e),
      onDragLeave: () => setCrumbOver((c) => (c === key ? null : c)),
      onDrop: (e: DragEvent) => void h.onDrop(e),
    };
  };

  const restoreIds = (ids: number[]) =>
    restore.mutate(ids, {
      onSuccess: (result) => {
        setSelected(new Set());
        toast.success(t("restored", { count: result.done.length }));
        notAllToast(result);
      },
    });

  /** A search result (or a recent file) in its folder, the tree open down to it. */
  const showInFolder = (item: FileEntry) => {
    setReveal(item.id);
    goTo({ kind: "folder", id: item.parent_id });
  };

  const showInfo = (item: FileEntry) => {
    if (isMobile) setDetailsId(item.id);
    else {
      setSelected(new Set([item.id]));
      setShowDetails(true);
    }
  };

  const actionsFor = (item: FileEntry): FileAction[] => {
    if (item.trashed_at !== null) {
      return [
        { key: "restore", label: tc("restore"), icon: <RotateCcw className="size-4" />, onSelect: () => restoreIds([item.id]) },
        { key: "info", label: t("details.title"), icon: <Info className="size-4" />, onSelect: () => showInfo(item) },
        {
          key: "forever",
          label: t("deleteForever"),
          icon: <Trash2 className="size-4" />,
          destructive: true,
          onSelect: () => setPending({ kind: "deleteForever", ids: [item.id] }),
        },
      ];
    }
    const a: FileAction[] = [];
    if (item.kind === "file") {
      a.push({ key: "preview", label: t("preview"), icon: <Eye className="size-4" />, onSelect: () => open(item) });
      if (editorOf(item.name)) a.push({ key: "edit", label: t("editor.edit"), icon: <FilePen className="size-4" />, onSelect: () => void edit({ kind: "file", file: item }) });
      a.push({ key: "download", label: tc("download"), icon: <Download className="size-4" />, onSelect: () => downloadFile(item) });
    }
    a.push(
      { key: "rename", label: tc("rename"), icon: <Pencil className="size-4" />, onSelect: () => setPending({ kind: "rename", item }) },
      { key: "move", label: t("moveTo"), icon: <FolderInput className="size-4" />, onSelect: () => setPending({ kind: "move", ids: [item.id] }) },
      ...(canShare && !demo ? [{ key: "share", label: t("share.open"), icon: <Share2 className="size-4" />, onSelect: () => setPending({ kind: "share", item }) }] : []),
      { key: "info", label: isMobile ? t("detailsAndTags") : t("details.title"), icon: <Info className="size-4" />, onSelect: () => showInfo(item) },
    );
    if (place.kind !== "folder") {
      a.push({ key: "show", label: t("showInFolder"), icon: <FolderOpen className="size-4" />, onSelect: () => showInFolder(item) });
    }
    if (isMobile) {
      a.push({
        key: "select",
        label: tc("select"),
        icon: <CheckSquare className="size-4" />,
        onSelect: () => {
          setSelecting(true);
          setSelected(new Set([item.id]));
        },
      });
    }
    a.push({ key: "trash", label: t("moveToTrash"), icon: <Trash2 className="size-4" />, destructive: true, onSelect: () => toTrash([item.id]) });
    return a;
  };

  // Uploads land in the folder open (the top elsewhere).
  const uploadTarget = folderId;
  const canUpload = place.kind === "folder";
  // New documents: in a folder of My files, of the kinds whose editor
  // works here (none without the editors, as Edit decides).
  const newKinds = canUpload ? NEW_FILE_KINDS.filter((k) => editorOf(`new.${k.ext}`)) : [];
  const pickNew = (file: NewFileKind) => setPending({ kind: "newFile", file });
  // The command palette's New and Upload, from any view (lib/crossView): offered in a folder of My files.
  const newAction = (type: NewFileType) => {
    const kind = newKinds.find((k) => k.type === type);
    return kind ? () => pickNew(kind) : undefined;
  };
  useViewActions(
    canUpload && !demo
      ? {
          "files.newDocument": newAction("document"),
          "files.newSpreadsheet": newAction("spreadsheet"),
          "files.newPresentation": newAction("presentation"),
          "files.upload": () => fileInput.current?.click(),
        }
      : {},
  );

  const onDragEnter = (e: DragEvent) => {
    if (!canUpload || !dragHasFiles(e)) return;
    dragDepth.current += 1;
    setDragOver(true);
  };
  const onDragLeave = (e: DragEvent) => {
    if (!canUpload || !dragHasFiles(e)) return;
    dragDepth.current = Math.max(0, dragDepth.current - 1);
    if (dragDepth.current === 0) setDragOver(false);
  };
  const onDragOver = (e: DragEvent) => {
    if (!canUpload || !dragHasFiles(e)) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = "copy";
  };
  const onDrop = (e: DragEvent) => {
    dragDepth.current = 0;
    setDragOver(false);
    if (!canUpload || !dragHasFiles(e)) return;
    e.preventDefault();
    void collectDataTransfer(e.dataTransfer).then((u) => u.items.length + u.emptyFolders.length > 0 && enqueue(u, uploadTarget));
  };
  const onPaste = (e: ClipboardEvent) => {
    if (!canUpload || isTypingTarget(e.target as Element) || !e.clipboardData?.files.length) return;
    e.preventDefault();
    enqueue(collectFileList(e.clipboardData.files), uploadTarget);
  };
  // Up a folder, with the folder one came from selected there.
  const canGoUp = place.kind === "folder" && place.id !== null;
  const goUp = () => {
    if (place.kind !== "folder" || place.id === null) return;
    setReveal(place.id);
    goTo({ kind: "folder", id: path.length > 1 ? path[path.length - 2].id : null });
  };

  const onKeyDown = (e: KeyboardEvent) => {
    // Keys in an open menu are the menu's (Escape closes it, not the selection),
    // and keys in the preview are the preview's: they bubble here through the
    // portal, and Delete would trash the file behind it, Backspace go up.
    if (isTypingTarget(e.target as Element) || (e.target as Element).closest?.("[role=menu]") || pending || preview) return;
    // Backspace or Alt+↑: up a folder, as in file managers.
    if (canGoUp && (e.key === "Backspace" || (e.altKey && e.key === "ArrowUp"))) {
      e.preventDefault();
      goUp();
      return;
    }
    if (selected.size === 0) return;
    if (e.key === "Delete" && !inTrash && !virtual) {
      e.preventDefault();
      toTrash([...selected]);
    } else if (e.key === "F2" && selected.size === 1) {
      const item = items.find((i) => selected.has(i.id));
      if (item && item.trashed_at === null) {
        e.preventDefault();
        setPending({ kind: "rename", item });
      }
    } else if (e.key === "Escape") {
      setSelected(new Set());
      setSelecting(false);
    }
  };

  const selectedItems = items.filter((i) => selected.has(i.id));
  const tagCounts = new Map<string, number>();
  for (const i of selectedItems) for (const x of i.tags) tagCounts.set(x.id, (tagCounts.get(x.id) ?? 0) + 1);
  const appliedAll = new Set([...tagCounts].filter(([, n]) => n === selectedItems.length).map(([id]) => id));
  const appliedSome = new Set([...tagCounts].filter(([, n]) => n < selectedItems.length).map(([id]) => id));

  /**
   * A row's context menu: its own actions, or, when it is one of several
   * selected, what the selection bar does (download, move, tag, trash; in
   * the trash restore and delete forever).
   */
  const menuFor = (item: FileEntry): RowMenu => {
    if (!selected.has(item.id) || selected.size < 2) return { label: t("actionsFor", { name: item.name }), actions: actionsFor(item) };
    const ids = [...selected];
    const base = { label: t("selectionActions"), heading: t("selected", { count: ids.length }) };
    if (inTrash) {
      return {
        ...base,
        actions: [
          { key: "restore", label: tc("restore"), icon: <RotateCcw className="size-4" />, onSelect: () => restoreIds(ids) },
          { key: "forever", label: t("deleteForever"), icon: <Trash2 className="size-4" />, destructive: true, onSelect: () => setPending({ kind: "deleteForever", ids }) },
        ],
      };
    }
    const files = selectedItems.filter((i) => i.kind === "file");
    const actions: FileAction[] = [];
    if (files.length > 0) actions.push({ key: "download", label: tc("download"), icon: <Download className="size-4" />, onSelect: () => files.forEach((i) => downloadFile(i)) });
    actions.push(
      { key: "move", label: t("moveTo"), icon: <FolderInput className="size-4" />, onSelect: () => setPending({ kind: "move", ids }) },
      { key: "trash", label: t("moveToTrash"), icon: <Trash2 className="size-4" />, destructive: true, onSelect: () => toTrash(ids) },
    );
    return { ...base, actions, tags: { applied: appliedAll, partly: appliedSome, onToggle: (x, on) => tag.mutate({ ids, tagId: x.id, on }) } };
  };

  const detailsFor = showDetails && !isMobile ? (selected.size === 1 ? [...selected][0] : folderId) : null;
  const title =
    place.kind === "folder"
      ? (path[path.length - 1]?.name ?? t("myFiles"))
      : place.kind === "recent"
        ? t("recent")
        : place.kind === "trash"
          ? t("trash")
          : place.kind === "mail"
            ? t("mailAttachments")
            : place.kind === "chat"
              ? t("chatFiles")
              : place.kind === "immich"
                ? t("immich.place")
                : place.kind === "shared"
                  ? t("share.sharedWithMe")
                  : place.kind === "sharing"
                    ? t("share.sharedByMe")
                    : t("searchResults");

  // The window title names the folder (not the top of My files) or the place.
  useWindowPlace(
    "files",
    place.kind === "search" ? t("searchTitle", { query: place.query }) : place.kind === "folder" && path.length === 0 ? null : title,
  );

  const sidebar = (close?: () => void) => (
    <FilesSidebar
      place={place}
      openPath={path.map((c) => c.id)}
      onMoveInto={moveInto}
      onPlace={(p) => {
        close?.();
        goTo(p);
      }}
    />
  );

  const uploadButtons = canUpload && (
    <>
      <input
        ref={fileInput}
        type="file"
        multiple
        hidden
        data-testid="files-upload-input"
        onChange={(e) => {
          if (e.target.files?.length) enqueue(collectFileList(e.target.files), uploadTarget);
          e.target.value = "";
        }}
      />
      <input
        ref={folderInput}
        type="file"
        hidden
        // The folder picker: each file comes with its path in the folder.
        {...({ webkitdirectory: "", directory: "" } as Record<string, string>)}
        onChange={(e) => {
          if (e.target.files?.length) enqueue(collectFileList(e.target.files), uploadTarget);
          e.target.value = "";
        }}
      />
    </>
  );

  const body = () => {
    if (place.kind === "mail") return <MailAttachmentsView isMobile={isMobile} query={mailQuery} />;
    if (place.kind === "chat") return <ChatFilesView isMobile={isMobile} query={mailQuery} />;
    if (place.kind === "immich") return <ImmichView isMobile={isMobile} query={mailQuery} />;
    if (place.kind === "shared") return <SharedWithMeView />;
    if (place.kind === "sharing") return <SharedByMeView onOpenItem={(id, name) => setPending({ kind: "shareId", id, name })} />;
    if (current?.isLoading) {
      return (
        <div className="flex justify-center p-6">
          <Loader2 className="size-5 animate-spin text-muted-foreground" />
        </div>
      );
    }
    if (current?.isError) return <p className="p-6 text-center text-sm text-muted-foreground">{(current.error as Error)?.message}</p>;
    if (items.length === 0) {
      const empty =
        place.kind === "trash" ? t("emptyTrashText") : place.kind === "search" ? t("noResults") : place.kind === "recent" ? t("emptyRecent") : isMobile ? t("emptyFolderMobile") : t("emptyFolder");
      return <p className="p-8 text-center text-sm text-muted-foreground" data-testid="files-empty">{empty}</p>;
    }
    if (asGrid) {
      return (
        <FileGrid
          items={items}
          isMobile={isMobile}
          selected={selected}
          onSelect={(ids) => setSelected(ids)}
          onOpen={open}
          actionsFor={actionsFor}
          label={title}
          selecting={selecting}
          dropOnFolders={place.kind === "folder"}
          onMoveInto={inTrash ? undefined : moveInto}
          menuFor={menuFor}
        />
      );
    }
    return (
      <FileTable
        items={items}
        isMobile={isMobile}
        selected={selected}
        onSelect={(ids) => setSelected(ids)}
        onOpen={open}
        actionsFor={actionsFor}
        showPath={place.kind !== "folder"}
        onShowInFolder={place.kind !== "folder" && place.kind !== "trash" ? showInFolder : undefined}
        sort={place.kind === "folder" ? sort : undefined}
        order={order}
        onSort={
          place.kind === "folder"
            ? (s, o) => {
                setSort(s);
                setOrder(o);
              }
            : undefined
        }
        label={title}
        selecting={selecting}
        dropOnFolders={place.kind === "folder"}
        onMoveInto={inTrash ? undefined : moveInto}
        menuFor={menuFor}
      />
    );
  };

  /** Folders and search results come a page at a time. */
  const paged = place.kind === "folder" ? list : place.kind === "search" ? search : null;
  const more = () => {
    if (paged?.hasNextPage && !paged.isFetchingNextPage) void paged.fetchNextPage();
  };
  const listBody = () => {
    const rows = body();
    if (!paged?.data || items.length === 0) return rows;
    return (
      <>
        {rows}
        <LoadMore shown={items.length} total={paged.data.total} hasMore={!!paged.hasNextPage} loading={paged.isFetchingNextPage} onMore={more} />
      </>
    );
  };

  return (
    <div className="flex h-full min-w-0 flex-1" data-testid="files-panel" onKeyDown={onKeyDown} onPaste={onPaste}>
      {!isMobile && (
        <>
          <aside className="flex shrink-0 flex-col border-r border-border bg-sidebar" style={{ width: sidebarWidth }}>
            {sidebar()}
          </aside>
          <ResizeHandle getSize={getSidebarWidth} setSize={resizeSidebar} />
        </>
      )}
      <section
        className="relative flex min-h-0 min-w-0 flex-1 flex-col"
        aria-label={title}
        onDragEnter={onDragEnter}
        onDragLeave={onDragLeave}
        onDragOver={onDragOver}
        onDrop={onDrop}
      >
        <header className="@container/fileshead flex min-h-14 items-center gap-1 border-b border-border px-2 py-2 sm:px-4">
          {isMobile && <TabDrawer title={t("title")}>{(close) => sidebar(close)}</TabDrawer>}
          {isMobile && canGoUp && (
            <Button variant="ghost" size="icon" aria-label={t("up")} onClick={goUp}>
              <ArrowLeft className="size-5" />
            </Button>
          )}
          {!isMobile && canGoUp && (
            <Button variant="ghost" size="icon-sm" aria-label={t("up")} title={`${t("up")} (Backspace)`} onClick={goUp} data-testid="files-up">
              <ArrowUp className="size-4" />
            </Button>
          )}
          {place.kind === "folder" && !isMobile ? (
            <nav aria-label={t("path")} className="flex min-w-0 flex-1 items-center gap-0.5 text-sm">
              <button
                type="button"
                onClick={() => goTo({ kind: "folder", id: null })}
                className={cn("shrink-0 rounded px-1.5 py-0.5 hover:bg-accent", path.length === 0 && "font-semibold", crumbOver === "top" && "ring-2 ring-primary")}
                aria-current={path.length === 0 ? "location" : undefined}
                {...crumbDrop(null, [])}
              >
                {t("myFiles")}
              </button>
              {path.map((c, i) => (
                <span key={c.id} className="flex min-w-0 items-center gap-0.5">
                  <ChevronRight className="size-3.5 shrink-0 text-muted-foreground" aria-hidden />
                  <button
                    type="button"
                    onClick={() => goTo({ kind: "folder", id: c.id })}
                    className={cn("min-w-0 truncate rounded px-1.5 py-0.5 hover:bg-accent", i === path.length - 1 && "font-semibold", crumbOver === c.id && "ring-2 ring-primary")}
                    aria-current={i === path.length - 1 ? "location" : undefined}
                    {...crumbDrop(c.id, path.slice(0, i + 1).map((p) => p.id))}
                  >
                    {c.name}
                  </button>
                </span>
              ))}
            </nav>
          ) : (
            <h1 className="min-w-0 flex-1 truncate px-1 text-sm font-semibold">{title}</h1>
          )}
          {uploadButtons}
          {canUpload && (
            <Button variant="ghost" size={isMobile ? "icon" : "sm"} aria-label={t("newFolder")} title={t("newFolder")} onClick={() => setPending({ kind: "newFolder" })}>
              <FolderPlus className="size-4" />
              {!isMobile && <span className="hidden @3xl/fileshead:inline">{t("newFolder")}</span>}
            </Button>
          )}
          {!isMobile && <NewFileMenu kinds={newKinds} demo={demo} onPick={pickNew} />}
          {canUpload && !isMobile && demo && (
            <DemoLocked reason="lockedUploads" note="popover">
              {(locked) => (
                <Button size="sm" className={LOCKED_CLASS} {...locked}>
                  <Upload className="size-4" />
                  {tc("upload")}
                </Button>
              )}
            </DemoLocked>
          )}
          {canUpload && !isMobile && !demo && (
            <DropdownMenu.Root>
              <DropdownMenu.Trigger asChild>
                <Button size="sm" aria-label={tc("upload")} title={tc("upload")} data-testid="files-upload-button">
                  <Upload className="size-4" />
                  <span className="hidden @2xl/fileshead:inline">{tc("upload")}</span>
                  <ChevronDown className="size-3.5" />
                </Button>
              </DropdownMenu.Trigger>
              <DropdownMenu.Portal>
                <DropdownMenu.Content align="end" sideOffset={4} className="z-50 min-w-44 rounded-md border border-border bg-popover p-1 shadow-md">
                  <DropdownMenu.Item
                    onSelect={() => fileInput.current?.click()}
                    className="flex cursor-pointer items-center gap-2 rounded px-2 py-1.5 text-sm outline-none data-[highlighted]:bg-accent"
                  >
                    <Upload className="size-4" />
                    {t("uploadFiles")}
                  </DropdownMenu.Item>
                  <DropdownMenu.Item
                    onSelect={() => folderInput.current?.click()}
                    className="flex cursor-pointer items-center gap-2 rounded px-2 py-1.5 text-sm outline-none data-[highlighted]:bg-accent"
                  >
                    <FolderUp className="size-4" />
                    {t("uploadFolder")}
                  </DropdownMenu.Item>
                </DropdownMenu.Content>
              </DropdownMenu.Portal>
            </DropdownMenu.Root>
          )}
          {inTrash && items.length > 0 && (
            <Button variant="outline" size="sm" onClick={() => setPending({ kind: "emptyTrash" })}>
              <Trash2 className="size-4" />
              {t("emptyTrash")}
            </Button>
          )}
          {place.kind !== "immich" && <FilesViewToggle place={place.kind === "mail" || place.kind === "chat" ? place.kind : undefined} />}
          {!isMobile && !virtual && (
            <Button
              variant="ghost"
              size="icon-sm"
              aria-pressed={showDetails}
              aria-label={t("details.title")}
              title={t("details.title")}
              onClick={() => setShowDetails((s) => !s)}
            >
              <Info className="size-4" />
            </Button>
          )}
        </header>
        {/* The selection bar lies over the search bar, so the list does not move when a row is selected. */}
        <div className="relative">
          <FilesSearchBar
            value={place.kind === "search" ? place.query : virtual ? mailQuery : ""}
          onSearch={(q) => {
            if (virtual) setMailQuery(q);
            else if (q) goTo({ kind: "search", query: q });
            else if (place.kind === "search") goTo({ kind: "folder", id: null });
          }}
        />
        {selected.size > 0 && !virtual && (
          <div className="absolute inset-0 z-10 flex items-center gap-1 overflow-hidden border-b border-border bg-[color-mix(in_oklab,var(--primary)_5%,var(--background))] px-2 sm:px-4" role="toolbar" aria-label={t("selectionActions")} data-testid="files-selection-bar">
            <Button variant="ghost" size="icon-sm" aria-label={t("clearSelection")} onClick={() => (setSelected(new Set()), setSelecting(false))}>
              <X className="size-4" />
            </Button>
            <span className="mr-auto text-sm font-medium">{t("selected", { count: selected.size })}</span>
            {inTrash ? (
              <>
                <Button variant="ghost" size="sm" onClick={() => restoreIds([...selected])}>
                  <RotateCcw className="size-4" />
                  {tc("restore")}
                </Button>
                <Button variant="ghost" size="sm" className="text-destructive" onClick={() => setPending({ kind: "deleteForever", ids: [...selected] })}>
                  <Trash2 className="size-4" />
                  {t("deleteForever")}
                </Button>
              </>
            ) : (
              <>
                {selectedItems.some((i) => i.kind === "file") && (
                  <Button variant="ghost" size={isMobile ? "icon-sm" : "sm"} aria-label={tc("download")} onClick={() => selectedItems.filter((i) => i.kind === "file").forEach((i) => downloadFile(i))}>
                    <Download className="size-4" />
                    {!isMobile && tc("download")}
                  </Button>
                )}
                <Button variant="ghost" size={isMobile ? "icon-sm" : "sm"} aria-label={t("moveTo")} onClick={() => setPending({ kind: "move", ids: [...selected] })}>
                  <FolderInput className="size-4" />
                  {!isMobile && t("moveTo")}
                </Button>
                <TagMenu
                  align="end"
                  applied={appliedAll}
                  partly={appliedSome}
                  onToggle={(x, on) => tag.mutate({ ids: [...selected], tagId: x.id, on })}
                  trigger={
                    <Button variant="ghost" size={isMobile ? "icon-sm" : "sm"} aria-label={t("tagSelected")}>
                      <Tag className="size-4" />
                      {!isMobile && t("tag")}
                    </Button>
                  }
                />
                <Button variant="ghost" size={isMobile ? "icon-sm" : "sm"} className="text-destructive" aria-label={t("moveToTrash")} onClick={() => toTrash([...selected])}>
                  <Trash2 className="size-4" />
                  {!isMobile && tc("delete")}
                </Button>
              </>
            )}
          </div>
        )}
        </div>
        <div className="min-h-0 flex-1 overflow-y-auto" data-testid="files-list">
          {listBody()}
        </div>
        {dragOver && (
          <div className="pointer-events-none absolute inset-2 z-20 flex items-center justify-center rounded-lg border-2 border-dashed border-primary bg-primary/5" data-testid="files-drop-overlay">
            <p className="rounded-md bg-background px-3 py-2 text-sm font-medium shadow">{t("dropHere", { folder: path[path.length - 1]?.name ?? t("myFiles") })}</p>
          </div>
        )}
        {isMobile && canUpload && (
          <AddFab
            label={newKinds.length > 0 ? t("new.fabLabel") : t("uploadFiles")}
            onClick={() => (demo ? toast.info(translate("demo")("lockedUploads")) : newKinds.length > 0 ? setNewSheet(true) : fileInput.current?.click())}
            covered={selected.size > 0 || newSheet}
            testId="files-fab"
          />
        )}
      </section>
      {(detailsFor !== null || (showDetails && !isMobile && !virtual)) && <ResizeHandle reverse getSize={getDetailWidth} setSize={resizeDetail} />}
      {detailsFor !== null && (
        <aside className="shrink-0 border-l border-border" style={{ width: detailWidth }} aria-label={t("details.title")}>
          <FileDetails key={detailsFor} id={detailsFor} onClose={() => setShowDetails(false)} className="h-full" />
        </aside>
      )}
      {showDetails && !isMobile && detailsFor === null && !virtual && (
        // Nothing selected and no folder open (the top of My files, Recent,
        // Trash, a search): say what the panel is for instead of nothing.
        <aside className="shrink-0 border-l border-border p-4" style={{ width: detailWidth }} aria-label={t("details.title")} data-testid="file-details-empty">
          <div className="flex items-center justify-between gap-2">
            <h2 className="text-sm font-semibold">{t("details.title")}</h2>
            <Button variant="ghost" size="icon-sm" aria-label={tc("close")} onClick={() => setShowDetails(false)}>
              <X className="size-4" />
            </Button>
          </div>
          <p className="mt-3 text-sm text-muted-foreground">{t("details.pick")}</p>
        </aside>
      )}
      {isMobile && detailsId !== null && (
        <Sheet open onClose={() => setDetailsId(null)} title={t("details.title")} testId="file-details-sheet" className="max-h-[85dvh]">
          <FileDetails id={detailsId} />
        </Sheet>
      )}
      {preview && (
        <FilePreview
          // The list as it is now (a saved edit's new version, its new etag), else as it was when opened.
          files={preview.files.map((f) => items.find((i) => i.id === f.id) ?? f)}
          initial={preview.id}
          onClose={() => setPreview(null)}
        />
      )}
      {pending?.kind === "newFolder" && (
        <NameDialog
          title={t("newFolder")}
          label={t("folderName")}
          confirmLabel={tc("create")}
          pending={createFolder.isPending}
          onClose={() => setPending(null)}
          onSubmit={(name) => createFolder.mutate({ parent: folderId, name }, { onSuccess: () => setPending(null) })}
        />
      )}
      {newSheet && <NewFileSheet kinds={newKinds} onUpload={() => fileInput.current?.click()} onPick={pickNew} onClose={() => setNewSheet(false)} />}
      {pending?.kind === "newFile" && (
        <NameDialog
          title={t(`new.title.${pending.file.type}`)}
          label={t("name")}
          initial={defaultNewName(pending.file, t(`new.untitled.${pending.file.type}`))}
          confirmLabel={tc("create")}
          pending={createNew.isPending}
          onClose={() => setPending(null)}
          onSubmit={(name) =>
            createNew.mutate(
              { type: pending.file.type, parent: folderId, name },
              {
                onSuccess: (file) => {
                  setPending(null);
                  void edit({ kind: "file", file });
                },
              },
            )
          }
        />
      )}
      {pending?.kind === "rename" && (
        <NameDialog
          title={t("renameTitle", { name: pending.item.name })}
          label={t("name")}
          initial={pending.item.name}
          confirmLabel={tc("rename")}
          pending={rename.isPending}
          onClose={() => setPending(null)}
          onSubmit={(name) =>
            name === pending.item.name ? setPending(null) : rename.mutate({ id: pending.item.id, name }, { onSuccess: () => setPending(null) })
          }
        />
      )}
      {pending?.kind === "move" && (
        <FolderPickerDialog
          title={t("moveTitle", { count: pending.ids.length })}
          confirmLabel={t("moveHere")}
          initial={folderId}
          exclude={pending.ids}
          pending={move.isPending}
          onClose={() => setPending(null)}
          onPick={(to) =>
            move.mutate(
              { ids: pending.ids, parent: to },
              {
                onSuccess: (result) => {
                  movedToast(result);
                  setPending(null);
                  setSelected(new Set());
                },
              },
            )
          }
        />
      )}
      {pending?.kind === "deleteForever" && (
        <AlertDialog
          title={t("deleteForeverTitle", { count: pending.ids.length })}
          description={t("deleteForeverText")}
          confirmLabel={t("deleteForever")}
          destructive
          pending={emptyTrash.isPending}
          onCancel={() => setPending(null)}
          onConfirm={() =>
            emptyTrash.mutate(pending.ids, {
              onSuccess: () => {
                setPending(null);
                setSelected(new Set());
              },
            })
          }
        />
      )}
      {pending?.kind === "emptyTrash" && (
        <AlertDialog
          title={t("emptyTrashTitle")}
          description={t("emptyTrashConfirm", { count: items.length })}
          confirmLabel={t("emptyTrash")}
          destructive
          pending={emptyTrash.isPending}
          onCancel={() => setPending(null)}
          onConfirm={() => emptyTrash.mutate(undefined, { onSuccess: () => setPending(null) })}
        />
      )}
      {driveReturn !== null && (
        <FilesImportDialog connected={driveReturn} onClose={() => setDriveReturn(null)} onOpenFolder={(id) => goTo({ kind: "folder", id })} />
      )}
      {pending?.kind === "share" && <ShareDialog item={pending.item} onClose={() => setPending(null)} />}
      {pending?.kind === "shareId" && <ShareDialog item={{ id: pending.id, name: pending.name }} onClose={() => setPending(null)} />}
      <UploadTray />
    </div>
  );
}

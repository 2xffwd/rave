"use client";

import { useState, type DragEvent } from "react";
import { useQuery } from "@tanstack/react-query";
import { ChevronDown, ChevronRight, Clock, HardDrive, Import, Link2, MessageCircle, Paperclip, Trash2, Users } from "lucide-react";
import { apiGet } from "@/lib/api";
import { useFilesUsage, useSubfolders } from "@/hooks/useFiles";
import { usePublicLinksEnabled, useSharingEnabled } from "@/hooks/useFileSharing";
import { collectDataTransfer, dragHasFiles } from "@/lib/filesUpload";
import { moveDropHandlers } from "@/lib/filesDrag";
import { useUploadStore } from "@/stores/useUploadStore";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { FilesPlace } from "@/lib/filesPlace";
import { FileTypeIcon, fileSize } from "./parts";
import { FilesImportDialog } from "./FilesImport";
import { ImmichIcon } from "./ImmichView";
import { useImmichAccount } from "@/hooks/useImmich";

const ITEM = "flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm hover:bg-sidebar-foreground/10";
const ACTIVE = "bg-sidebar-accent font-medium";

type MoveInto = (ids: number[], target: number | null) => void;

/**
 * Files and folders dropped on a place of the sidebar go up into that
 * folder; items dragged from the list move there (`chain`: the folder and
 * those above it, which a folder cannot go into).
 */
function useDropInto(folder: number | null, chain: number[], onMoveInto?: MoveInto) {
  const enqueue = useUploadStore((s) => s.enqueue);
  const [over, setOver] = useState(false);
  const move = onMoveInto && moveDropHandlers(folder, chain, onMoveInto, setOver);
  return {
    over,
    props: {
      onDragOver: (e: DragEvent) => {
        if (move && move.onDragOver(e)) return;
        if (!dragHasFiles(e)) return;
        e.preventDefault();
        e.stopPropagation();
        e.dataTransfer.dropEffect = "copy";
        setOver(true);
      },
      onDragLeave: () => setOver(false),
      onDrop: (e: DragEvent) => {
        if (move && move.onDrop(e)) return;
        if (!dragHasFiles(e)) return;
        e.preventDefault();
        e.stopPropagation();
        setOver(false);
        void collectDataTransfer(e.dataTransfer).then((u) => enqueue(u, folder));
      },
    },
  };
}

/** A folder of the tree, its subfolders loaded when it is opened. */
function TreeNode({
  id,
  name,
  depth,
  activeId,
  openPath,
  onOpen,
  above,
  onMoveInto,
}: {
  id: number;
  name: string;
  depth: number;
  activeId: number | null;
  openPath: number[];
  onOpen: (id: number) => void;
  /** The folders above this one. */
  above: number[];
  onMoveInto?: MoveInto;
}) {
  const t = useTranslations("files");
  const onPath = openPath.includes(id);
  const [expanded, setExpanded] = useState(onPath);
  // Going to a folder further down (Show in folder, a breadcrumb) opens the
  // tree down to it; a folder closed by hand stays closed until then.
  const [wasOnPath, setWasOnPath] = useState(onPath);
  if (onPath !== wasOnPath) {
    setWasOnPath(onPath);
    if (onPath) setExpanded(true);
  }
  const { folders } = useSubfolders(id, expanded);
  const chain = [id, ...above];
  const drop = useDropInto(id, chain, onMoveInto);
  return (
    <li>
      <div
        className={cn(ITEM, "gap-1 py-1", activeId === id && ACTIVE, drop.over && "ring-2 ring-primary")}
        style={{ paddingLeft: `${0.25 + depth * 0.9}rem` }}
        {...drop.props}
      >
        <button
          type="button"
          onClick={() => setExpanded((x) => !x)}
          className="rounded p-0.5 text-muted-foreground hover:bg-accent"
          aria-label={expanded ? t("collapseFolder", { name }) : t("expandFolder", { name })}
          aria-expanded={expanded}
        >
          {expanded ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
        </button>
        <button type="button" onClick={() => onOpen(id)} className="flex min-w-0 flex-1 items-center gap-2 text-left" aria-current={activeId === id ? "page" : undefined}>
          <FileTypeIcon type="folder" />
          <span className="min-w-0 truncate">{name}</span>
        </button>
      </div>
      {expanded && folders.length > 0 && (
        <ul>
          {folders.map((f) => (
            <TreeNode key={f.id} id={f.id} name={f.name} depth={depth + 1} activeId={activeId} openPath={openPath} onOpen={onOpen} above={chain} onMoveInto={onMoveInto} />
          ))}
        </ul>
      )}
    </li>
  );
}

/** What the Files view's places are: My files (a tree), Recent, Trash, then mail attachments (and chat files and Immich when there are). */
export function FilesSidebar({
  place,
  openPath,
  onPlace,
  onMoveInto,
}: {
  place: FilesPlace;
  /** The folders down to the one open, so the tree shows it. */
  openPath: number[];
  onPlace: (place: FilesPlace) => void;
  /** Items dragged from the list onto My files or a folder of the tree move there. */
  onMoveInto?: MoveInto;
}) {
  const t = useTranslations("files");
  const { folders } = useSubfolders(null);
  const sharing = useSharingEnabled();
  const links = usePublicLinksEnabled();
  const usage = useFilesUsage();
  const drop = useDropInto(null, [], onMoveInto);
  const [importing, setImporting] = useState(false);
  // Chat files: listed once the server has them (`available`).
  const chat = useQuery({
    queryKey: ["files", "chat-files"],
    queryFn: () => apiGet<{ items: unknown[]; available: boolean }>("/files/sources/chat-files?limit=1"),
    staleTime: 60 * 60_000,
  });
  // Immich: when the user connected a server (Settings → Accounts).
  const immich = useImmichAccount();
  const activeFolder = place.kind === "folder" ? place.id : null;
  const quota = usage.data?.quota_bytes ?? null;
  const used = usage.data?.used_bytes ?? 0;

  return (
    <nav aria-label={t("places")} className="flex min-h-0 flex-1 flex-col" data-testid="files-sidebar">
      <div className="min-h-0 flex-1 overflow-y-auto px-2 py-2">
        <ul className="space-y-0.5">
          <li>
            <button
              type="button"
              onClick={() => onPlace({ kind: "folder", id: null })}
              className={cn(ITEM, place.kind === "folder" && place.id === null && ACTIVE, drop.over && "ring-2 ring-primary")}
              aria-current={place.kind === "folder" && place.id === null ? "page" : undefined}
              {...drop.props}
            >
              <HardDrive className="size-4 shrink-0 text-muted-foreground" aria-hidden />
              {t("myFiles")}
            </button>
            {folders.length > 0 && (
              <ul aria-label={t("myFiles")}>
                {folders.map((f) => (
                  <TreeNode
                    key={f.id}
                    id={f.id}
                    name={f.name}
                    depth={1}
                    activeId={activeFolder}
                    openPath={openPath}
                    onOpen={(id) => onPlace({ kind: "folder", id })}
                    above={[]}
                    onMoveInto={onMoveInto}
                  />
                ))}
              </ul>
            )}
          </li>
          <li>
            <button type="button" onClick={() => onPlace({ kind: "recent" })} className={cn(ITEM, place.kind === "recent" && ACTIVE)} aria-current={place.kind === "recent" ? "page" : undefined}>
              <Clock className="size-4 shrink-0 text-muted-foreground" aria-hidden />
              {t("recent")}
            </button>
          </li>
          {sharing && (
            <li>
              <button type="button" onClick={() => onPlace({ kind: "shared" })} className={cn(ITEM, place.kind === "shared" && ACTIVE)} aria-current={place.kind === "shared" ? "page" : undefined}>
                <Users className="size-4 shrink-0 text-muted-foreground" aria-hidden />
                {t("share.sharedWithMe")}
              </button>
            </li>
          )}
          {(sharing || links) && (
            <li>
              <button type="button" onClick={() => onPlace({ kind: "sharing" })} className={cn(ITEM, place.kind === "sharing" && ACTIVE)} aria-current={place.kind === "sharing" ? "page" : undefined}>
                <Link2 className="size-4 shrink-0 text-muted-foreground" aria-hidden />
                {t("share.sharedByMe")}
              </button>
            </li>
          )}
          <li>
            <button type="button" onClick={() => onPlace({ kind: "trash" })} className={cn(ITEM, place.kind === "trash" && ACTIVE)} aria-current={place.kind === "trash" ? "page" : undefined}>
              <Trash2 className="size-4 shrink-0 text-muted-foreground" aria-hidden />
              {t("trash")}
            </button>
          </li>
        </ul>
        <div aria-hidden className="my-2 h-px bg-border" />
        <p className="px-2 pb-1 text-[11px] font-medium uppercase tracking-wide text-muted-foreground">{t("fromElsewhere")}</p>
        <ul className="space-y-0.5">
          <li>
            <button type="button" onClick={() => onPlace({ kind: "mail" })} className={cn(ITEM, place.kind === "mail" && ACTIVE)} aria-current={place.kind === "mail" ? "page" : undefined}>
              <Paperclip className="size-4 shrink-0 text-muted-foreground" aria-hidden />
              {t("mailAttachments")}
            </button>
          </li>
          {chat.data?.available && (
            <li>
              <button type="button" onClick={() => onPlace({ kind: "chat" })} className={cn(ITEM, place.kind === "chat" && ACTIVE)} aria-current={place.kind === "chat" ? "page" : undefined}>
                <MessageCircle className="size-4 shrink-0 text-muted-foreground" aria-hidden />
                {t("chatFiles")}
              </button>
            </li>
          )}
          {immich.data?.account && (
            <li>
              <button type="button" onClick={() => onPlace({ kind: "immich" })} className={cn(ITEM, place.kind === "immich" && ACTIVE)} aria-current={place.kind === "immich" ? "page" : undefined}>
                <ImmichIcon className="size-4 shrink-0 text-muted-foreground" aria-hidden />
                {t("immich.place")}
              </button>
            </li>
          )}
        </ul>
        {/* Import is an action, not a place: apart, below the places. */}
        <ul className="mt-3">
          <li>
            <button type="button" onClick={() => setImporting(true)} className={ITEM} data-testid="files-import-open">
              <Import className="size-4 shrink-0 text-muted-foreground" aria-hidden />
              {t("import.open")}
            </button>
          </li>
        </ul>
      </div>
      {importing && <FilesImportDialog onClose={() => setImporting(false)} onOpenFolder={(id) => onPlace({ kind: "folder", id })} />}
      {usage.data && (
        <div className="border-t border-border px-4 py-3" data-testid="files-usage">
          {quota ? (
            <>
              <div
                role="meter"
                aria-label={t("usageLabel")}
                aria-valuemin={0}
                aria-valuemax={quota}
                aria-valuenow={Math.min(used, quota)}
                className="h-1.5 overflow-hidden rounded-full bg-muted"
              >
                <div className={cn("h-full rounded-full", used / quota > 0.9 ? "bg-destructive" : "bg-primary")} style={{ width: `${Math.min(100, (used / quota) * 100)}%` }} />
              </div>
              <p className="mt-1.5 text-xs text-muted-foreground">{t("usageOf", { used: fileSize(used), quota: fileSize(quota) })}</p>
            </>
          ) : (
            <p className="text-xs text-muted-foreground">{t("usageUsed", { used: fileSize(used) })}</p>
          )}
        </div>
      )}
    </nav>
  );
}

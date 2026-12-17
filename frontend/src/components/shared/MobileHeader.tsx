"use client";

import { useState, useRef, useEffect } from "react";
import { ChevronLeft, Menu, Reply, MoreHorizontal, Trash2, Archive, Forward, Type, FileCode, Search, AlarmClock, AlarmClockOff, Printer, ListTodo, Download, Paperclip, Bell, BellOff, FileArchive, NotebookPen, FilePlus2 } from "lucide-react";
import { SnoozePicker, useSnoozeWithUndo, useUnsnoozeNow } from "@/components/mail/SnoozeMenu";
import { mutedKey, useMutedMessages, useMuteWithUndo, useUnmuteNow } from "@/hooks/useMute";
import { useSnoozedFolder } from "@/hooks/useSnooze";
import { SearchBar } from "@/components/mail/SearchBar";
import { SelectionAppBar } from "@/components/mail/SelectionAppBar";
import { useIsMobile } from "@/hooks/useIsMobile";
import { useUiStore } from "@/stores/useUiStore";
import { toast } from "sonner";
import { useMobileNav } from "@/hooks/useMobileNav";
import { useMessage, useMessages as useFolderMessages, useDeleteMessage, useMoveMessage } from "@/hooks/useMessages";
import { useComposeStore } from "@/stores/useComposeStore";
import { useReplyToOpenMessage } from "@/hooks/useReplyToOpenMessage";
import { useSwipeActions } from "@/hooks/useSwipeActions";
import { usePrintMessage } from "@/hooks/usePrintMessage";
import { useDownloadEml } from "@/hooks/useDownloadEml";
import { useExportMbox } from "@/hooks/useExportMbox";
import { DemoLockedMenuItem, useDemo } from "@/components/shared/DemoLocked";
import { useForwardAsAttachment, useForwardAttachments } from "@/hooks/useForwardAsAttachment";
import { formatFolderName } from "@/components/mail/FolderTree";
import { useListScope, useListTitle } from "@/hooks/useFolderSources";
import {
  buildForwardSubject,
  buildForwardBody,
  buildForwardBodyHtml,
} from "@/lib/email-utils";
import { cn } from "@/lib/utils";
import { useTranslations } from "@/lib/i18n";
import { useNoteFromMail } from "@/components/notebook/NoteFromMail";

/** Props for MobileHeader - controls which panel variant is rendered. */
type MobileHeaderProps = {
  panel: "list" | "reading";
};

/** Folder title with message count and a search button that opens the search field in its place. */
function ListHeader() {
  const t = useTranslations("shell");
  const tn = useTranslations("nav");
  const { goBack } = useMobileNav();
  const activeFolder = useUiStore((s) => s.activeFolder);
  const scope = useListScope();
  const title = useListTitle();
  const searchOpen = useUiStore((s) => s.mobileSearchOpen || s.searchActive);
  const searchActive = useUiStore((s) => s.searchActive);
  const setSearchOpen = useUiStore((s) => s.setMobileSearchOpen);
  const clearSearch = useUiStore((s) => s.clearSearch);
  const { data } = useFolderMessages(activeFolder, scope);
  const total = data?.pages[0]?.total_count;
  // While messages are selected the bar turns into the selection bar in place.
  const isMobile = useIsMobile();
  const selecting = useUiStore((s) => s.selectedMessageUids.length > 0);

  const buttonClass =
    "flex size-11 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-accent active:bg-accent/70 hover:text-foreground";

  if (selecting && isMobile) return <SelectionAppBar />;

  if (searchOpen) {
    return (
      <div className="md:hidden flex shrink-0 items-center gap-1 border-b border-border bg-background px-1 py-1">
        <button
          type="button"
          aria-label={t("closeSearch")}
          onClick={() => { clearSearch(); setSearchOpen(false); }}
          className={buttonClass}
        >
          <ChevronLeft className="size-6" />
        </button>
        {/* Focused when opened, not when it comes back after a selection in the results. */}
        <SearchBar embedded autoFocus={!searchActive} />
      </div>
    );
  }

  return (
    <div className="md:hidden flex shrink-0 items-center gap-2 border-b border-border bg-background px-1 py-1">
      <button type="button" aria-label={t("openFolders")} onClick={goBack} className={buttonClass}>
        <Menu className="size-6" />
      </button>
      <span className="min-w-0 flex-1 truncate text-base font-semibold">
        {title}
        {total !== undefined && (
          <span className="ml-2 text-xs font-normal text-muted-foreground">{total}</span>
        )}
      </span>
      <button type="button" aria-label={tn("search")} onClick={() => setSearchOpen(true)} className={buttonClass}>
        <Search className="size-6" />
      </button>
    </div>
  );
}

function ReadingHeader() {
  const t = useTranslations("shell");
  const ta = useTranslations("reader.actions");
  const tv = useTranslations("reader.view");
  const tc = useTranslations("common");
  const tx = useTranslations("mboxExport");
  const demo = useDemo();
  const { goBack } = useMobileNav();
  const activeFolder = useUiStore((s) => s.activeFolder);
  const selectedMessageUid = useUiStore((s) => s.selectedMessageUid);
  const selectMessage = useUiStore((s) => s.selectMessage);
  const openForward = useComposeStore((s) => s.openForward);
  const bodyMode = useUiStore((s) => s.readingBodyMode);
  const showHeaders = useUiStore((s) => s.readingShowHeaders);
  const toggleBodyMode = useUiStore((s) => s.toggleReadingBodyMode);
  const toggleShowHeaders = useUiStore((s) => s.toggleReadingShowHeaders);

  const { data } = useMessage(activeFolder, selectedMessageUid ?? 0);
  const deleteMessage = useDeleteMessage();
  const moveMessage = useMoveMessage();
  const { folders: specialFolders, archiveOpen } = useSwipeActions();
  const archiveFolder = specialFolders.archive;

  const [menuOpen, setMenuOpenState] = useState(false);
  // The More menu shows the snooze picker in its place.
  const [snoozing, setSnoozing] = useState(false);
  const setMenuOpen = (open: boolean | ((o: boolean) => boolean)) => {
    setMenuOpenState(open);
    setSnoozing(false);
  };
  const menuRef = useRef<HTMLDivElement>(null);
  const snoozedFolder = useSnoozedFolder();
  const snoozeWithUndo = useSnoozeWithUndo();
  const unsnoozeNow = useUnsnoozeNow();
  const tm = useTranslations("mute");
  const tnc = useTranslations("notes.capture");
  // Save as note / Add to note… (with Notes on the server).
  const noteFromMail = useNoteFromMail();
  const mutedMessages = useMutedMessages();
  const muteWithUndo = useMuteWithUndo();
  const unmuteNow = useUnmuteNow();
  const mutedThread = data ? mutedMessages.get(mutedKey(activeFolder, data.uid)) : undefined;
  const printMessage = usePrintMessage();
  const downloadEml = useDownloadEml();
  const exportMbox = useExportMbox();
  const forwardAsAttachment = useForwardAsAttachment();
  const forwardAttachments = useForwardAttachments();

  useEffect(() => {
    if (!menuOpen) return;
    function handleClick(e: MouseEvent) {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        setMenuOpenState(false);
        setSnoozing(false);
      }
    }
    document.addEventListener("mousedown", handleClick);
    return () => document.removeEventListener("mousedown", handleClick);
  }, [menuOpen]);

  const replyToOpen = useReplyToOpenMessage();
  const handleReply = () => replyToOpen?.();

  // Like the desktop: to Trash at once, with Undo; in Trash itself, delete for good.
  const handleDelete = () => {
    if (!data) return;
    setMenuOpen(false);
    if (isTrash) {
      deleteMessage.mutate({ folder: activeFolder, uid: data.uid });
      selectMessage(null);
      return;
    }
    const folder = activeFolder;
    const uid = data.uid;
    selectMessage(null);
    moveMessage.mutate(
      { fromFolder: folder, toFolder: "Trash", uid },
      {
        onSuccess: (res) => {
          const newUid = res?.new_uid;
          toast(t("movedToTrash"), {
            duration: 5000,
            action: newUid
              ? {
                  label: tc("undo"),
                  onClick: () =>
                    moveMessage.mutate(
                      { fromFolder: "Trash", toFolder: folder, uid: newUid },
                      { onError: (e) => toast.error(t("undoFailed", { error: e.message })) },
                    ),
                }
              : undefined,
          });
        },
        onError: (e) => toast.error(t("failed", { error: e.message })),
      },
    );
  };

  // Like the toolbar and the archive swipe: the whole conversation in this
  // folder, into the server's archive folder (special use or a common name), with Undo.
  const handleArchive = () => {
    if (!data) return;
    setMenuOpen(false);
    // Without an archive folder the message stays open (archiveOpen says why).
    if (archiveFolder) selectMessage(null);
    void archiveOpen(data, activeFolder);
  };

  const handleForward = () => {
    if (!data) return;
    const toList = data.to_addresses.map((a) => a.address).join(", ");
    const hasHtml = !!(data.html?.trim());
    openForward?.({
      subject: buildForwardSubject(data.subject),
      body: hasHtml
        ? buildForwardBodyHtml(data.html!, data.from_address, data.date, data.subject, toList)
        : buildForwardBody(data.text, data.from_address, data.date, data.subject, toList),
      isHtml: hasHtml,
    });
    forwardAttachments(data);
    setMenuOpen(false);
  };

  const isTrash = activeFolder === "Trash";

  return (
    <div className="md:hidden flex shrink-0 items-center gap-1 border-b border-border bg-background px-1 py-1">
      <button
        type="button"
        aria-label={tc("back")}
        onClick={goBack}
        className="flex size-11 items-center justify-center rounded-md text-muted-foreground hover:bg-accent active:bg-accent/70 hover:text-foreground"
      >
        <ChevronLeft className="size-6" />
      </button>
      {/* The subject is right below, so the bar names the folder instead */}
      <span className="flex-1 truncate text-sm text-muted-foreground">
        {formatFolderName(activeFolder)}
      </span>
      <button
        type="button"
        aria-label={isTrash ? ta("deletePermanently") : ta("moveToTrash")}
        onClick={handleDelete}
        className={cn(
          "flex size-11 items-center justify-center rounded-md text-muted-foreground hover:bg-accent active:bg-accent/70 hover:text-foreground",
          !data && "opacity-40 pointer-events-none",
        )}
      >
        <Trash2 className="size-5" />
      </button>
      <button
        type="button"
        aria-label={ta("reply")}
        onClick={handleReply}
        className={cn(
          "flex size-11 items-center justify-center rounded-md text-muted-foreground hover:bg-accent active:bg-accent/70 hover:text-foreground",
          !data && "opacity-40 pointer-events-none",
        )}
      >
        <Reply className="size-5" />
      </button>

      {/* More actions menu */}
      <div className="relative" ref={menuRef}>
        <button
          type="button"
          aria-label={tc("moreActions")}
          onClick={() => setMenuOpen((o) => !o)}
          className="flex size-11 items-center justify-center rounded-md text-muted-foreground hover:bg-accent active:bg-accent/70 hover:text-foreground"
        >
          <MoreHorizontal className="size-5" />
        </button>

        {menuOpen && snoozing && (
          <div className="absolute right-0 top-12 z-50 min-w-[230px] rounded-md border border-border bg-popover shadow-md">
            <SnoozePicker
              onPick={(at) => {
                if (!data) return;
                const uid = data.uid;
                setMenuOpen(false);
                selectMessage(null);
                snoozeWithUndo(activeFolder, [uid], at);
              }}
            />
          </div>
        )}
        {menuOpen && !snoozing && (
          <div className="absolute right-0 top-12 z-50 min-w-[160px] rounded-md border border-border bg-popover py-1 shadow-md">
            <button
              type="button"
              onClick={() => setSnoozing(true)}
              disabled={!data || isTrash}
              className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70 disabled:pointer-events-none disabled:opacity-40"
            >
              <AlarmClock className="size-3.5" />
              {t("snooze")}
            </button>
            {activeFolder === snoozedFolder && (
              <button
                type="button"
                onClick={() => {
                  if (!data) return;
                  unsnoozeNow([data.uid]);
                  selectMessage(null);
                  setMenuOpen(false);
                }}
                disabled={!data}
                className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70 disabled:pointer-events-none disabled:opacity-40"
              >
                <AlarmClockOff className="size-3.5" />
                {ta("unsnooze")}
              </button>
            )}
            <button
              type="button"
              onClick={handleArchive}
              disabled={!data || isTrash}
              className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70 disabled:pointer-events-none disabled:opacity-40"
            >
              <Archive className="size-3.5" />
              {ta("archive")}
            </button>
            <button
              type="button"
              onClick={handleForward}
              disabled={!data}
              className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70 disabled:pointer-events-none disabled:opacity-40"
            >
              <Forward className="size-3.5" />
              {ta("forward")}
            </button>
            <button
              type="button"
              onClick={() => {
                setMenuOpen(false);
                if (data) void forwardAsAttachment(data);
              }}
              disabled={!data}
              className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70 disabled:pointer-events-none disabled:opacity-40"
            >
              <Paperclip className="size-3.5" />
              {ta("forwardAsAttachment")}
            </button>
            <button
              type="button"
              onClick={() => {
                setMenuOpen(false);
                if (data) printMessage(data);
              }}
              disabled={!data}
              className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70 disabled:pointer-events-none disabled:opacity-40"
            >
              <Printer className="size-3.5" />
              {ta("print")}
            </button>
            <button
              type="button"
              onClick={() => {
                setMenuOpen(false);
                if (data) downloadEml(data);
              }}
              disabled={!data}
              className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70 disabled:pointer-events-none disabled:opacity-40"
            >
              <Download className="size-3.5" />
              {ta("downloadEml")}
            </button>
            {demo ? (
              <DemoLockedMenuItem reason="lockedJobs" icon={<FileArchive className="size-3.5" />}>
                {tx("exportConversation")}
              </DemoLockedMenuItem>
            ) : (
              <button
                type="button"
                onClick={() => {
                  setMenuOpen(false);
                  if (data) void exportMbox({ kind: "thread", folder: data.folder_id, uid: data.uid });
                }}
                disabled={!data}
                className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70 disabled:pointer-events-none disabled:opacity-40"
              >
                <FileArchive className="size-3.5" />
                {tx("exportConversation")}
              </button>
            )}
            <button
              type="button"
              onClick={() => {
                setMenuOpen(false);
                if (data) useUiStore.getState().setMakeTaskFor({ folder: activeFolder, uid: data.uid, subject: data.subject ?? "" });
              }}
              disabled={!data}
              className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70 disabled:pointer-events-none disabled:opacity-40"
            >
              <ListTodo className="size-3.5" />
              {ta("makeTask")}
            </button>
            {noteFromMail.actions && (
              <>
                <button
                  type="button"
                  onClick={() => {
                    setMenuOpen(false);
                    if (data) noteFromMail.actions?.save({ folderId: data.folder_id, uid: data.uid });
                  }}
                  disabled={!data}
                  className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70 disabled:pointer-events-none disabled:opacity-40"
                >
                  <NotebookPen className="size-3.5" />
                  {tnc("saveAsNote")}
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setMenuOpen(false);
                    if (data) noteFromMail.actions?.add({ folderId: data.folder_id, uid: data.uid });
                  }}
                  disabled={!data}
                  className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70 disabled:pointer-events-none disabled:opacity-40"
                >
                  <FilePlus2 className="size-3.5" />
                  {tnc("addToNote")}
                </button>
              </>
            )}
            <button
              type="button"
              onClick={() => {
                setMenuOpen(false);
                if (!data) return;
                if (mutedThread) unmuteNow({ threadIds: [mutedThread] });
                else muteWithUndo(activeFolder, [data.uid]);
              }}
              disabled={!data}
              className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70 disabled:pointer-events-none disabled:opacity-40"
            >
              {mutedThread ? <Bell className="size-3.5" /> : <BellOff className="size-3.5" />}
              {mutedThread ? tm("unmute") : tm("muteConversation")}
            </button>
            <div className="my-1 border-t border-border" />
            <button
              type="button"
              onClick={() => { toggleBodyMode(); setMenuOpen(false); }}
              className={cn(
                "flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70",
                bodyMode === "plain" && "text-primary",
              )}
            >
              <Type className="size-3.5" />
              {bodyMode === "html" ? tv("plainText") : tv("html")}
            </button>
            <button
              type="button"
              onClick={() => { toggleShowHeaders(); setMenuOpen(false); }}
              className={cn(
                "flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm transition-colors hover:bg-accent active:bg-accent/70",
                showHeaders && "text-primary",
              )}
            >
              <FileCode className="size-3.5" />
              {tv("headers")}
            </button>
            <div className="my-1 border-t border-border" />
            <button
              type="button"
              onClick={handleDelete}
              disabled={!data}
              className="flex w-full items-center gap-2 px-3 py-1.5 text-left text-sm text-destructive transition-colors hover:bg-accent active:bg-accent/70 disabled:pointer-events-none disabled:opacity-40"
            >
              <Trash2 className="size-3.5" />
              {isTrash ? ta("deletePermanently") : ta("moveToTrash")}
            </button>
          </div>
        )}
      </div>
      {noteFromMail.dialog}
    </div>
  );
}

export function MobileHeader({ panel }: MobileHeaderProps) {
  if (panel === "list") return <ListHeader />;
  return <ReadingHeader />;
}

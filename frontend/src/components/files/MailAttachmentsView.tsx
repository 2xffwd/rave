"use client";

import { useMemo, useState } from "react";
import { ChevronDown, ChevronRight, Download, Eye, FilePen, FolderInput, Loader2, Mail, MoreHorizontal, SlidersHorizontal } from "lucide-react";
import { DropdownMenu } from "radix-ui";
import { toast } from "sonner";
import { Sheet } from "@/components/ui/Sheet";
import { DateTimeField } from "@/components/calendar/DateTimeField";
import { AttachmentPreviewer } from "@/components/mail/ReadingPane/AttachmentPreviewer";
import { useMailAttachments, type MailAttachmentFilter } from "@/hooks/useFiles";
import { useFetchAccounts } from "@/hooks/useFetchAccounts";
import { useServerCapability } from "@/hooks/usePgp";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import { useEditFile } from "@/hooks/useEditor";
import { useAuthStore } from "@/stores/useAuthStore";
import { apiLinkUrl } from "@/lib/api";
import { dragOutHandler } from "@/lib/dragOut";
import { errorMessage } from "@/lib/apiErrors";
import { FILE_TYPES } from "@/lib/filesPlace";
import { showMessageById } from "@/lib/openMail";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { Attachment } from "@/types/message";
import type { MailAttachmentGroup, MailAttachmentItem } from "@/types/files";
import { FileTags, FileTypeIcon, fileDate, fileSize, useFileTypeLabel } from "./parts";
import { thumbFitOf, useFilesView, useThumbCaps, type ThumbCaps } from "./FileGrid";
import { PlaceGrid, RowThumb, type PlaceTile } from "./PlaceGrid";
import { SaveToFilesDialog, editedCopyOf, type AttachmentRef } from "./SaveToFilesDialog";
import { isEditableImage } from "@/lib/imageEdit";
import { EditButton } from "./EditButton";

const BASE = (process.env.NEXT_PUBLIC_BASE_PATH || "") + "/api";

function messagePath(folderId: string, uid: number): string {
  return `/messages/${encodeURIComponent(folderId)}/${uid}/attachments`;
}

function asAttachment(a: MailAttachmentItem): Attachment {
  return { id: a.attachment_id, filename: a.filename, content_type: a.content_type, size: a.size, content_id: null, inline: false };
}

function attachmentPath(a: MailAttachmentItem): string {
  return `${messagePath(a.folder_id, a.uid)}/${encodeURIComponent(a.attachment_id)}`;
}

/** The attachment as a drag out of the browser saves it (#123). */
function dragOutOf(a: MailAttachmentItem) {
  return { mime: a.content_type, name: a.filename, path: attachmentPath(a) };
}

function download(a: MailAttachmentItem): void {
  const link = document.createElement("a");
  link.href = apiLinkUrl(attachmentPath(a));
  link.download = a.filename;
  link.rel = "noopener";
  document.body.appendChild(link);
  link.click();
  link.remove();
}

/**
 * The attachment's thumbnail for a row (`small`) or a tile (`grid`), as the
 * Files grid asks for one (`.../attachments/{id}/thumb`): pictures (HEIC and
 * PSD too), a PDF's first page, an Office document's with a converter, a
 * video frame with ffmpeg; null: the type's icon.
 */
function thumbOf(a: MailAttachmentItem, size: "small" | "grid", can: ThumbCaps): string | null {
  if (!thumbFitOf(a.file_type, a.content_type, a.filename, can)) return null;
  return apiLinkUrl(`${messagePath(a.folder_id, a.uid)}/${encodeURIComponent(a.attachment_id)}/thumb?size=${size}`);
}

interface Handlers {
  preview: (items: MailAttachmentItem[], index: number) => void;
  save: (a: MailAttachmentItem) => void;
  /** Open a temporary copy in the editor; null when no editor takes the file. */
  edit: ((a: MailAttachmentItem) => void) | null;
  canEdit: (a: MailAttachmentItem) => boolean;
}

function AttachmentActions({
  a,
  siblings,
  index,
  handlers,
  isMobile,
  compact = false,
}: {
  a: MailAttachmentItem;
  siblings: MailAttachmentItem[];
  index: number;
  handlers: Handlers;
  isMobile: boolean;
  /** Only the ⋯ (a tile), not the Save to Files shortcut beside it. */
  compact?: boolean;
}) {
  const t = useTranslations("files");
  const tc = useTranslations("common");
  const [open, setOpen] = useState(false);
  const label = t("actionsFor", { name: a.filename });
  const actions = [
    { key: "preview", label: t("preview"), icon: <Eye className="size-4" />, run: () => handlers.preview(siblings, index) },
    ...(handlers.edit && handlers.canEdit(a) ? [{ key: "edit", label: t("editor.edit"), icon: <FilePen className="size-4" />, run: () => handlers.edit?.(a) }] : []),
    { key: "download", label: tc("download"), icon: <Download className="size-4" />, run: () => download(a) },
    { key: "save", label: t("saveToFiles"), icon: <FolderInput className="size-4" />, run: () => handlers.save(a) },
    {
      key: "show",
      label: t("showMessage"),
      icon: <Mail className="size-4" />,
      run: () => void showMessageById(a.folder_id, a.uid).catch((e) => toast.error(errorMessage(e))),
    },
  ];
  const trigger = (
    <button
      type="button"
      aria-label={label}
      title={label}
      onClick={isMobile ? () => setOpen(true) : undefined}
      className="flex size-8 shrink-0 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
    >
      <MoreHorizontal className="size-4" />
    </button>
  );
  if (isMobile) {
    return (
      <>
        {trigger}
        <Sheet open={open} onClose={() => setOpen(false)} title={label}>
          <ul className="py-1">
            {actions.map((x) => (
              <li key={x.key}>
                <button
                  type="button"
                  className="flex min-h-12 w-full items-center gap-3 px-4 text-left text-sm hover:bg-accent"
                  onClick={() => {
                    setOpen(false);
                    x.run();
                  }}
                >
                  {x.icon}
                  {x.label}
                </button>
              </li>
            ))}
          </ul>
        </Sheet>
      </>
    );
  }
  return (
    <div className="flex shrink-0 items-center">
      {!compact && (
        <button
          type="button"
          onClick={() => handlers.save(a)}
          className="hidden size-8 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground sm:flex"
          aria-label={t("saveToFilesName", { name: a.filename })}
          title={t("saveToFiles")}
        >
          <FolderInput className="size-4" />
        </button>
      )}
      <DropdownMenu.Root>
        <DropdownMenu.Trigger asChild>{trigger}</DropdownMenu.Trigger>
        <DropdownMenu.Portal>
          <DropdownMenu.Content align="end" sideOffset={4} className="z-50 min-w-48 rounded-md border border-border bg-popover p-1 shadow-md">
            {actions.map((x) => (
              <DropdownMenu.Item
                key={x.key}
                onSelect={x.run}
                className="flex cursor-pointer items-center gap-2 rounded px-2 py-1.5 text-sm outline-none data-[highlighted]:bg-accent"
              >
                {x.icon}
                {x.label}
              </DropdownMenu.Item>
            ))}
          </DropdownMenu.Content>
        </DropdownMenu.Portal>
      </DropdownMenu.Root>
    </div>
  );
}

function AttachmentRow({
  a,
  siblings,
  index,
  handlers,
  isMobile,
  showMessage,
}: {
  a: MailAttachmentItem;
  siblings: MailAttachmentItem[];
  index: number;
  handlers: Handlers;
  isMobile: boolean;
  showMessage: boolean;
}) {
  const sender = a.from_name || a.from_address;
  const can = useThumbCaps();
  return (
    <li
      className="flex items-center gap-2.5 px-3 py-1.5 hover:bg-accent/40"
      data-testid="mail-attachment"
      draggable={!isMobile || undefined}
      onDragStart={isMobile ? undefined : dragOutHandler(dragOutOf(a))}
    >
      <RowThumb
        src={thumbOf(a, "small", can)}
        type={a.file_type}
        contain={thumbFitOf(a.file_type, a.content_type, a.filename, can) === "page"}
        isMobile={isMobile}
        testId="mail-attachment-thumb"
      />
      <div className="min-w-0 flex-1">
        <button type="button" onClick={() => handlers.preview(siblings, index)} className="block max-w-full truncate text-left text-sm hover:underline" title={a.filename}>
          {a.filename}
        </button>
        <div className="truncate text-xs text-muted-foreground">
          {fileSize(a.size)}
          {showMessage ? ` · ${sender} · ${fileDate(a.date)}` : ""}
        </div>
        {showMessage && a.tags.length > 0 && <FileTags tags={a.tags} inherited className="mt-0.5" />}
      </div>
      <AttachmentActions a={a} siblings={siblings} index={index} handlers={handlers} isMobile={isMobile} />
    </li>
  );
}

/** On a desktop, the files a message brings show at once, up to this many. */
const SHOWN_FILES = 3;

/** A message's sender and date over its subject. */
function MessageHeading({ g }: { g: MailAttachmentGroup }) {
  const t = useTranslations("files.mail");
  const sender = g.from_name || g.from_address;
  return (
    <>
      <div className="flex min-w-0 items-baseline gap-2">
        <span className="min-w-0 truncate text-sm font-medium">{sender}</span>
        <span className="ml-auto shrink-0 text-xs text-muted-foreground">{fileDate(g.date)}</span>
      </div>
      <div className="truncate text-sm text-muted-foreground">{g.subject || t("noSubject")}</div>
    </>
  );
}

function GroupRow({ g, handlers, isMobile }: { g: MailAttachmentGroup; handlers: Handlers; isMobile: boolean }) {
  const t = useTranslations("files.mail");
  const [open, setOpen] = useState(false);
  const id = `mail-group-${g.folder_id}-${g.uid}`;
  const heading = <MessageHeading g={g} />;

  if (!isMobile) {
    // Wide screens: the file names are what one looks for, so they are listed
    // straight away; only a message with many files folds the rest.
    const extra = g.attachments.length - SHOWN_FILES;
    const shown = open || extra <= 0 ? g.attachments : g.attachments.slice(0, SHOWN_FILES);
    const meta = g.account || g.tags.length > 0;
    return (
      <li className="border-b border-border pb-1" data-testid="mail-attachment-group">
        <div className="px-3 pt-2">
          {heading}
          {meta && (
            <div className="mt-0.5 flex min-w-0 flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
              {g.account && <span className="truncate">{g.account}</span>}
              <FileTags tags={g.tags} inherited />
            </div>
          )}
        </div>
        <ul id={id} className="pl-3">
          {shown.map((a, i) => (
            <AttachmentRow key={a.attachment_id} a={a} siblings={g.attachments} index={i} handlers={handlers} isMobile={isMobile} showMessage={false} />
          ))}
        </ul>
        {extra > 0 && (
          <button type="button" onClick={() => setOpen((o) => !o)} aria-expanded={open} aria-controls={id} className="ml-6 px-3 py-1 text-xs text-muted-foreground hover:text-foreground hover:underline">
            {open ? t("showFewer") : t("showMore", { count: extra })}
          </button>
        )}
      </li>
    );
  }

  return (
    <li className="border-b border-border" data-testid="mail-attachment-group">
      <button
        type="button"
        onClick={() => setOpen((o) => !o)}
        aria-expanded={open}
        aria-controls={id}
        className="flex w-full items-start gap-2 px-3 py-2 text-left hover:bg-accent/40"
      >
        {open ? <ChevronDown className="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-hidden /> : <ChevronRight className="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-hidden />}
        <div className="min-w-0 flex-1">
          {heading}
          <div className="mt-0.5 flex min-w-0 flex-wrap items-center gap-1.5 text-xs text-muted-foreground">
            {!open && g.attachments.length > 0 ? (
              // Folded on a phone: the first file's name, and how many more.
              <span className="flex min-w-0 items-center gap-1">
                <FileTypeIcon type={g.attachments[0].file_type} className="size-3.5 shrink-0" />
                <span className="truncate">{g.attachments[0].filename}</span>
                {g.attachments.length > 1 && <span className="shrink-0">{t("andMore", { count: g.attachments.length - 1 })}</span>}
              </span>
            ) : (
              <span>{t("files", { count: g.attachments.length })}</span>
            )}
            {g.account && <span className="truncate">· {g.account}</span>}
            <FileTags tags={g.tags} inherited />
          </div>
        </div>
      </button>
      {open && (
        <ul id={id} className="pb-1 pl-6">
          {g.attachments.map((a, i) => (
            <AttachmentRow key={a.attachment_id} a={a} siblings={g.attachments} index={i} handlers={handlers} isMobile={isMobile} showMessage={false} />
          ))}
        </ul>
      )}
    </li>
  );
}

const SELECT = "h-8 rounded-md border border-border bg-background px-2 text-sm";

/**
 * Mail attachments: what the cached mail carries, newest first, by
 * message (a row that opens) or as one list; filtered by type, sender, date
 * and connected account. Read-only: the tags shown are the message's
 * (inherited); each file can be previewed, downloaded, saved to My files
 * or followed to its message.
 */
export function MailAttachmentsView({ isMobile, query }: { isMobile: boolean; query: string }) {
  const t = useTranslations("files.mail");
  const tf = useTranslations("files");
  const typeLabel = useFileTypeLabel();
  const officePreview = useServerCapability("office_preview", false);
  const heicPreview = useServerCapability("heic_preview", false);
  const activeAccountId = useAuthStore((s) => s.activeAccountId);
  const fetchOn = useServerCapability("fetch_accounts", false);
  const accounts = useFetchAccounts({ enabled: fetchOn, poll: false }).data?.accounts ?? [];
  const [grouped, setGrouped] = useState(true);
  const [type, setType] = useState("");
  const [from, setFrom] = useState("");
  const [after, setAfter] = useState("");
  const [before, setBefore] = useState("");
  const [account, setAccount] = useState("");
  const fromQ = useDebouncedValue(from.trim(), 300);
  // Phones: the filters fold away behind a button (with how many are set).
  const [showFilters, setShowFilters] = useState(false);
  const active = [type, from.trim(), after, before, account].filter(Boolean).length;
  const filter: MailAttachmentFilter = useMemo(
    () => ({ q: query || undefined, type: type || undefined, from: fromQ || undefined, after: after || undefined, before: before || undefined, account: account || undefined }),
    [query, type, fromQ, after, before, account],
  );
  const { data, isLoading, isError, error } = useMailAttachments(filter, grouped);
  const [preview, setPreview] = useState<{ items: MailAttachmentItem[]; index: number } | null>(null);
  const [saving, setSaving] = useState<AttachmentRef | null>(null);
  const { editorOf, edit } = useEditFile();
  const handlers: Handlers = {
    preview: (items, index) => setPreview({ items, index }),
    save: (a) => setSaving({ folder: a.folder_id, uid: a.uid, attachmentId: a.attachment_id, filename: a.filename }),
    canEdit: (a) => editorOf(a.filename) !== null,
    edit: (a) =>
      void edit({ kind: "attachment", folderId: a.folder_id, uid: a.uid, attachmentId: a.attachment_id, filename: a.filename, contentType: a.content_type }),
  };
  const empty = grouped ? (data?.groups.length ?? 0) === 0 : (data?.items.length ?? 0) === 0;
  const asGrid = useFilesView("mail") === "grid";
  const can = useThumbCaps();
  const tile = (a: MailAttachmentItem, list: MailAttachmentItem[], index: number, showMessage: boolean): PlaceTile => ({
    key: `${a.folder_id}-${a.uid}-${a.attachment_id}`,
    name: a.filename,
    meta: showMessage ? `${fileSize(a.size)} · ${a.from_name || a.from_address} · ${fileDate(a.date)}` : fileSize(a.size),
    thumb: thumbOf(a, "grid", can),
    contain: thumbFitOf(a.file_type, a.content_type, a.filename, can) === "page",
    type: a.file_type,
    open: () => handlers.preview(list, index),
    actions: <AttachmentActions a={a} siblings={list} index={index} handlers={handlers} isMobile={isMobile} compact />,
    dragOut: dragOutOf(a),
  });
  const p = preview?.items[preview.index];

  return (
    <div className="flex min-h-0 flex-1 flex-col" data-testid="mail-attachments-view">
      <div className="flex flex-wrap items-center gap-2 border-b border-border px-3 py-2">
        <div role="group" aria-label={t("showAs")} className="flex rounded-md border border-border">
          <button type="button" aria-pressed={grouped} onClick={() => setGrouped(true)} className={cn("rounded-l-md px-2.5 py-1 text-xs", grouped && "bg-accent font-medium")}>
            {t("byMessage")}
          </button>
          <button type="button" aria-pressed={!grouped} onClick={() => setGrouped(false)} className={cn("rounded-r-md px-2.5 py-1 text-xs", !grouped && "bg-accent font-medium")}>
            {t("flat")}
          </button>
        </div>
        {isMobile && (
          <button
            type="button"
            aria-expanded={showFilters}
            onClick={() => setShowFilters((s) => !s)}
            className={cn("ml-auto inline-flex items-center gap-1 rounded-md border border-border px-2.5 py-1 text-xs", active > 0 && "border-primary text-primary")}
          >
            <SlidersHorizontal className="size-3.5" aria-hidden />
            {active > 0 ? t("filtersOn", { count: active }) : t("filters")}
          </button>
        )}
        {(!isMobile || showFilters) && (
        <>
        <select aria-label={t("type")} value={type} onChange={(e) => setType(e.target.value)} className={SELECT}>
          <option value="">{t("allTypes")}</option>
          {FILE_TYPES.map((k) => (
            <option key={k} value={k}>
              {typeLabel(k)}
            </option>
          ))}
        </select>
        <input aria-label={t("sender")} placeholder={t("sender")} value={from} onChange={(e) => setFrom(e.target.value)} className={cn(SELECT, "w-36")} />
        <label className="flex items-center gap-1 text-xs text-muted-foreground">
          {t("after")}
          <DateTimeField dateOnly value={after} onChange={setAfter} ariaLabel={t("after")} className="h-8 w-36 text-sm" />
        </label>
        <label className="flex items-center gap-1 text-xs text-muted-foreground">
          {t("before")}
          <DateTimeField dateOnly value={before} onChange={setBefore} ariaLabel={t("before")} className="h-8 w-36 text-sm" />
        </label>
        {accounts.length > 0 && (
          <select aria-label={t("account")} value={account} onChange={(e) => setAccount(e.target.value)} className={SELECT}>
            <option value="">{t("allAccounts")}</option>
            {accounts.map((a) => (
              <option key={a.id} value={a.name}>
                {a.name}
              </option>
            ))}
          </select>
        )}
        </>
        )}
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto">
        {isLoading ? (
          <div className="flex justify-center p-6">
            <Loader2 className="size-5 animate-spin text-muted-foreground" />
          </div>
        ) : isError ? (
          <p className="p-6 text-center text-sm text-muted-foreground">{errorMessage(error)}</p>
        ) : empty ? (
          <p className="p-6 text-center text-sm text-muted-foreground">{t("empty")}</p>
        ) : asGrid ? (
          <PlaceGrid
            label={tf("mailAttachments")}
            isMobile={isMobile}
            groups={
              grouped
                ? data!.groups.map((g) => ({ key: `${g.folder_id}-${g.uid}`, header: <MessageHeading g={g} />, tiles: g.attachments.map((a, i) => tile(a, g.attachments, i, false)) }))
                : [{ key: "all", tiles: data!.items.map((a, i) => tile(a, data!.items, i, true)) }]
            }
          />
        ) : grouped ? (
          <ul aria-label={tf("mailAttachments")}>
            {data!.groups.map((g) => (
              <GroupRow key={`${g.folder_id}-${g.uid}`} g={g} handlers={handlers} isMobile={isMobile} />
            ))}
          </ul>
        ) : (
          <ul aria-label={tf("mailAttachments")} className="divide-y divide-border">
            {data!.items.map((a, i) => (
              <AttachmentRow key={`${a.folder_id}-${a.uid}-${a.attachment_id}`} a={a} siblings={data!.items} index={i} handlers={handlers} isMobile={isMobile} showMessage />
            ))}
          </ul>
        )}
        {data?.next_offset != null && <p className="p-3 text-center text-xs text-muted-foreground">{t("more")}</p>}
      </div>
      {preview && p && (
        <AttachmentPreviewer
          // One message's files to step through (a flat list: that one).
          attachments={(grouped ? preview.items : [p]).map(asAttachment)}
          baseUrl={`${BASE}${messagePath(p.folder_id, p.uid)}`}
          accountId={activeAccountId}
          urlOf={grouped ? undefined : () => apiLinkUrl(`${messagePath(p.folder_id, p.uid)}/${encodeURIComponent(p.attachment_id)}`)}
          officeUrlOf={grouped ? undefined : () => apiLinkUrl(`${messagePath(p.folder_id, p.uid)}/${encodeURIComponent(p.attachment_id)}/preview.pdf`)}
          heicUrlOf={grouped ? undefined : () => apiLinkUrl(`${messagePath(p.folder_id, p.uid)}/${encodeURIComponent(p.attachment_id)}/preview.jpg`)}
          initialIndex={grouped ? preview.index : 0}
          onClose={() => setPreview(null)}
          officePreview={officePreview}
          heicPreview={heicPreview}
          imageEdit={(att) => {
            const a = preview.items.find((x) => x.attachment_id === att.id && x.uid === p.uid) ?? p;
            if (!isEditableImage(a.content_type, a.filename)) return null;
            return editedCopyOf({ folder: a.folder_id, uid: a.uid, attachmentId: a.attachment_id, filename: a.filename }, setSaving);
          }}
          actions={(att) => {
            const a = preview.items.find((x) => x.attachment_id === att.id && x.uid === p.uid) ?? p;
            return (
              <>
              {handlers.canEdit(a) && (
                <EditButton
                  name={a.filename}
                  onEdit={() => {
                    setPreview(null);
                    handlers.edit?.(a);
                  }}
                />
              )}
              <button
                type="button"
                onClick={() => handlers.save(a)}
                className="rounded-md p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
                title={tf("saveToFiles")}
                aria-label={tf("saveToFiles")}
              >
                <FolderInput className="size-4" />
              </button>
              </>
            );
          }}
        />
      )}
      {saving && <SaveToFilesDialog attachment={saving} onClose={() => setSaving(null)} />}
    </div>
  );
}

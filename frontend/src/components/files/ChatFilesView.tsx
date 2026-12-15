"use client";

import { useMemo, useState } from "react";
import { ChevronDown, ChevronRight, Download, Eye, FolderInput, Loader2, MessageCircle, MoreHorizontal, SlidersHorizontal } from "lucide-react";
import { DropdownMenu } from "radix-ui";
import { Sheet } from "@/components/ui/Sheet";
import { AttachmentPreviewer } from "@/components/mail/ReadingPane/AttachmentPreviewer";
import { DateTimeField } from "@/components/calendar/DateTimeField";
import { NetworkIcon } from "@/components/chat/NetworkIcon";
import { openChatHit } from "@/components/chat/ChatSearchHit";
import { useChatFiles, type ChatFileFilter } from "@/hooks/useFiles";
import { useServerCapability } from "@/hooks/usePgp";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import { apiLinkUrl } from "@/lib/api";
import { dragOutHandler } from "@/lib/dragOut";
import { errorMessage } from "@/lib/apiErrors";
import { networkName } from "@/lib/chat";
import { FILE_TYPES } from "@/lib/filesPlace";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { Attachment } from "@/types/message";
import type { ChatFileGroup, ChatFileItem } from "@/types/files";
import { fileDate, fileSize, useFileTypeLabel } from "./parts";
import { useFilesView } from "./FileGrid";
import { PlaceGrid, RowThumb, type PlaceTile } from "./PlaceGrid";
import { SaveToFilesDialog, type ChatFileRef } from "./SaveToFilesDialog";

const BASE = (process.env.NEXT_PUBLIC_BASE_PATH || "") + "/api";
/** Files a chat shows at once on a desktop before "Show N more". */
const SHOWN_PER_CHAT = 3;

function mediaPath(f: ChatFileItem): string {
  return `/chat/rooms/${encodeURIComponent(f.room_id)}/media/${encodeURIComponent(f.event_id)}`;
}

function asAttachment(f: ChatFileItem): Attachment {
  return { id: f.event_id, filename: f.filename, content_type: f.content_type, size: f.size, content_id: null, inline: false };
}

function downloadPath(f: ChatFileItem): string {
  return `${mediaPath(f)}?download=1&name=${encodeURIComponent(f.filename)}`;
}

/** The file as a drag out of the browser saves it (#123): the download, under its name. */
function dragOutOf(f: ChatFileItem) {
  return { mime: f.content_type, name: f.filename, path: downloadPath(f) };
}

function download(f: ChatFileItem): void {
  const link = document.createElement("a");
  link.href = apiLinkUrl(downloadPath(f));
  link.download = f.filename;
  link.rel = "noopener";
  document.body.appendChild(link);
  link.click();
  link.remove();
}

/** Open the chat at the file's message. */
function showInChat(f: ChatFileItem): void {
  openChatHit({ room: f.room_id, event_id: f.event_id });
}

/**
 * The file's thumbnail for a row (`small`) or a tile (`grid`): only for a
 * picture or video with a cheap one (the sender's, or the homeserver's of a
 * plain picture; never the original). Null: the type's icon.
 */
function thumbOf(f: ChatFileItem, size: "small" | "grid"): string | null {
  return f.thumbnail ? apiLinkUrl(`${mediaPath(f)}?thumbnail=${size}`) : null;
}

interface Handlers {
  preview: (items: ChatFileItem[], index: number) => void;
  save: (f: ChatFileItem) => void;
}

function FileActions({
  f,
  siblings,
  index,
  handlers,
  isMobile,
  compact = false,
}: {
  f: ChatFileItem;
  siblings: ChatFileItem[];
  index: number;
  handlers: Handlers;
  isMobile: boolean;
  /** Only the ⋯ (a tile), not the Save to Files shortcut beside it. */
  compact?: boolean;
}) {
  const t = useTranslations("files");
  const tc = useTranslations("common");
  const [open, setOpen] = useState(false);
  const label = t("actionsFor", { name: f.filename });
  const actions = [
    { key: "preview", label: t("preview"), icon: <Eye className="size-4" />, run: () => handlers.preview(siblings, index) },
    { key: "download", label: tc("download"), icon: <Download className="size-4" />, run: () => download(f) },
    { key: "save", label: t("saveToFiles"), icon: <FolderInput className="size-4" />, run: () => handlers.save(f) },
    { key: "show", label: t("showInChat"), icon: <MessageCircle className="size-4" />, run: () => showInChat(f) },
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
          onClick={() => handlers.save(f)}
          className="hidden size-8 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground sm:flex"
          aria-label={t("saveToFilesName", { name: f.filename })}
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

function FileRow({
  f,
  siblings,
  index,
  handlers,
  isMobile,
  showChat,
}: {
  f: ChatFileItem;
  siblings: ChatFileItem[];
  index: number;
  handlers: Handlers;
  isMobile: boolean;
  /** In one list: the chat and network too. */
  showChat: boolean;
}) {
  const t = useTranslations("files.chat");
  const sender = f.own ? t("you") : f.sender_name || f.sender;
  return (
    <li
      className="flex items-center gap-2.5 px-3 py-1.5 hover:bg-accent/40"
      data-testid="chat-file"
      draggable={!isMobile || undefined}
      onDragStart={isMobile ? undefined : dragOutHandler(dragOutOf(f))}
    >
      <RowThumb src={thumbOf(f, "small")} type={f.file_type} isMobile={isMobile} testId="chat-file-thumb" />
      <div className="min-w-0 flex-1">
        <button type="button" onClick={() => handlers.preview(siblings, index)} className="block max-w-full truncate text-left text-sm hover:underline" title={f.filename}>
          {f.filename}
        </button>
        <div className="flex min-w-0 items-center gap-1 truncate text-xs text-muted-foreground">
          {showChat && <NetworkIcon network={f.network} className="size-3 shrink-0" />}
          <span className="truncate">
            {f.size > 0 ? `${fileSize(f.size)} · ` : ""}
            {showChat ? `${f.room_name} · ` : ""}
            {sender} · {fileDate(f.date)}
          </span>
        </div>
      </div>
      <FileActions f={f} siblings={siblings} index={index} handlers={handlers} isMobile={isMobile} />
    </li>
  );
}

/**
 * One chat's files. On a desktop they show at once, the first three and
 * "Show N more"; on a phone the chat folds, with its newest file's name and
 * how many more.
 */
/** A chat's name and network, with its newest file's date. */
function ChatTitle({ g }: { g: ChatFileGroup }) {
  return (
    <div className="flex min-w-0 items-baseline gap-2">
      <NetworkIcon network={g.network} className="size-3.5 shrink-0 self-center" />
      <span className="min-w-0 truncate text-sm font-medium">{g.room_name || networkName(g.network)}</span>
      <span className="ml-auto shrink-0 text-xs text-muted-foreground">{fileDate(g.date)}</span>
    </div>
  );
}

function GroupRow({ g, handlers, isMobile }: { g: ChatFileGroup; handlers: Handlers; isMobile: boolean }) {
  const t = useTranslations("files.chat");
  const [open, setOpen] = useState(false);
  const id = `chat-group-${g.account}-${g.room_id}`;
  const header = (
    <div className="min-w-0 flex-1">
      <ChatTitle g={g} />
      <div className="mt-0.5 flex min-w-0 items-center gap-1.5 text-xs text-muted-foreground">
        <span className="shrink-0">{networkName(g.network)}</span>
        <span>·</span>
        <span className="shrink-0">{t("files", { count: g.files.length })}</span>
        {isMobile && !open && (
          <span className="min-w-0 truncate">
            · {g.files[0].filename}
            {g.files.length > 1 ? ` +${g.files.length - 1}` : ""}
          </span>
        )}
      </div>
    </div>
  );
  if (isMobile) {
    return (
      <li className="border-b border-border" data-testid="chat-file-group">
        <button
          type="button"
          onClick={() => setOpen((o) => !o)}
          aria-expanded={open}
          aria-controls={id}
          className="flex w-full items-start gap-2 px-3 py-2 text-left hover:bg-accent/40"
        >
          {open ? <ChevronDown className="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-hidden /> : <ChevronRight className="mt-0.5 size-4 shrink-0 text-muted-foreground" aria-hidden />}
          {header}
        </button>
        {open && (
          <ul id={id} className="pb-1 pl-6">
            {g.files.map((f, i) => (
              <FileRow key={f.event_id} f={f} siblings={g.files} index={i} handlers={handlers} isMobile showChat={false} />
            ))}
          </ul>
        )}
      </li>
    );
  }
  const hidden = g.files.length - SHOWN_PER_CHAT;
  const shown = open || hidden <= 0 ? g.files : g.files.slice(0, SHOWN_PER_CHAT);
  return (
    <li className="border-b border-border" data-testid="chat-file-group">
      <div className="flex items-start gap-2 px-3 pt-2">{header}</div>
      <ul id={id} className="pb-1 pl-3">
        {shown.map((f, i) => (
          <FileRow key={f.event_id} f={f} siblings={g.files} index={i} handlers={handlers} isMobile={false} showChat={false} />
        ))}
      </ul>
      {hidden > 0 && (
        <button type="button" aria-expanded={open} aria-controls={id} onClick={() => setOpen((o) => !o)} className="mb-2 ml-6 text-xs text-primary hover:underline">
          {open ? t("fewer") : t("more", { count: hidden })}
        </button>
      )}
    </li>
  );
}

/** Pages of groups as one: a chat that comes again on a later page joins its first group. */
function mergeGroups(pages: ChatFileGroup[][]): ChatFileGroup[] {
  const out: ChatFileGroup[] = [];
  for (const page of pages) {
    for (const g of page) {
      const same = out.find((x) => x.account === g.account && x.room_id === g.room_id);
      if (same) same.files = [...same.files, ...g.files];
      else out.push({ ...g, files: [...g.files] });
    }
  }
  return out;
}

const SELECT = "h-8 rounded-md border border-border bg-background px-2 text-sm";

/**
 * Chat files: the files posted in the user's chats (images, documents,
 * videos, audio; no stickers or voice messages), newest first, by chat or
 * as one list, filtered by type, sender, chat, network and date. Read-only:
 * each file can be previewed, downloaded, saved to My files or followed to
 * its message in the chat.
 */
export function ChatFilesView({ isMobile, query }: { isMobile: boolean; query: string }) {
  const t = useTranslations("files.chat");
  const tf = useTranslations("files");
  const typeLabel = useFileTypeLabel();
  const officePreview = useServerCapability("office_preview", false);
  const [grouped, setGrouped] = useState(true);
  const [type, setType] = useState("");
  const [sender, setSender] = useState("");
  const [chat, setChat] = useState("");
  const [network, setNetwork] = useState("");
  const [after, setAfter] = useState("");
  const [before, setBefore] = useState("");
  const senderQ = useDebouncedValue(sender.trim(), 300);
  const chatQ = useDebouncedValue(chat.trim(), 300);
  const [showFilters, setShowFilters] = useState(false);
  const active = [type, sender.trim(), chat.trim(), network, after, before].filter(Boolean).length;
  const filter: ChatFileFilter = useMemo(
    () => ({
      q: query || undefined,
      type: type || undefined,
      sender: senderQ || undefined,
      chat: chatQ || undefined,
      network: network || undefined,
      after: after || undefined,
      before: before || undefined,
    }),
    [query, type, senderQ, chatQ, network, after, before],
  );
  const { data, isLoading, isError, error, hasNextPage, fetchNextPage, isFetchingNextPage } = useChatFiles(filter, grouped);
  const pages = data?.pages;
  const groups = useMemo(() => (grouped ? mergeGroups((pages ?? []).map((p) => p.groups)) : []), [grouped, pages]);
  const items = useMemo(() => (grouped ? [] : (pages ?? []).flatMap((p) => p.items)), [grouped, pages]);
  // The networks seen, kept while one is chosen (the list then shows only it).
  const [networks, setNetworks] = useState<string[]>([]);
  const seen = new Set([...groups.map((g) => g.network), ...items.map((i) => i.network)]);
  if ([...seen].some((n) => !networks.includes(n))) setNetworks([...new Set([...networks, ...seen])].sort((a, b) => networkName(a).localeCompare(networkName(b))));

  const [preview, setPreview] = useState<{ items: ChatFileItem[]; index: number } | null>(null);
  const [saving, setSaving] = useState<ChatFileRef | null>(null);
  const handlers: Handlers = {
    preview: (list, index) => setPreview({ items: list, index }),
    save: (f) => setSaving({ roomId: f.room_id, eventId: f.event_id, filename: f.filename }),
  };
  const empty = grouped ? groups.length === 0 : items.length === 0;
  const asGrid = useFilesView("chat") === "grid";
  const tile = (f: ChatFileItem, list: ChatFileItem[], index: number, showChat: boolean): PlaceTile => {
    const sender = f.own ? t("you") : f.sender_name || f.sender;
    return {
      key: `${f.account}-${f.event_id}`,
      name: f.filename,
      meta: [f.size > 0 ? fileSize(f.size) : null, showChat ? f.room_name : null, sender, fileDate(f.date)].filter(Boolean).join(" · "),
      thumb: thumbOf(f, "grid"),
      type: f.file_type,
      open: () => handlers.preview(list, index),
      actions: <FileActions f={f} siblings={list} index={index} handlers={handlers} isMobile={isMobile} compact />,
      dragOut: dragOutOf(f),
    };
  };
  const byId = (id: string) => preview?.items.find((x) => x.event_id === id);

  return (
    <div className="flex min-h-0 flex-1 flex-col" data-testid="chat-files-view">
      <div className="flex flex-wrap items-center gap-2 border-b border-border px-3 py-2">
        <div role="group" aria-label={t("showAs")} className="flex rounded-md border border-border">
          <button type="button" aria-pressed={grouped} onClick={() => setGrouped(true)} className={cn("rounded-l-md px-2.5 py-1 text-xs", grouped && "bg-accent font-medium")}>
            {t("byChat")}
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
            <input aria-label={t("sender")} placeholder={t("sender")} value={sender} onChange={(e) => setSender(e.target.value)} className={cn(SELECT, "w-32")} />
            <input aria-label={t("chat")} placeholder={t("chat")} value={chat} onChange={(e) => setChat(e.target.value)} className={cn(SELECT, "w-32")} />
            {(networks.length > 1 || network) && (
              <select aria-label={t("network")} value={network} onChange={(e) => setNetwork(e.target.value)} className={SELECT}>
                <option value="">{t("allNetworks")}</option>
                {networks.map((n) => (
                  <option key={n} value={n}>
                    {networkName(n)}
                  </option>
                ))}
              </select>
            )}
            <div className="flex items-center gap-1 text-xs text-muted-foreground">
              <span aria-hidden>{t("after")}</span>
              <DateTimeField dateOnly value={after} onChange={setAfter} ariaLabel={t("after")} className="h-8 w-36 text-sm" />
            </div>
            <div className="flex items-center gap-1 text-xs text-muted-foreground">
              <span aria-hidden>{t("before")}</span>
              <DateTimeField dateOnly value={before} onChange={setBefore} ariaLabel={t("before")} className="h-8 w-36 text-sm" />
            </div>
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
            label={tf("chatFiles")}
            isMobile={isMobile}
            groups={
              grouped
                ? groups.map((g) => ({ key: `${g.account}-${g.room_id}`, header: <ChatTitle g={g} />, tiles: g.files.map((f, i) => tile(f, g.files, i, false)) }))
                : [{ key: "all", tiles: items.map((f, i) => tile(f, items, i, true)) }]
            }
          />
        ) : grouped ? (
          <ul aria-label={tf("chatFiles")}>
            {groups.map((g) => (
              <GroupRow key={`${g.account}-${g.room_id}`} g={g} handlers={handlers} isMobile={isMobile} />
            ))}
          </ul>
        ) : (
          <ul aria-label={tf("chatFiles")} className="divide-y divide-border">
            {items.map((f, i) => (
              <FileRow key={`${f.account}-${f.event_id}`} f={f} siblings={items} index={i} handlers={handlers} isMobile={isMobile} showChat />
            ))}
          </ul>
        )}
        {hasNextPage && (
          <div className="flex justify-center p-3">
            <button
              type="button"
              onClick={() => void fetchNextPage()}
              disabled={isFetchingNextPage}
              className="inline-flex items-center gap-1.5 rounded-md border border-border px-3 py-1 text-sm hover:bg-accent disabled:opacity-60"
            >
              {isFetchingNextPage && <Loader2 className="size-3.5 animate-spin" aria-hidden />}
              {tf("loadMore")}
            </button>
          </div>
        )}
      </div>
      {preview && (
        <AttachmentPreviewer
          // The chat's files to step through (one list: all that are loaded).
          attachments={preview.items.map(asAttachment)}
          baseUrl={BASE}
          accountId={null}
          urlOf={(att) => apiLinkUrl(mediaPath(byId(att.id) ?? preview.items[preview.index]))}
          officeUrlOf={(att) => apiLinkUrl(`${mediaPath(byId(att.id) ?? preview.items[preview.index])}/preview.pdf`)}
          initialIndex={preview.index}
          onClose={() => setPreview(null)}
          officePreview={officePreview}
          actions={(att) => {
            const f = byId(att.id);
            if (!f) return null;
            return (
              <>
                <button
                  type="button"
                  onClick={() => handlers.save(f)}
                  className="rounded-md p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
                  title={tf("saveToFiles")}
                  aria-label={tf("saveToFiles")}
                >
                  <FolderInput className="size-4" />
                </button>
                <button
                  type="button"
                  onClick={() => {
                    setPreview(null);
                    showInChat(f);
                  }}
                  className="rounded-md p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
                  title={tf("showInChat")}
                  aria-label={tf("showInChat")}
                >
                  <MessageCircle className="size-4" />
                </button>
              </>
            );
          }}
        />
      )}
      {saving && <SaveToFilesDialog chatFile={saving} onClose={() => setSaving(null)} />}
    </div>
  );
}

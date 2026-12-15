"use client";

import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Download, ExternalLink, File, Film, Image as ImageIcon, Music } from "lucide-react";
import { dragOutHandler } from "@/lib/dragOut";
import { chatDownloadName, chatMediaPath, chatMediaUrl, fitBox, isInlineImage, previewSiteLabel } from "@/lib/chatMedia";
import { networkName } from "@/lib/chat";
import { CHAT_ROOMS_KEY } from "@/hooks/useChat";
import { ImageViewer } from "@/components/shared/ImageViewer";
import { SaveToFilesDialog } from "@/components/files/SaveToFilesDialog";
import { useFilesEnabled } from "@/hooks/useFiles";
import { formatFileSize } from "@/lib/i18n/format";
import { useTranslations } from "@/lib/i18n";
import type { ChatLinkPreview, ChatMedia as Media, ChatMessage, ChatRoomsResponse } from "@/types/chat";

const ICONS: Record<string, typeof File> = { "m.image": ImageIcon, "m.video": Film, "m.audio": Music };

/**
 * A link preview the bridge sent: the picture (through this server, loaded when scrolled near, a GIF
 * as it is so it moves), the site, title and description; the card opens the link in a new tab.
 * Nothing is fetched from the link itself.
 */
export function LinkPreviewCard({ room, eventId, preview }: { room: string; eventId: string; preview: ChatLinkPreview }) {
  const [broken, setBroken] = useState(false);
  let host = "";
  try {
    const u = new URL(preview.url);
    if (u.protocol !== "https:" && u.protocol !== "http:") return null;
    host = u.hostname;
  } catch {
    return null;
  }
  const img = preview.image;
  const box = img ? fitBox(img.width, img.height, 360) : null;
  const text = preview.title || preview.description;
  const site = previewSiteLabel(preview.site, host);
  return (
    <a
      href={preview.url}
      target="_blank"
      rel="noopener noreferrer"
      className="mt-1.5 block max-w-[360px] overflow-hidden rounded-lg border border-border bg-background/60 text-left no-underline hover:bg-accent/40"
      data-testid="chat-link-preview"
    >
      {img && !broken && (
        // eslint-disable-next-line @next/next/no-img-element -- served by the API, not a static asset
        <img
          src={chatMediaUrl(room, eventId, { preview: preview.index })}
          alt=""
          loading="lazy"
          decoding="async"
          referrerPolicy="no-referrer"
          onError={() => setBroken(true)}
          className={box ? "block w-full bg-black/5 object-cover dark:bg-white/10" : "block max-h-64 w-full object-cover"}
          style={box ? { aspectRatio: `${box.width} / ${box.height}` } : undefined}
          data-testid="chat-link-preview-image"
        />
      )}
      <span className="block px-2.5 py-1.5">
        <span className="flex items-center gap-1 text-[11px] text-muted-foreground">
          <ExternalLink className="size-3 shrink-0" aria-hidden />
          {/* The address it opens, always: the site name is the sender's word. */}
          <span className="shrink-0 font-medium" data-testid="chat-link-preview-host">
            {host}
          </span>
          {site && <span className="truncate">· {site}</span>}
        </span>
        {preview.title && <span className="line-clamp-2 block text-sm font-medium text-foreground">{preview.title}</span>}
        {preview.description && <span className="line-clamp-3 block text-xs text-muted-foreground">{preview.description}</span>}
        {!text && <span className="block truncate text-xs text-muted-foreground">{preview.url}</span>}
      </span>
    </a>
  );
}


/** A file to download: its kind, name and size. Dragged out of the browser, it is saved there (#123; `path`: its download). */
function FileCard({ media, name, href, path }: { media: Media; name: string; href: string; path: string }) {
  const tc = useTranslations("common");
  const Icon = ICONS[media.msgtype] ?? File;
  return (
    <a
      href={href}
      download={name}
      onDragStart={dragOutHandler({ mime: media.mimetype, name, path })}
      className="flex min-w-0 max-w-xs items-center gap-2.5 rounded-md bg-black/5 px-2.5 py-2 hover:bg-black/10 dark:bg-white/10 dark:hover:bg-white/15"
      data-testid="chat-file"
      title={tc("download")}
    >
      <Icon className="size-5 shrink-0 opacity-70" aria-hidden />
      <span className="min-w-0 flex-1">
        <span className="block truncate text-sm font-medium">{name}</span>
        {media.size != null && <span className="block text-xs opacity-70">{formatFileSize(media.size)}</span>}
      </span>
      <Download className="size-4 shrink-0 opacity-70" aria-hidden />
    </a>
  );
}

/**
 * A media message's file in the timeline: a picture (its thumbnail, loaded
 * when scrolled near; click opens it large), a video or audio player (nothing
 * loads until played), else a file card to download. The bytes come through
 * this server (GET /chat/rooms/{room}/media/{event}), decrypted there.
 */
export function ChatMediaView({ room, m }: { room: string; m: ChatMessage }) {
  const t = useTranslations("chat");
  const [open, setOpen] = useState(false);
  const [broken, setBroken] = useState(false);
  const [saving, setSaving] = useState(false);
  const filesOn = useFilesEnabled();
  const qc = useQueryClient();
  const media = m.media;
  if (!media || !m.event_id) return null;
  const network = qc.getQueryData<ChatRoomsResponse>(CHAT_ROOMS_KEY)?.rooms.find((r) => r.id === room)?.network ?? null;
  const saveAs = chatDownloadName(m.filename, media.msgtype, media.mimetype, m.ts, network ? networkName(network) : null);
  const name = (media.msgtype === "m.sticker" ? m.body : null) || saveAs;
  const url = chatMediaUrl(room, m.event_id);
  const download = chatMediaUrl(room, m.event_id, { download: true, name: saveAs });
  const picture = (media.msgtype === "m.image" || media.msgtype === "m.sticker") && isInlineImage(media.mimetype ?? "image/");

  if (picture && !broken) {
    const sticker = media.msgtype === "m.sticker";
    const box = fitBox(media.width ?? media.thumbnail?.width, media.height ?? media.thumbnail?.height, sticker ? 160 : 320);
    const src = media.thumbnail ? chatMediaUrl(room, m.event_id, { thumbnail: true }) : url;
    return (
      <>
        <button
          type="button"
          onClick={() => setOpen(true)}
          className="block max-w-full overflow-hidden rounded-lg bg-black/5 dark:bg-white/10"
          style={box ? { width: box.width, aspectRatio: `${box.width} / ${box.height}` } : undefined}
          aria-label={t("openPicture", { name })}
          data-testid="chat-image"
        >
          {/* eslint-disable-next-line @next/next/no-img-element -- served by the API, not a static asset */}
          <img
            src={src}
            alt={name}
            loading="lazy"
            decoding="async"
            onError={() => setBroken(true)}
            className={box ? "size-full object-cover" : "max-h-80 max-w-full"}
          />
        </button>
        {open && (
          <ImageViewer
            src={url}
            download={download}
            name={name}
            onSaveToFiles={filesOn ? () => setSaving(true) : null}
            onClose={() => setOpen(false)}
          />
        )}
        {saving && <SaveToFilesDialog chatFile={{ roomId: room, eventId: m.event_id, filename: saveAs }} onClose={() => setSaving(false)} />}
      </>
    );
  }

  if (media.msgtype === "m.video" && !broken) {
    const box = fitBox(media.width, media.height, 360);
    return (
      <video
        controls
        preload="none"
        poster={media.thumbnail ? chatMediaUrl(room, m.event_id, { thumbnail: true }) : undefined}
        src={url}
        onError={() => setBroken(true)}
        className="max-h-96 max-w-full rounded-lg bg-black"
        style={box ? { width: box.width, aspectRatio: `${box.width} / ${box.height}` } : undefined}
        data-testid="chat-video"
        aria-label={name}
      />
    );
  }

  if (media.msgtype === "m.audio" && !broken) {
    return (
      <div className="flex max-w-xs flex-col gap-1" data-testid="chat-audio">
        <audio controls preload="none" src={url} onError={() => setBroken(true)} className="w-72 max-w-full" aria-label={name} />
        <a href={download} download={name} className="truncate text-xs underline-offset-2 opacity-70 hover:underline">
          {name}
        </a>
      </div>
    );
  }

  return <FileCard media={media} name={name} href={download} path={chatMediaPath(room, m.event_id, { download: true, name: saveAs })} />;
}

/**
 * Files in chat: their URLs on this server, what a bridged network takes
 * (`com.beeper.room_features`, mirrored on the server), and what the browser
 * works out before sending (picture size, a thumbnail, a clip's length).
 */
import { apiLinkUrl } from "@/lib/api";
import { scaledSize } from "@/lib/imageResize";
import type { RoomFeatures } from "@/types/chat";

/** The server's limit per file (backend matrix/media.rs MAX_UPLOAD). */
export const MAX_CHAT_UPLOAD = 50 * 1024 * 1024;
/** The room features' file entry for voice messages (MSC3245). */
export const VOICE_TYPE = "org.matrix.msc3245.voice";
/** Longest side of a thumbnail made here. */
const THUMB_SIDE = 800;

type MediaOpts = { thumbnail?: boolean; download?: boolean; preview?: number; name?: string };

/** The URL of a message's file, its thumbnail, or a download of it. */
export function chatMediaUrl(room: string, eventId: string, opts: MediaOpts = {}): string {
  return apiLinkUrl(chatMediaPath(room, eventId, opts));
}

/** The API path of a message's file, its thumbnail, or a download of it (no account). */
export function chatMediaPath(room: string, eventId: string, opts: MediaOpts = {}): string {
  const q =
    opts.preview !== undefined
      ? `?preview=${opts.preview}`
      : opts.thumbnail
        ? "?thumbnail=1"
        : opts.download
          ? `?download=1${opts.name ? `&name=${encodeURIComponent(opts.name)}` : ""}`
          : "";
  return `/chat/rooms/${encodeURIComponent(room)}/media/${encodeURIComponent(eventId)}${q}`;
}

/** The message type a file goes as (the server's SDK picks the same). */
export function msgtypeFor(mime: string): string {
  const major = mime.split(";")[0].trim().toLowerCase().split("/")[0];
  if (major === "image") return "m.image";
  if (major === "video") return "m.video";
  if (major === "audio") return "m.audio";
  return "m.file";
}

/** Images shown in the page: raster types only (never SVG). */
export function isInlineImage(mime: string | null | undefined): boolean {
  const t = (mime ?? "").split(";")[0].trim().toLowerCase();
  return t.startsWith("image/") && !t.includes("svg") && !t.includes("xml");
}

export type FileRefusal = { reason: "tooLarge"; max: number } | { reason: "notAllowed" };

function mimeLevel(types: Record<string, number>, mime: string): number | undefined {
  const t = mime.split(";")[0].trim().toLowerCase();
  const major = t.split("/")[0];
  for (const k of [t, `${major}/*`, "*/*"]) {
    const v = types[k];
    if (typeof v === "number") return v;
  }
  return undefined;
}

/**
 * Whether a room takes a file (null) or why not: the network's file kinds
 * and types (support level above 0) and size limit, and this server's own
 * limit. Same rules as the server's check_file.
 */
export function checkChatFile(
  features: RoomFeatures | null | undefined,
  file: { type: string; size: number },
  voice = false,
): FileRefusal | null {
  if (file.size > MAX_CHAT_UPLOAD) return { reason: "tooLarge", max: MAX_CHAT_UPLOAD };
  const files = features?.file;
  if (!files || typeof files !== "object") return null;
  const mime = file.type || "application/octet-stream";
  // A voice message goes by the network's voice entry when it has one.
  const kind = voice && msgtypeFor(mime) === "m.audio" && files[VOICE_TYPE] ? VOICE_TYPE : msgtypeFor(mime);
  const f = files[kind];
  if (!f || typeof f !== "object") return { reason: "notAllowed" };
  if (f.mime_types && Object.keys(f.mime_types).length > 0) {
    const level = mimeLevel(f.mime_types, mime);
    if (level === undefined || level <= 0) return { reason: "notAllowed" };
  }
  if (typeof f.max_size === "number" && f.max_size > 0 && file.size > f.max_size) return { reason: "tooLarge", max: f.max_size };
  return null;
}

/** What goes with a file: the picture's size, a thumbnail, a clip's length (each when the browser can tell). */
export interface FileExtras {
  width?: number;
  height?: number;
  duration?: number;
  thumbnail?: { blob: Blob; width: number; height: number };
}

async function canvasThumb(source: CanvasImageSource, w: number, h: number): Promise<FileExtras["thumbnail"]> {
  const size = scaledSize({ width: w, height: h }, THUMB_SIDE);
  const canvas = document.createElement("canvas");
  canvas.width = size.width;
  canvas.height = size.height;
  const ctx = canvas.getContext("2d");
  if (!ctx) return undefined;
  ctx.drawImage(source, 0, 0, size.width, size.height);
  const blob = await new Promise<Blob | null>((resolve) => canvas.toBlob(resolve, "image/jpeg", 0.8));
  return blob ? { blob, ...size } : undefined;
}

function mediaElementInfo(file: File, kind: "video" | "audio"): Promise<FileExtras> {
  return new Promise((resolve) => {
    const el = document.createElement(kind);
    const url = URL.createObjectURL(file);
    const done = (x: FileExtras) => {
      URL.revokeObjectURL(url);
      resolve(x);
    };
    const timer = setTimeout(() => done({}), 5000);
    el.preload = "metadata";
    el.muted = true;
    el.onerror = () => {
      clearTimeout(timer);
      done({});
    };
    el.onloadedmetadata = () => {
      const duration = Number.isFinite(el.duration) ? Math.round(el.duration * 1000) : undefined;
      if (kind === "audio") {
        clearTimeout(timer);
        done({ duration });
        return;
      }
      const v = el as HTMLVideoElement;
      const base = { duration, width: v.videoWidth || undefined, height: v.videoHeight || undefined };
      v.onseeked = async () => {
        clearTimeout(timer);
        const thumbnail = v.videoWidth ? await canvasThumb(v, v.videoWidth, v.videoHeight).catch(() => undefined) : undefined;
        done({ ...base, thumbnail });
      };
      v.currentTime = Math.min(0.1, (v.duration || 0) / 2);
    };
    el.src = url;
  });
}

/** The extras of a file, as far as this browser can make them; never throws. */
export async function fileExtras(file: File): Promise<FileExtras> {
  try {
    const type = msgtypeFor(file.type);
    if (type === "m.image" && isInlineImage(file.type) && typeof createImageBitmap === "function") {
      const bmp = await createImageBitmap(file, { imageOrientation: "from-image" });
      const extras: FileExtras = { width: bmp.width, height: bmp.height };
      // Small pictures need no thumbnail of their own.
      if (Math.max(bmp.width, bmp.height) > THUMB_SIDE && !/gif/i.test(file.type)) {
        extras.thumbnail = await canvasThumb(bmp, bmp.width, bmp.height);
      }
      bmp.close();
      return extras;
    }
    if (type === "m.video" && typeof document !== "undefined") return await mediaElementInfo(file, "video");
    if (type === "m.audio" && typeof document !== "undefined") return await mediaElementInfo(file, "audio");
  } catch {
    // Not decodable here: the file goes without extras.
  }
  return {};
}

/** The form a file is sent with (POST /chat/rooms/{room}/attachments). */
export function chatFileForm(
  file: File,
  extras: FileExtras,
  options: { replyTo?: string | null; thread?: string | null; voice?: { waveform: number[]; duration?: number } | null } = {},
): FormData {
  const form = new FormData();
  // A recording's length as measured (a recorded WebM file does not say it).
  if (!extras.duration && options.voice?.duration) extras = { ...extras, duration: options.voice.duration };
  form.append("file", file, file.name || "file");
  if (options.replyTo) form.append("reply_to", options.replyTo);
  if (options.thread) form.append("thread", options.thread);
  if (options.voice) {
    form.append("voice", "1");
    if (options.voice.waveform.length > 0) form.append("waveform", options.voice.waveform.map((v) => v.toFixed(3)).join(","));
  }
  for (const k of ["width", "height", "duration"] as const) {
    const v = extras[k];
    if (typeof v === "number" && v > 0) form.append(k, String(v));
  }
  if (extras.thumbnail) {
    form.append("thumbnail", extras.thumbnail.blob, "thumbnail.jpg");
    form.append("thumbnail_width", String(extras.thumbnail.width));
    form.append("thumbnail_height", String(extras.thumbnail.height));
  }
  return form;
}

/** The size a picture is shown at in the timeline, keeping its shape. */
/**
 * The text a bridge adds for a Slack unfurl that is only a picture ("400x216px image" in a quote at
 * the end), which carries nothing to read: left out of the HTML and the plain text. Matched exactly,
 * so a quote someone wrote stays.
 */
const UNFURL_IMAGE_HTML = /\s*(?:<br\s*\/?>)?\s*<blockquote>\s*\d+\s*[x×]\s*\d+\s*px image\s*(?:<br\s*\/?>)?\s*<\/blockquote>\s*$/i;
const UNFURL_IMAGE_TEXT = /\n*>\s?\d+\s*[x×]\s*\d+\s*px image\s*$/i;

export function withoutUnfurlFallback(body: string, formatted: string | null | undefined): { body: string; formatted: string | null } {
  return {
    body: body.replace(UNFURL_IMAGE_TEXT, ""),
    formatted: formatted ? formatted.replace(UNFURL_IMAGE_HTML, "") : (formatted ?? null),
  };
}

export function fitBox(width: number | null | undefined, height: number | null | undefined, max = 320): { width: number; height: number } | null {
  if (!width || !height || width <= 0 || height <= 0) return null;
  const scale = Math.min(1, max / Math.max(width, height));
  return { width: Math.max(48, Math.round(width * scale)), height: Math.max(48, Math.round(height * scale)) };
}

/** Names bridges give files the network sent without one (WhatsApp `image.jpg`, Telegram `image`). */
const PLACEHOLDER_NAME = /^(image|video|audio|sticker|file|voice message|live_photo|photo|gif)(\.[a-z0-9]+)?$/i;

const EXTENSIONS: Record<string, string> = {
  "image/jpeg": ".jpg",
  "image/png": ".png",
  "image/gif": ".gif",
  "image/webp": ".webp",
  "image/heic": ".heic",
  "video/mp4": ".mp4",
  "video/quicktime": ".mov",
  "video/webm": ".webm",
  "audio/ogg": ".ogg",
  "audio/mpeg": ".mp3",
  "audio/mp4": ".m4a",
  "application/pdf": ".pdf",
};

const pad = (n: number) => String(n).padStart(2, "0");

/**
 * The name a chat file downloads as: its own name when the network sent one
 * (Slack, documents), else one in the manner of WhatsApp's app ("WhatsApp
 * Image 2026-12-10 at 15.22.33.jpg", local time); with an extension from its
 * type when the name has none.
 */
export function chatDownloadName(
  filename: string | null | undefined,
  msgtype: string | null | undefined,
  mimetype: string | null | undefined,
  ts: number | null | undefined,
  networkName: string | null,
): string {
  const ext = EXTENSIONS[(mimetype ?? "").split(";")[0].trim().toLowerCase()] ?? "";
  const given = (filename ?? "").trim();
  let name = given;
  if (!given || PLACEHOLDER_NAME.test(given)) {
    const kind = { "m.image": "Image", "m.video": "Video", "m.audio": "Audio", "m.sticker": "Sticker" }[msgtype ?? ""] ?? "File";
    const d = ts ? new Date(ts) : null;
    const when = d ? ` ${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} at ${pad(d.getHours())}.${pad(d.getMinutes())}.${pad(d.getSeconds())}` : "";
    // The time's dots are no extension: this name always gets the type's.
    return `${networkName ? `${networkName} ` : ""}${kind}${when}${ext}`;
  }
  if (ext && !/\.[a-z0-9]{1,5}$/i.test(name)) name += ext;
  return name;
}

/** The last two labels of a host name, without `www.` (`news.example.co` → `example.co`). */
function baseDomain(host: string): string {
  return host.toLowerCase().replace(/^www\./, "").split(".").slice(-2).join(".");
}

/**
 * The site name a link preview may show after the address it opens, or null.
 * The name is the sender's word: a name like "Example" shows, but one that
 * reads as an address (`bank.example`) only when it is the card's own site,
 * so a card can't claim another site's address.
 */
export function previewSiteLabel(site: string | null | undefined, host: string): string | null {
  const name = site?.trim();
  if (!name || name.toLowerCase() === host.toLowerCase()) return null;
  const looksLikeAddress = /^[^\s/]+\.[a-z]{2,}$/i.test(name);
  if (looksLikeAddress && baseDomain(name) !== baseDomain(host)) return null;
  return name;
}

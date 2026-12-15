/**
 * Pictures in a mail's text (and chat pictures): where one comes from, a name
 * to save it under, and saving or copying it in the browser.
 *
 * Where a picture of a mail comes from decides what can be done with it:
 * - `inline`: a cid: part of the message (`/api/inline/{key}/{part}/{name}`),
 *   which is one of its attachments (Save to Files as an attachment);
 * - `proxy`: a remote picture through this server's image proxy
 *   (`/api/img/...`), shown only when the message's images are allowed;
 * - `data`: bytes the sender wrote into the HTML (`data:image/...`);
 * - `local`: a `blob:` picture of a message decrypted in this browser
 *   (not on the server: no Save to Files).
 * A picture loaded straight from another site (the image proxy off) is none
 * of these: the browser's own menu is left for it (it can save that, this
 * page cannot read it).
 */
import { toast } from "sonner";

export type BodyImageKind = "inline" | "proxy" | "data" | "local";

export interface BodyImage {
  src: string;
  kind: BodyImageKind;
  /** A file name for it. */
  name: string;
  /** `inline`: the message's attachment it is. */
  part?: string;
}

const INLINE_PATH = /\/api\/inline\/[0-9a-f]{32}\/(\d+)\/([^/?#]*)/;
const PROXY_PATH = /\/api\/img\/[^/]+\/\d+\/[^/]+\/([^/?#]+)/;

const EXTENSIONS: Record<string, string> = {
  "image/jpeg": "jpg",
  "image/jpg": "jpg",
  "image/pjpeg": "jpg",
  "image/gif": "gif",
  "image/webp": "webp",
  "image/svg+xml": "svg",
  "image/bmp": "bmp",
  "image/avif": "avif",
  "image/x-icon": "ico",
  "image/vnd.microsoft.icon": "ico",
  "image/tiff": "tif",
};

/** The file extension for a picture's type (`png` for any other). */
export function imageExtension(mime: string): string {
  return EXTENSIONS[mime.split(";")[0].trim().toLowerCase()] ?? "png";
}

function decode(s: string): string {
  try {
    return decodeURIComponent(s);
  } catch {
    return s;
  }
}

/** A name without what file systems refuse (as the server's names). */
function storable(name: string): string {
  return name
    .replace(/[\u0000-\u001f\u007f/\\:*?"<>|]/g, "")
    .trim()
    .replace(/^\.+|\.+$/g, "")
    .slice(0, 120);
}

/** The last segment of a URL's path (decoded), or null. */
function lastSegment(url: URL): string | null {
  const seg = url.pathname.split("/").filter(Boolean).pop();
  const name = seg ? storable(decode(seg)) : "";
  return name || null;
}

/** The remote address a proxy address stands for (its base64url part), or null. */
function proxiedUrl(u: string): URL | null {
  try {
    const b64 = u.replace(/-/g, "+").replace(/_/g, "/");
    const bytes = Uint8Array.from(atob(b64 + "=".repeat((4 - (b64.length % 4)) % 4)), (c) => c.charCodeAt(0));
    return new URL(new TextDecoder().decode(bytes));
  } catch {
    return null;
  }
}

/**
 * What a picture with `src` is (see the module), or null when this page
 * cannot offer anything for it (another site's picture, a broken address).
 */
export function bodyImageOf(src: string, origin: string = typeof window !== "undefined" ? window.location.origin : ""): BodyImage | null {
  const trimmed = src.trim();
  if (/^data:image\//i.test(trimmed)) {
    const mime = trimmed.slice(5, trimmed.search(/[;,]/) === -1 ? undefined : trimmed.search(/[;,]/));
    return { src: trimmed, kind: "data", name: `image.${imageExtension(mime)}` };
  }
  if (trimmed.startsWith("blob:")) {
    return { src: trimmed, kind: "local", name: "image" };
  }
  let url: URL;
  try {
    url = new URL(trimmed, origin || undefined);
  } catch {
    return null;
  }
  if (url.origin !== origin) return null;
  const inline = INLINE_PATH.exec(url.pathname);
  if (inline) {
    return { src: url.href, kind: "inline", part: inline[1], name: storable(decode(inline[2])) || `image-${inline[1]}` };
  }
  const proxy = PROXY_PATH.exec(url.pathname);
  if (proxy) {
    const remote = proxiedUrl(proxy[1]);
    return { src: url.href, kind: "proxy", name: (remote && lastSegment(remote)) || "image" };
  }
  return null;
}

/** "Save as": the browser downloads `src` (same origin, data: or blob:) as `name`. */
export function saveUrlAs(src: string, name: string): void {
  const a = document.createElement("a");
  a.href = src;
  a.download = name;
  a.rel = "noopener";
  document.body.appendChild(a);
  a.click();
  a.remove();
}

/** Whether this browser can put a picture on the clipboard (a secure context only). */
export function canCopyImages(): boolean {
  return typeof window !== "undefined" && typeof window.ClipboardItem === "function" && typeof navigator.clipboard?.write === "function";
}

/** The picture as PNG (the type every clipboard takes), drawn on a canvas when it is another. */
export async function asPng(blob: Blob): Promise<Blob> {
  if (blob.type === "image/png") return blob;
  const url = URL.createObjectURL(blob);
  try {
    const img = new Image();
    img.src = url;
    await img.decode();
    const canvas = document.createElement("canvas");
    canvas.width = img.naturalWidth;
    canvas.height = img.naturalHeight;
    canvas.getContext("2d")?.drawImage(img, 0, 0);
    const png = await new Promise<Blob | null>((done) => canvas.toBlob(done, "image/png"));
    if (!png) throw new Error("not a picture");
    return png;
  } finally {
    URL.revokeObjectURL(url);
  }
}

/**
 * "Copy image": the picture at `src` (same origin, data: or blob:) on the
 * clipboard as PNG. The item is made at once with the bytes to come, so
 * Safari still counts it as the click's.
 */
export async function copyImage(src: string): Promise<void> {
  const png = fetch(src).then((r) => {
    if (!r.ok) throw new Error(`HTTP ${r.status}`);
    return r.blob();
  }).then(asPng);
  await navigator.clipboard.write([new ClipboardItem({ "image/png": png })]);
}

/** Copy a picture, saying how it went (`done`, `failed`). */
export async function copyImageWithToast(src: string, done: string, failed: string): Promise<void> {
  try {
    await copyImage(src);
    toast.success(done);
  } catch {
    toast.error(failed);
  }
}

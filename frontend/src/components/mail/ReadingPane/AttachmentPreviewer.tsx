"use client";

import { ZoomableImage } from "@/components/shared/ZoomableImage";
import { useState, useEffect, useCallback, useRef, lazy, Suspense } from "react";
import { isTypingTarget } from "@/lib/shortcuts/engine";
import { Dialog, DialogClose, DialogTitle } from "@/components/ui/Dialog";
import {
  Paperclip,
  X,
  Download,
  ChevronLeft,
  ChevronRight,
  FileText,
  FileSpreadsheet,
  Presentation,
  FileAudio,
  FileVideo,
  File,
  CalendarDays,
  Mail,
} from "lucide-react";
import { cn } from "@/lib/utils";
import { formatFileSize } from "./utils";
import { useTranslations } from "@/lib/i18n";
import { IcsPreview } from "./IcsPreview";
import type { Attachment } from "@/types/message";
import { officeKind } from "@/lib/officeTypes";

// pdf.js is large: its chunk is only fetched when a PDF is opened.
const PdfPreview = lazy(() => import("./PdfPreview"));
const MessagePreview = lazy(() => import("./MessagePreview"));

/**
 * The previews open now, the latest last: one opened from inside another (a
 * file of an attached message) takes the keys while it is open.
 */
const openPreviews: symbol[] = [];

/** Keys that scroll the preview (the focus is rarely in what scrolls). */
const SCROLL_KEYS = new Set(["ArrowUp", "ArrowDown", "PageUp", "PageDown", "Home", "End", " "]);

/** What scrolls in a preview: the marked area (data-preview-scroll) with the most to scroll. */
function scrollerIn(root: HTMLElement | null): HTMLElement | null {
  if (!root) return null;
  let best: HTMLElement | null = null;
  for (const el of root.querySelectorAll<HTMLElement>("[data-preview-scroll]")) {
    if (el.scrollHeight - el.clientHeight <= 1) continue;
    if (!best || el.scrollHeight - el.clientHeight > best.scrollHeight - best.clientHeight) best = el;
  }
  return best;
}

function scrollByKey(el: HTMLElement, key: string, shift: boolean) {
  const page = Math.max(40, el.clientHeight * 0.9);
  const top =
    key === "ArrowDown" ? el.scrollTop + 40
    : key === "ArrowUp" ? el.scrollTop - 40
    : key === "PageDown" || (key === " " && !shift) ? el.scrollTop + page
    : key === "PageUp" || key === " " ? el.scrollTop - page
    : key === "Home" ? 0
    : el.scrollHeight;
  el.scrollTo({ top });
}

function isMessageType(ct: string): boolean {
  return ct.toLowerCase() === "message/rfc822";
}

function isCalendarType(ct: string): boolean {
  return ct === "text/calendar" || ct === "application/ics";
}

function isPdfType(ct: string): boolean {
  return ct.toLowerCase() === "application/pdf";
}

function isTextType(ct: string): boolean {
  return ct.toLowerCase().startsWith("text/") && !isCalendarType(ct);
}

function isPgpType(ct: string): boolean {
  return ct.toLowerCase().startsWith("application/pgp");
}

function isVideoType(ct: string): boolean {
  return ct.toLowerCase().startsWith("video/");
}

function isAudioType(ct: string): boolean {
  return ct.toLowerCase().startsWith("audio/");
}

function ThumbnailIcon({ contentType, filename }: { contentType: string; filename?: string | null }) {
  const office = officeKind(contentType, filename);
  if (office === "spreadsheet") return <FileSpreadsheet className="size-6 text-muted-foreground" />;
  if (office === "presentation") return <Presentation className="size-6 text-muted-foreground" />;
  if (office === "document") return <FileText className="size-6 text-muted-foreground" />;
  if (isCalendarType(contentType)) return <CalendarDays className="size-6 text-muted-foreground" />;
  if (isMessageType(contentType)) return <Mail className="size-6 text-muted-foreground" />;
  if (isPdfType(contentType) || isTextType(contentType) || isPgpType(contentType)) return <FileText className="size-6 text-muted-foreground" />;
  if (isVideoType(contentType)) return <FileVideo className="size-6 text-muted-foreground" />;
  if (isAudioType(contentType)) return <FileAudio className="size-6 text-muted-foreground" />;
  return <File className="size-6 text-muted-foreground" />;
}

function TextPreview({ url }: { url: string }) {
  const [text, setText] = useState<string | null>(null);
  const [error, setError] = useState(false);
  const t = useTranslations("reader.attachments");

  useEffect(() => {
    fetch(url)
      .then((r) => r.text())
      .then(setText)
      .catch(() => setError(true));
  }, [url]);

  if (error) return <p className="text-sm text-muted-foreground">{t("previewFailed")}</p>;
  if (text === null) return <p className="text-sm text-muted-foreground">{t("loading")}</p>;

  // React renders {text} as a text node - no HTML escaping needed, no XSS risk.
  return (
    <pre data-preview-scroll="" className="h-full w-full overflow-auto rounded-md bg-muted p-4 font-mono text-xs leading-relaxed text-foreground">
      {text}
    </pre>
  );
}

function DownloadFallback({ url, filename, message }: { url: string; filename: string | null | undefined; message: string }) {
  const tc = useTranslations("common");
  return (
    <div className="flex flex-col items-center gap-4 p-4 text-center">
      <Paperclip className="size-12 text-muted-foreground" />
      <p className="text-sm text-muted-foreground">{message}</p>
      <a
        href={url}
        download={filename ?? undefined}
        className="inline-flex items-center gap-2 rounded-lg bg-primary px-4 py-2 text-sm font-medium text-primary-foreground hover:bg-primary/90"
      >
        <Download className="size-4" />
        {tc("download")}
      </a>
    </div>
  );
}

interface AttachmentPreviewerProps {
  attachments: Attachment[];
  baseUrl: string;
  accountId: string | null;
  initialIndex: number;
  onClose: () => void;
  /** The server converts office files to PDF (capability `office_preview`). */
  officePreview?: boolean;
  /**
   * Where a file is, instead of `baseUrl`/id: the files of a decrypted
   * message are in this browser only (blob: URLs).
   */
  urlOf?: (att: Attachment) => string;
  /**
   * Where a file's office preview (PDF) is, with `urlOf` (Files): office
   * files are converted then too.
   */
  officeUrlOf?: (att: Attachment) => string;
  /** More buttons in the header for the file shown (Save to Files). */
  actions?: (att: Attachment) => React.ReactNode;
}

export function AttachmentPreviewer({
  attachments,
  baseUrl,
  accountId,
  initialIndex,
  onClose,
  officePreview = false,
  urlOf,
  officeUrlOf,
  actions,
}: AttachmentPreviewerProps) {
  const [index, setIndex] = useState(initialIndex);
  const t = useTranslations("reader.attachments");
  const tc = useTranslations("common");
  const att = attachments[index];
  const buildUrl = (attId: string, suffix = "") => {
    const local = urlOf && attachments.find((a) => a.id === attId);
    if (local) return urlOf(local);
    const path = `${baseUrl}/${attId}${suffix}`;
    return accountId ? `${path}?account_id=${encodeURIComponent(accountId)}` : path;
  };
  const url = buildUrl(att.id);
  // Office files are converted to PDF by the server and shown like PDFs
  // (not files only this browser has).
  const asOffice = (!urlOf || !!officeUrlOf) && officePreview && officeKind(att.content_type, att.filename) !== null;
  const asPdf = asOffice || isPdfType(att.content_type);

  const goPrev = useCallback(() => setIndex((i) => Math.max(0, i - 1)), [setIndex]);
  const goNext = useCallback(
    () => setIndex((i) => Math.min(attachments.length - 1, i + 1)),
    [attachments.length, setIndex],
  );

  const [layer] = useState(() => Symbol("preview"));
  const contentRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    openPreviews.push(layer);
    return () => {
      openPreviews.splice(openPreviews.indexOf(layer), 1);
    };
  }, [layer]);

  useEffect(() => {
    const handleKey = (e: KeyboardEvent) => {
      if (openPreviews[openPreviews.length - 1] !== layer) return;
      if (e.key === "ArrowLeft") goPrev();
      else if (e.key === "ArrowRight") goNext();
      else if (SCROLL_KEYS.has(e.key) && !e.defaultPrevented && !e.ctrlKey && !e.metaKey && !e.altKey) {
        // Scrolls what the preview shows (a PDF's pages, a text, an attached
        // message), unless the focus is in it (the browser scrolls then), in
        // a field, or on a button Space presses.
        const active = document.activeElement;
        const scroller = scrollerIn(contentRef.current);
        if (!scroller || scroller.contains(active) || isTypingTarget(active)) return;
        if (e.key === " " && active?.closest("button, a[href], [role=button]")) return;
        e.preventDefault();
        scrollByKey(scroller, e.key, e.shiftKey);
      }
      // Escape is the dialog's (onOpenChange), the topmost one's only: here
      // too, a preview opened over another closed both (the browser renders
      // between the two listeners, so the other was the top one by then).
    };
    window.addEventListener("keydown", handleKey);
    return () => window.removeEventListener("keydown", handleKey);
  }, [goPrev, goNext, layer]);

  return (
    <Dialog
      onClose={onClose}
      size="full"
      initialFocus={false}
      overlayClassName="bg-black/70"
      bodyClassName="flex flex-col overflow-hidden p-0"
      testId="reading-pane-attachment-content-transition"
      header={
        <div className="flex items-center justify-between gap-2 border-b border-border px-4 py-3">
          <DialogTitle className="flex min-w-0 items-center gap-2 text-sm font-semibold">
            <Paperclip className="size-4 shrink-0 text-muted-foreground" aria-hidden />
            <span className="max-w-[400px] truncate">
              {att.filename ?? t("attachment")}
            </span>
            <span className="shrink-0 text-xs font-normal text-muted-foreground">
              ({formatFileSize(att.size)})
            </span>
            {attachments.length > 1 && (
              <span className="shrink-0 text-xs font-normal text-muted-foreground">
                — {t("position", { index: index + 1, total: attachments.length })}
              </span>
            )}
          </DialogTitle>
          <div className="flex shrink-0 items-center gap-1">
            {actions?.(att)}
            {attachments.length > 1 && (
              <>
                <button
                  type="button"
                  onClick={goPrev}
                  disabled={index === 0}
                  className="rounded-md p-1 text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-30"
                  title={tc("previous")}
                  aria-label={tc("previous")}
                >
                  <ChevronLeft className="size-4" />
                </button>
                <button
                  type="button"
                  onClick={goNext}
                  disabled={index === attachments.length - 1}
                  className="rounded-md p-1 text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-30"
                  title={tc("next")}
                  aria-label={tc("next")}
                >
                  <ChevronRight className="size-4" />
                </button>
              </>
            )}
            <a
              href={url}
              download={att.filename ?? undefined}
              className="rounded-md p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
              title={tc("download")}
              aria-label={tc("download")}
            >
              <Download className="size-4" />
            </a>
            <DialogClose
              className="rounded-md p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
              title={tc("close")}
              aria-label={tc("close")}
            >
              <X className="size-4" />
            </DialogClose>
          </div>
        </div>
      }
    >
      {/* The app's shortcuts (useKeyboardShortcuts) leave the keys alone while open. */}
      <div ref={contentRef} data-attachment-preview="" className="flex min-h-0 flex-1 flex-col">
        {/* Thumbnail strip */}
        {attachments.length > 1 && (
          <div className="flex shrink-0 gap-2 overflow-x-auto border-b border-border bg-muted/30 px-4 py-2">
            {attachments.map((thumb, i) => {
              const thumbUrl = buildUrl(thumb.id);
              const isActive = i === index;
              return (
                <button
                  key={`${thumb.id}-${i}`}
                  onClick={() => setIndex(i)}
                  className={cn(
                    "flex size-14 shrink-0 items-center justify-center overflow-hidden rounded-md border-2 transition-colors",
                    isActive
                      ? "border-primary bg-accent"
                      : "border-transparent bg-muted hover:border-muted-foreground/30",
                  )}
                  title={thumb.filename ?? t("attachmentNumber", { number: i + 1 })}
                >
                  {thumb.content_type.startsWith("image/") ? (
                    // eslint-disable-next-line @next/next/no-img-element -- blob URL thumbnail, not optimizable
                    <img
                      src={thumbUrl}
                      alt={thumb.filename ?? ""}
                      className="size-full object-cover"
                    />
                  ) : (
                    <ThumbnailIcon contentType={thumb.content_type} filename={thumb.filename} />
                  )}
                </button>
              );
            })}
          </div>
        )}

        {/* Preview content */}
        <div
          className={cn(
            "flex min-h-0 flex-1 items-center justify-center overflow-auto",
            asPdf || isMessageType(att.content_type) ? "p-0" : "p-4",
          )}
        >
          {att.content_type.startsWith("image/") ? (
            <ZoomableImage src={url} alt={att.filename ?? t("attachment")} />
          ) : asOffice ? (
            <Suspense fallback={<p className="text-sm text-muted-foreground">{t("converting")}</p>}>
              <PdfPreview
                key={`${url}#office`}
                url={officeUrlOf ? officeUrlOf(att) : buildUrl(att.id, "/preview.pdf")}
                loadingText={t("converting")}
                fallback={<DownloadFallback url={url} filename={att.filename} message={t("officeUnavailable")} />}
                tooLong={(pages) => <DownloadFallback url={url} filename={att.filename} message={t("pdfTooLong", { pages })} />}
              />
            </Suspense>
          ) : isPdfType(att.content_type) ? (
            <Suspense fallback={<p className="text-sm text-muted-foreground">{t("loading")}</p>}>
              <PdfPreview
                key={url}
                url={url}
                fallback={<DownloadFallback url={url} filename={att.filename} message={t("pdfUnavailable")} />}
                tooLong={(pages) => <DownloadFallback url={url} filename={att.filename} message={t("pdfTooLong", { pages })} />}
              />
            </Suspense>
          ) : isMessageType(att.content_type) ? (
            <Suspense fallback={<p className="text-sm text-muted-foreground">{t("loading")}</p>}>
              <MessagePreview
                key={url}
                url={url}
                fallback={<DownloadFallback url={url} filename={att.filename} message={t("previewFailed")} />}
              />
            </Suspense>
          ) : isCalendarType(att.content_type) ? (
            <IcsPreview url={url} filename={att.filename} />
          ) : isTextType(att.content_type) || isPgpType(att.content_type) ? (
            <TextPreview key={url} url={url} />
          ) : isVideoType(att.content_type) ? (
            <video src={url} controls className="max-h-full max-w-full rounded-md" />
          ) : isAudioType(att.content_type) ? (
            <audio src={url} controls className="w-full max-w-md" />
          ) : (
            <DownloadFallback url={url} filename={att.filename} message={t("previewUnavailable")} />
          )}
        </div>
      </div>
    </Dialog>
  );
}

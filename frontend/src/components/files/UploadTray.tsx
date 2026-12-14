"use client";

import { useEffect, useState } from "react";
import { AlertCircle, Check, ChevronDown, ChevronUp, RotateCw, X } from "lucide-react";
import { useUploadStore, type UploadEntry } from "@/stores/useUploadStore";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { fileSize } from "./parts";

function percent(e: UploadEntry): number {
  if (e.status === "done") return 100;
  return e.total > 0 ? Math.min(100, Math.round((e.loaded / e.total) * 100)) : 0;
}

function Row({ entry }: { entry: UploadEntry }) {
  const t = useTranslations("files.upload");
  const cancel = useUploadStore((s) => s.cancel);
  const retry = useUploadStore((s) => s.retry);
  const p = percent(entry);
  const name = entry.item.path;
  const status =
    entry.status === "uploading"
      ? t("progress", { percent: p, size: fileSize(entry.total) })
      : entry.status === "queued"
        ? t("waiting")
        : entry.status === "done"
          ? t("done")
          : entry.status === "cancelled"
            ? t("cancelled")
            : entry.status === "skipped"
              ? t("skipped")
              : (entry.error ?? t("failed"));
  return (
    <li className="px-3 py-2" data-testid="upload-row" data-status={entry.status}>
      <div className="flex items-center gap-2">
        {entry.status === "done" ? (
          <Check className="size-4 shrink-0 text-emerald-600" aria-hidden />
        ) : entry.status === "error" ? (
          <AlertCircle className="size-4 shrink-0 text-destructive" aria-hidden />
        ) : (
          <span className="size-4 shrink-0" aria-hidden />
        )}
        <span className="min-w-0 flex-1 truncate text-sm" title={name}>
          {name}
        </span>
        {(entry.status === "queued" || entry.status === "uploading") && (
          <button
            type="button"
            onClick={() => cancel(entry.id)}
            className="rounded p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
            aria-label={t("cancel", { name })}
            title={t("cancel", { name })}
          >
            <X className="size-3.5" />
          </button>
        )}
        {(entry.status === "error" || entry.status === "cancelled") && (
          <button
            type="button"
            onClick={() => retry(entry.id)}
            className="rounded p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
            aria-label={t("retry", { name })}
            title={t("retry", { name })}
          >
            <RotateCw className="size-3.5" />
          </button>
        )}
      </div>
      {(entry.status === "uploading" || entry.status === "queued") && (
        <div
          role="progressbar"
          aria-label={name}
          aria-valuemin={0}
          aria-valuemax={100}
          aria-valuenow={p}
          className="ml-6 mt-1 h-1.5 overflow-hidden rounded-full bg-muted"
        >
          <div className="h-full rounded-full bg-primary transition-[width]" style={{ width: `${p}%` }} />
        </div>
      )}
      <p className={cn("ml-6 mt-0.5 text-xs", entry.status === "error" ? "text-destructive" : "text-muted-foreground")}>{status}</p>
    </li>
  );
}

/** How long the tray stays once everything went up (and nothing failed). */
export const TRAY_CLOSE_MS = 6000;

/**
 * The uploads under way and just done, at the bottom right (above the tab
 * bar on phones): each with its progress, Cancel and Retry, and the error
 * in words (quota, too large, a name that cannot be used).
 */
export function UploadTray() {
  const t = useTranslations("files.upload");
  const tc = useTranslations("common");
  const entries = useUploadStore((s) => s.entries);
  const collapsed = useUploadStore((s) => s.collapsed);
  const setCollapsed = useUploadStore((s) => s.setCollapsed);
  const dismiss = useUploadStore((s) => s.dismiss);
  const [hovered, setHovered] = useState(false);
  const active = entries.filter((e) => e.status === "queued" || e.status === "uploading").length;
  const failed = entries.filter((e) => e.status === "error").length;
  // All up and nothing failed: the tray goes by itself after a while, not
  // while the pointer or focus is in it. Failures stay until closed.
  const settled = entries.length > 0 && active === 0 && failed === 0;
  useEffect(() => {
    if (!settled || hovered) return;
    const timer = setTimeout(dismiss, TRAY_CLOSE_MS);
    return () => clearTimeout(timer);
  }, [settled, hovered, entries, dismiss]);
  if (entries.length === 0) return null;
  const done = entries.filter((e) => e.status === "done").length;
  const heading = active > 0 ? t("uploading", { count: active }) : failed > 0 ? t("someFailed", { count: failed }) : t("allDone", { count: done });
  return (
    <section
      aria-label={t("tray")}
      data-testid="upload-tray"
      onMouseEnter={() => setHovered(true)}
      onMouseLeave={() => setHovered(false)}
      onFocus={() => setHovered(true)}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) setHovered(false);
      }}
      className="fixed bottom-[calc(env(safe-area-inset-bottom)+64px)] right-2 z-40 w-[min(22rem,calc(100vw-1rem))] overflow-hidden rounded-lg border border-border bg-background shadow-xl lg:bottom-4 lg:right-4"
    >
      <div className="flex items-center gap-1 border-b border-border bg-muted/50 px-3 py-2">
        <h2 className="min-w-0 flex-1 truncate text-sm font-semibold" aria-live="polite">
          {heading}
        </h2>
        <button
          type="button"
          onClick={() => setCollapsed(!collapsed)}
          className="rounded p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
          aria-expanded={!collapsed}
          aria-label={collapsed ? t("expand") : t("collapse")}
          title={collapsed ? t("expand") : t("collapse")}
        >
          {collapsed ? <ChevronUp className="size-4" /> : <ChevronDown className="size-4" />}
        </button>
        <button
          type="button"
          onClick={dismiss}
          className="rounded p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
          aria-label={active > 0 ? t("cancelAll") : tc("close")}
          title={active > 0 ? t("cancelAll") : tc("close")}
        >
          <X className="size-4" />
        </button>
      </div>
      {!collapsed && (
        <ul className="max-h-72 divide-y divide-border overflow-y-auto" data-testid="upload-list">
          {entries.map((e) => (
            <Row key={e.id} entry={e} />
          ))}
        </ul>
      )}
    </section>
  );
}

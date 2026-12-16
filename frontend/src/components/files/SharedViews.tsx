"use client";

import { useState } from "react";
import { toast } from "sonner";
import { ChevronRight, Copy, Download, Link2, Loader2, Lock, Trash2, Users, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import {
  linkUrl,
  sharedContentUrl,
  useRemoveShare,
  useRevokeLink,
  useSharedByMe,
  useSharedFolder,
  useSharedWithMe,
} from "@/hooks/useFileSharing";
import { errorMessage } from "@/lib/apiErrors";
import { copyText } from "@/lib/clipboard";
import { formatDate } from "@/lib/i18n/format";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { SharedEntry } from "@/types/files";
import { FileTypeIcon, fileDate, fileSize } from "./parts";

const ROW = "flex w-full items-center gap-2.5 px-3 py-2 text-left text-sm";

function Loading() {
  return (
    <div className="flex justify-center p-6">
      <Loader2 className="size-5 animate-spin text-muted-foreground" />
    </div>
  );
}

/** Follow a link that downloads (no copy in memory). */
function download(url: string, name: string) {
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  a.rel = "noopener";
  document.body.appendChild(a);
  a.click();
  a.remove();
}

function EntryRow({ entry, sub, onOpen }: { entry: SharedEntry; sub?: string; onOpen: () => void }) {
  const tc = useTranslations("common");
  return (
    <li>
      <button type="button" onClick={onOpen} className={cn(ROW, "hover:bg-accent")} data-testid="shared-row">
        <FileTypeIcon type={entry.file_type} />
        <span className="min-w-0 flex-1">
          <span className="block truncate">{entry.name}</span>
          <span className="block truncate text-xs text-muted-foreground">
            {sub ? `${sub} · ` : ""}
            {entry.kind === "file" ? `${fileSize(entry.size)} · ` : ""}
            {fileDate(entry.modified_at)}
          </span>
        </span>
        {entry.kind === "folder" ? (
          <ChevronRight className="size-4 text-muted-foreground" aria-hidden />
        ) : (
          <Download className="size-4 text-muted-foreground" aria-label={tc("download")} />
        )}
      </button>
    </li>
  );
}

/** One share opened: its folders browsed, its files downloaded. */
function SharedFolder({ share, onBack }: { share: string; onBack: () => void }) {
  const t = useTranslations("files.share");
  const [folder, setFolder] = useState<number | null>(null);
  const q = useSharedFolder(share, folder);
  const remove = useRemoveShare();
  if (q.isLoading) return <Loading />;
  if (q.isError || !q.data) return <p className="p-6 text-center text-sm text-muted-foreground">{errorMessage(q.error)}</p>;
  const d = q.data;
  return (
    <div className="flex min-h-0 flex-1 flex-col" data-testid="shared-folder">
      <nav aria-label={t("path")} className="flex flex-wrap items-center gap-0.5 border-b border-border px-3 py-2 text-sm">
        <button type="button" onClick={onBack} className="rounded px-1.5 py-0.5 hover:bg-accent">
          {t("sharedWithMe")}
        </button>
        {d.path.map((c, i) => (
          <span key={c.id} className="inline-flex items-center gap-0.5">
            <ChevronRight className="size-3.5 text-muted-foreground" aria-hidden />
            <button type="button" onClick={() => setFolder(i === 0 ? null : c.id)} className={cn("max-w-48 truncate rounded px-1.5 py-0.5 hover:bg-accent", i === d.path.length - 1 && "font-semibold")}>
              {c.name}
            </button>
          </span>
        ))}
        <span className="ml-auto text-xs text-muted-foreground">{t("from", { owner: d.owner })}</span>
        <Button
          variant="ghost"
          size="icon-sm"
          aria-label={t("removeFromList")}
          title={t("removeFromList")}
          onClick={() => remove.mutate(share, { onSuccess: onBack, onError: (e) => toast.error(errorMessage(e)) })}
        >
          <X className="size-4" />
        </Button>
      </nav>
      {d.item.kind === "file" ? (
        <ul className="divide-y divide-border">
          <EntryRow entry={d.item} onOpen={() => download(sharedContentUrl(share, d.item.id), d.item.name)} />
        </ul>
      ) : d.items.length === 0 ? (
        <p className="p-8 text-center text-sm text-muted-foreground">{t("emptyFolder")}</p>
      ) : (
        <ul className="min-h-0 flex-1 divide-y divide-border overflow-y-auto">
          {d.items.map((e) => (
            <EntryRow key={e.id} entry={e} onOpen={() => (e.kind === "folder" ? setFolder(e.id) : download(sharedContentUrl(share, e.id), e.name))} />
          ))}
        </ul>
      )}
    </div>
  );
}

/** *Shared with me*: what other users of this server shared, read-only. */
export function SharedWithMeView() {
  const t = useTranslations("files.share");
  const q = useSharedWithMe();
  const [open, setOpen] = useState<string | null>(null);
  if (open) return <SharedFolder share={open} onBack={() => setOpen(null)} />;
  if (q.isLoading) return <Loading />;
  const items = q.data?.items ?? [];
  if (items.length === 0) return <p className="p-8 text-center text-sm text-muted-foreground" data-testid="shared-empty">{t("noneWithMe")}</p>;
  return (
    <ul className="min-h-0 flex-1 divide-y divide-border overflow-y-auto" data-testid="shared-with-me">
      {items.map((s) => (
        <EntryRow
          key={s.id}
          entry={s.item}
          sub={t("from", { owner: s.owner })}
          onOpen={() => (s.item.kind === "folder" ? setOpen(s.id) : download(sharedContentUrl(s.id, s.item.id), s.item.name))}
        />
      ))}
    </ul>
  );
}

/** *Shared by me*: every link and share, with what they did, to revoke in one place. */
export function SharedByMeView({ onOpenItem }: { onOpenItem?: (id: number, name: string) => void }) {
  const t = useTranslations("files.share");
  const q = useSharedByMe();
  const revoke = useRevokeLink();
  const remove = useRemoveShare();
  if (q.isLoading) return <Loading />;
  const links = q.data?.links ?? [];
  const shares = q.data?.shares ?? [];
  if (links.length === 0 && shares.length === 0) return <p className="p-8 text-center text-sm text-muted-foreground" data-testid="shared-by-me-empty">{t("noneByMe")}</p>;
  const name = (item?: SharedEntry) => item?.name ?? t("gone");
  return (
    <div className="min-h-0 flex-1 overflow-y-auto" data-testid="shared-by-me">
      {links.length > 0 && (
        <section aria-label={t("publicLinks")}>
          <h3 className="px-3 pt-3 text-xs font-medium uppercase tracking-wide text-muted-foreground">{t("publicLinks")}</h3>
          <ul className="divide-y divide-border">
            {links.map((l) => (
              <li key={l.id} className={ROW}>
                {l.item ? <FileTypeIcon type={l.item.file_type} /> : <Link2 className="size-4 text-muted-foreground" aria-hidden />}
                <button type="button" className="min-w-0 flex-1 text-left" disabled={!l.item} onClick={() => l.item && onOpenItem?.(l.file_id, l.item.name)}>
                  <span className={cn("block truncate", !l.item && "italic text-muted-foreground")}>{name(l.item)}</span>
                  <span className="block truncate text-xs text-muted-foreground">
                    {l.has_password && <Lock className="mr-1 inline size-3" aria-label={t("hasPassword")} />}
                    {[
                      l.expired ? t("expired") : l.expires_at ? t("expiresOn", { date: formatDate(l.expires_at * 1000) }) : t("noExpiry"),
                      l.max_downloads ? t("downloadsOf", { count: l.downloads, max: l.max_downloads }) : t("downloads", { count: l.downloads }),
                      l.last_access_at ? t("lastOpened", { date: formatDate(l.last_access_at * 1000) }) : null,
                    ]
                      .filter(Boolean)
                      .join(" · ")}
                  </span>
                </button>
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-label={t("copyLink")}
                  title={t("copyLink")}
                  onClick={() => void copyText(linkUrl(l.token)).then((ok) => (ok ? toast.success(t("copied")) : toast.error(t("copyFailed"))))}
                >
                  <Copy className="size-4" />
                </Button>
                <Button variant="ghost" size="icon-sm" aria-label={t("revoke")} title={t("revoke")} onClick={() => revoke.mutate(l.id, { onSuccess: () => toast.success(t("revoked")) })}>
                  <Trash2 className="size-4" />
                </Button>
              </li>
            ))}
          </ul>
        </section>
      )}
      {shares.length > 0 && (
        <section aria-label={t("people")}>
          <h3 className="px-3 pt-3 text-xs font-medium uppercase tracking-wide text-muted-foreground">{t("people")}</h3>
          <ul className="divide-y divide-border">
            {shares.map((s) => (
              <li key={s.id} className={ROW}>
                <Users className="size-4 text-muted-foreground" aria-hidden />
                <span className="min-w-0 flex-1">
                  <span className={cn("block truncate", !s.item && "italic text-muted-foreground")}>{name(s.item)}</span>
                  <span className="block truncate text-xs text-muted-foreground">
                    {[t("with", { login: s.login }), s.last_access_at ? t("lastOpened", { date: formatDate(s.last_access_at * 1000) }) : null].filter(Boolean).join(" · ")}
                  </span>
                </span>
                <Button variant="ghost" size="icon-sm" aria-label={t("stopSharing", { login: s.login })} title={t("stopSharing", { login: s.login })} onClick={() => remove.mutate(s.id)}>
                  <X className="size-4" />
                </Button>
              </li>
            ))}
          </ul>
        </section>
      )}
    </div>
  );
}

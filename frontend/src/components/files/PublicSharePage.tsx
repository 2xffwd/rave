"use client";

import { useState, useSyncExternalStore, type FormEvent } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { ChevronRight, Download, Loader2, Lock } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { ApiRequestError, errorMessage } from "@/lib/apiErrors";
import { formatDate } from "@/lib/i18n/format";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { PublicLinkResponse, SharedEntry } from "@/types/files";
import { FileTypeIcon, fileSize } from "./parts";

const BASE = process.env.NEXT_PUBLIC_BASE_PATH || "";

/** The token of `/s/<token>` (with or without BASE_PATH), or null. */
export function tokenFromPath(pathname: string): string | null {
  const m = /\/s\/([A-Za-z0-9_-]{43})\/?$/.exec(pathname);
  return m ? m[1] : null;
}

/** The public API of a link: `/api/public/files/<token>[/<rest>]`. */
export function publicApi(token: string, rest = "", query: Record<string, number | null | undefined> = {}): string {
  const q = Object.entries(query)
    .filter(([, v]) => v !== null && v !== undefined)
    .map(([k, v]) => `${k}=${v}`)
    .join("&");
  return `${BASE}/api/public/files/${token}${rest ? `/${rest}` : ""}${q ? `?${q}` : ""}`;
}

async function failure(res: Response): Promise<ApiRequestError> {
  const body = (await res.json().catch(() => ({}))) as { error?: { code?: string; message?: string } };
  return new ApiRequestError(body.error ?? {}, res.status);
}

const noSubscribe = () => () => {};

/** Only these are shown on the page (the server checks their bytes too). */
const PREVIEWABLE = new Set(["image/png", "image/jpeg", "image/gif", "image/webp"]);

function Row({ entry, token, onFolder }: { entry: SharedEntry; token: string; onFolder: (id: number) => void }) {
  const tc = useTranslations("common");
  const inner = (
    <>
      <FileTypeIcon type={entry.file_type} />
      <span className="min-w-0 flex-1 truncate">{entry.name}</span>
      {entry.kind === "file" && <span className="text-xs text-muted-foreground">{fileSize(entry.size)}</span>}
      {entry.kind === "folder" ? <ChevronRight className="size-4 text-muted-foreground" aria-hidden /> : <Download className="size-4 text-muted-foreground" aria-label={tc("download")} />}
    </>
  );
  const cls = "flex w-full items-center gap-2.5 px-3 py-2 text-left text-sm hover:bg-accent";
  return (
    <li>
      {entry.kind === "folder" ? (
        <button type="button" className={cls} onClick={() => onFolder(entry.id)}>
          {inner}
        </button>
      ) : (
        <a className={cls} href={publicApi(token, "content", { file: entry.id })} download={entry.name} rel="noopener noreferrer">
          {inner}
        </a>
      )}
    </li>
  );
}

/**
 * The page of a public link (`/s/<token>`): no session. A password first
 * when the link has one; then the file (a picture shown, anything else
 * offered as a download) or the folder's contents, browsable.
 */
export function PublicSharePage() {
  const t = useTranslations("files.public");
  // The address is only known in the browser (the page is exported once for every link).
  const token = useSyncExternalStore(
    noSubscribe,
    () => tokenFromPath(window.location.pathname),
    () => undefined,
  );
  const [folder, setFolder] = useState<number | null>(null);
  const qc = useQueryClient();
  const q = useQuery({
    queryKey: ["public-link", token, folder],
    enabled: !!token,
    retry: false,
    queryFn: async ({ signal }) => {
      const res = await fetch(publicApi(token!, "", { folder }), { credentials: "same-origin", cache: "no-store", signal });
      if (!res.ok) throw await failure(res);
      return (await res.json()) as PublicLinkResponse;
    },
  });
  const data = q.data ?? null;
  const error = q.error ? (q.error instanceof ApiRequestError && q.error.code === "LINK_NOT_FOUND" ? t("notAvailable") : errorMessage(q.error)) : null;
  const [password, setPassword] = useState("");
  const [unlockError, setUnlockError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const unlock = async (e: FormEvent) => {
    e.preventDefault();
    if (!token) return;
    setBusy(true);
    setUnlockError(null);
    try {
      const res = await fetch(publicApi(token, "unlock"), {
        method: "POST",
        headers: { "Content-Type": "application/json", "X-Requested-With": "XMLHttpRequest" },
        credentials: "same-origin",
        body: JSON.stringify({ password }),
      });
      if (!res.ok) throw await failure(res);
      setPassword("");
      await qc.invalidateQueries({ queryKey: ["public-link", token] });
    } catch (err) {
      setUnlockError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  let body;
  if (token === null || error) {
    body = (
      <p className="text-center text-sm text-muted-foreground" data-testid="public-not-available">
        {error ?? t("notAvailable")}
      </p>
    );
  } else if (!data) {
    body = (
      <div className="flex justify-center p-6">
        <Loader2 className="size-5 animate-spin text-muted-foreground" />
      </div>
    );
  } else if (data.password_required) {
    body = (
      <form onSubmit={unlock} className="space-y-3" data-testid="public-password">
        <p className="flex items-center gap-2 text-sm">
          <Lock className="size-4 text-muted-foreground" aria-hidden />
          {t("needsPassword")}
        </p>
        <Input type="password" autoComplete="off" autoFocus value={password} onChange={(e) => setPassword(e.target.value)} aria-label={t("password")} placeholder={t("password")} />
        {(unlockError || data.locked) && (
          <p role="alert" className="text-sm text-destructive">
            {unlockError ?? t("locked")}
          </p>
        )}
        <Button type="submit" disabled={busy || !password}>
          {busy && <Loader2 className="size-4 animate-spin" />}
          {t("open")}
        </Button>
      </form>
    );
  } else if (data.item && token) {
    const item = data.item;
    const preview = item.kind === "file" && !data.limited && PREVIEWABLE.has(item.mime);
    body = (
      <div className="space-y-4" data-testid="public-item">
        <div className="flex items-center gap-2">
          <FileTypeIcon type={item.file_type} className="size-6" />
          <div className="min-w-0 flex-1">
            <h1 className="truncate text-lg font-semibold">{item.name}</h1>
            <p className="text-xs text-muted-foreground">
              {[data.owner ? t("sharedBy", { owner: data.owner }) : null, data.expires_at ? t("expiresOn", { date: formatDate(data.expires_at * 1000) }) : null]
                .filter(Boolean)
                .join(" · ")}
            </p>
          </div>
        </div>
        {item.kind === "file" ? (
          <>
            {preview && (
              // eslint-disable-next-line @next/next/no-img-element -- a sandboxed picture of the server's, no optimisation wanted
              <img src={publicApi(token, "preview")} alt={item.name} className="mx-auto max-h-[60vh] max-w-full rounded-md border border-border object-contain" />
            )}
            <Button asChild>
              <a href={publicApi(token, "content")} download={item.name} rel="noopener noreferrer" data-testid="public-download">
                <Download className="size-4" />
                {t("download", { size: fileSize(item.size) })}
              </a>
            </Button>
          </>
        ) : (
          <>
            {(data.path?.length ?? 0) > 1 && (
              <nav aria-label={t("path")} className="flex flex-wrap items-center gap-0.5 text-sm">
                {data.path!.map((c, i) => (
                  <span key={c.id} className="inline-flex items-center gap-0.5">
                    {i > 0 && <ChevronRight className="size-3.5 text-muted-foreground" aria-hidden />}
                    <button type="button" onClick={() => setFolder(i === 0 ? null : c.id)} className={cn("max-w-48 truncate rounded px-1.5 py-0.5 hover:bg-accent", i === data.path!.length - 1 && "font-semibold")}>
                      {c.name}
                    </button>
                  </span>
                ))}
              </nav>
            )}
            {(data.items?.length ?? 0) === 0 ? (
              <p className="text-sm text-muted-foreground">{t("emptyFolder")}</p>
            ) : (
              <ul className="divide-y divide-border rounded-md border border-border" data-testid="public-items">
                {data.items!.map((e) => (
                  <Row key={e.id} entry={e} token={token} onFolder={setFolder} />
                ))}
              </ul>
            )}
          </>
        )}
      </div>
    );
  }

  return (
    <main className="mx-auto flex min-h-dvh w-full max-w-2xl flex-col justify-center gap-6 p-6">
      <div className="rounded-lg border border-border bg-card p-6 shadow-sm">{body}</div>
      <p className="text-center text-xs text-muted-foreground">{t("footer")}</p>
    </main>
  );
}

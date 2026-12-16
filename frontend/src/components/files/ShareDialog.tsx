"use client";

import { useState, type FormEvent } from "react";
import { toast } from "sonner";
import { Copy, Link2, Loader2, Lock, Trash2, UserPlus, X } from "lucide-react";
import { Dialog } from "@/components/ui/Dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useCreateLink, useItemSharing, useRemoveShare, useRevokeLink, useShareWith, linkUrl } from "@/hooks/useFileSharing";
import { errorMessage } from "@/lib/apiErrors";
import { copyText } from "@/lib/clipboard";
import { formatDate } from "@/lib/i18n/format";
import { useTranslations } from "@/lib/i18n";
import type { LinkEntry, SharingSettings } from "@/types/files";

/** The expiries offered (days; null: never), within the server's cap. */
/** A link password's shortest length (backend `files::sharing::MIN_PASSWORD`). */
export const MIN_LINK_PASSWORD = 8;

export function expiryChoices(settings: Pick<SharingSettings, "max_days">): (number | null)[] {
  const all: (number | null)[] = [1, 7, 30, 90, 365, null];
  return all.filter((d) => (settings.max_days > 0 ? d !== null && d <= settings.max_days : true));
}

/** What a link's row says about it: expiry, password, downloads. */
function LinkFacts({ link }: { link: LinkEntry }) {
  const t = useTranslations("files.share");
  const parts = [
    link.expired ? t("expired") : link.expires_at ? t("expiresOn", { date: formatDate(link.expires_at * 1000) }) : t("noExpiry"),
    link.max_downloads ? t("downloadsOf", { count: link.downloads, max: link.max_downloads }) : t("downloads", { count: link.downloads }),
  ];
  return (
    <span className="block truncate text-xs text-muted-foreground">
      {link.has_password && <Lock className="mr-1 inline size-3" aria-label={t("hasPassword")} />}
      {parts.join(" · ")}
    </span>
  );
}

function LinkRow({ link }: { link: LinkEntry }) {
  const t = useTranslations("files.share");
  const revoke = useRevokeLink();
  const url = linkUrl(link.token);
  return (
    <li className="flex items-center gap-2 py-2" data-testid="share-link-row">
      <Link2 className="size-4 shrink-0 text-muted-foreground" aria-hidden />
      <span className="min-w-0 flex-1">
        <span className="block truncate font-mono text-xs">{url}</span>
        <LinkFacts link={link} />
      </span>
      <Button
        variant="ghost"
        size="icon-sm"
        aria-label={t("copyLink")}
        title={t("copyLink")}
        onClick={() => void copyText(url).then((ok) => (ok ? toast.success(t("copied")) : toast.error(t("copyFailed"))))}
      >
        <Copy className="size-4" />
      </Button>
      <Button
        variant="ghost"
        size="icon-sm"
        aria-label={t("revoke")}
        title={t("revoke")}
        disabled={revoke.isPending}
        onClick={() => revoke.mutate(link.id, { onSuccess: () => toast.success(t("revoked")), onError: (e) => toast.error(errorMessage(e)) })}
      >
        <Trash2 className="size-4" />
      </Button>
    </li>
  );
}

/** Making a public link: expiry, an optional password and download limit. */
function NewLinkForm({ id, settings }: { id: number; settings: SharingSettings }) {
  const t = useTranslations("files.share");
  const create = useCreateLink();
  const choices = expiryChoices(settings);
  const [days, setDays] = useState<string>(String(choices.includes(settings.default_days) ? settings.default_days : (choices[0] ?? "never")));
  const [password, setPassword] = useState("");
  const [max, setMax] = useState("");

  const submit = (e: FormEvent) => {
    e.preventDefault();
    const maxDownloads = max.trim() === "" ? null : Number(max);
    create.mutate(
      { id, options: { expires_days: days === "never" ? null : Number(days), password: password || undefined, max_downloads: maxDownloads } },
      {
        onSuccess: (link) => {
          setPassword("");
          setMax("");
          void copyText(linkUrl(link.token)).then((ok) => toast.success(ok ? t("createdCopied") : t("created")));
        },
        onError: (err) => toast.error(errorMessage(err)),
      },
    );
  };

  return (
    <form onSubmit={submit} className="grid gap-2 sm:grid-cols-3" data-testid="share-new-link">
      <label className="grid gap-1 text-xs text-muted-foreground">
        {t("expires")}
        <select value={days} onChange={(e) => setDays(e.target.value)} className="h-9 rounded-md border border-border bg-background px-2 text-sm text-foreground" data-testid="share-expiry">
          {choices.map((d) => (
            <option key={d ?? "never"} value={d ?? "never"}>
              {d === null ? t("never") : t("days", { count: d })}
            </option>
          ))}
        </select>
      </label>
      <label className="grid gap-1 text-xs text-muted-foreground">
        {t("password")}
        <Input type="password" autoComplete="new-password" value={password} onChange={(e) => setPassword(e.target.value)} placeholder={t("optional")} data-testid="share-password" />
      </label>
      <label className="grid gap-1 text-xs text-muted-foreground">
        {t("maxDownloads")}
        <Input type="number" min={1} max={10000} inputMode="numeric" value={max} onChange={(e) => setMax(e.target.value)} placeholder={t("unlimited")} />
      </label>
      <div className="sm:col-span-3">
        <Button type="submit" disabled={create.isPending || (password !== "" && password.length < MIN_LINK_PASSWORD)} data-testid="share-create-link">
          {create.isPending ? <Loader2 className="size-4 animate-spin" /> : <Link2 className="size-4" />}
          {t("createLink")}
        </Button>
        {password !== "" && password.length < MIN_LINK_PASSWORD && <span className="ml-2 text-xs text-muted-foreground">{t("passwordTooShort")}</span>}
      </div>
    </form>
  );
}

/**
 * *Share…* of a file or folder of My files: its public links (made,
 * copied, revoked here) and the users of this server it is shared with
 * (read-only).
 */
export function ShareDialog({ item, onClose }: { item: { id: number; name: string }; onClose: () => void }) {
  const t = useTranslations("files.share");
  const tc = useTranslations("common");
  const q = useItemSharing(item.id);
  const shareWith = useShareWith();
  const remove = useRemoveShare();
  const [login, setLogin] = useState("");
  const settings = q.data?.settings;

  const addUser = (e: FormEvent) => {
    e.preventDefault();
    const l = login.trim();
    if (!l) return;
    shareWith.mutate(
      { id: item.id, login: l },
      {
        onSuccess: () => {
          setLogin("");
          toast.success(t("sharedWith", { login: l }));
        },
        onError: (err) => toast.error(errorMessage(err)),
      },
    );
  };

  return (
    <Dialog title={t("title", { name: item.name })} onClose={onClose} size="lg" testId="share-dialog" footer={<Button variant="outline" onClick={onClose}>{tc("close")}</Button>}>
      {q.isLoading || !settings ? (
        <div className="flex justify-center p-6">
          <Loader2 className="size-5 animate-spin text-muted-foreground" />
        </div>
      ) : (
        <div className="space-y-6">
          {settings.sharing && (
            <section aria-labelledby="share-users">
              <h3 id="share-users" className="text-sm font-semibold">{t("people")}</h3>
              <p className="mb-2 text-xs text-muted-foreground">{t("peopleHint")}</p>
              <form onSubmit={addUser} className="flex gap-2">
                <Input
                  type="email"
                  value={login}
                  onChange={(e) => setLogin(e.target.value)}
                  placeholder={t("loginPlaceholder")}
                  aria-label={t("login")}
                  data-testid="share-login"
                />
                <Button type="submit" disabled={!login.trim() || shareWith.isPending} data-testid="share-add-user">
                  <UserPlus className="size-4" />
                  {t("share")}
                </Button>
              </form>
              {(q.data?.shares.length ?? 0) > 0 && (
                <ul className="mt-2 divide-y divide-border">
                  {q.data!.shares.map((s) => (
                    <li key={s.id} className="flex items-center gap-2 py-2 text-sm" data-testid="share-user-row">
                      <span className="min-w-0 flex-1 truncate">{s.login}</span>
                      <span className="text-xs text-muted-foreground">{t("readOnly")}</span>
                      <Button variant="ghost" size="icon-sm" aria-label={t("stopSharing", { login: s.login })} title={t("stopSharing", { login: s.login })} onClick={() => remove.mutate(s.id)}>
                        <X className="size-4" />
                      </Button>
                    </li>
                  ))}
                </ul>
              )}
            </section>
          )}
          {settings.public_links && (
            <section aria-labelledby="share-links">
              <h3 id="share-links" className="text-sm font-semibold">{t("publicLinks")}</h3>
              <p className="mb-2 text-xs text-muted-foreground">{t("publicLinksHint")}</p>
              <NewLinkForm id={item.id} settings={settings} />
              {(q.data?.links.length ?? 0) > 0 && (
                <ul className="mt-3 divide-y divide-border">
                  {q.data!.links.map((l) => (
                    <LinkRow key={l.id} link={l} />
                  ))}
                </ul>
              )}
            </section>
          )}
          {!settings.public_links && (
            <p className="text-sm text-muted-foreground" data-testid="share-links-off">
              {settings.sharing ? t("linksOff") : t("off")}
            </p>
          )}
        </div>
      )}
    </Dialog>
  );
}

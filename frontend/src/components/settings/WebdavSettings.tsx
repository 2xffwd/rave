"use client";

import { useState, type FormEvent } from "react";
import { Check, Copy, HardDrive, Plus } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  useAppTokens,
  useCreateWebdavPassword,
  useRevokeAppToken,
  isWebdavToken,
  type AppToken,
  type CreatedAppToken,
} from "@/hooks/useAppTokens";
import { useServerCapability } from "@/hooks/usePgp";
import { useAuthStore } from "@/stores/useAuthStore";
import { useTranslations } from "@/lib/i18n";
import { formatAgo, formatDateTime } from "./format";
import { SettingsLoading, SettingsSection } from "./SettingsUi";
import { copyText } from "@/lib/clipboard";
import { confirmDialog } from "@/components/shared/ConfirmDialog";

/** The WebDAV address of My files on this server. */
export function webdavUrl(): string {
  const origin = typeof window === "undefined" ? "" : window.location.origin;
  return `${origin}${process.env.NEXT_PUBLIC_BASE_PATH || ""}/dav/files/`;
}

/** The same address with the scheme a Linux file manager wants (GNOME: davs, KDE: webdavs). */
export function webdavUrlFor(scheme: "davs" | "webdavs"): string {
  return webdavUrl().replace(/^https:/, `${scheme}:`).replace(/^http:/, scheme === "davs" ? "dav:" : "webdav:");
}

/** A Linux desktop, where GNOME Files and Dolphin want their own scheme. */
function isLinuxDesktop(): boolean {
  if (typeof navigator === "undefined") return false;
  const ua = navigator.userAgent;
  return /Linux|X11|CrOS/.test(ua) && !/Android/.test(ua);
}

/** A value with a copy button. */
function CopyField({ label, value, testId }: { label: string; value: string; testId?: string }) {
  const tc = useTranslations("common");
  const [copied, setCopied] = useState(false);
  return (
    <div className="space-y-1">
      <div className="text-xs text-muted-foreground">{label}</div>
      <div className="flex items-center gap-2">
        <code data-testid={testId} className="min-w-0 flex-1 select-all break-all rounded-md border border-border bg-muted px-3 py-2 font-mono text-sm">
          {value}
        </code>
        <Button
          variant="outline"
          size="sm"
          aria-label={`${tc("copy")}: ${label}`}
          onClick={async () => {
            if (await copyText(value)) setCopied(true);
          }}
        >
          {copied ? <Check className="size-3.5" /> : <Copy className="size-3.5" />}
          {copied ? tc("copied") : tc("copy")}
        </Button>
      </div>
    </div>
  );
}

/**
 * Settings → Security → Files on your computer: the WebDAV address and one
 * app password per device (Finder, Explorer, a Linux file manager, rclone,
 * a phone's file app). A password is shown once; the server keeps a hash.
 * The account password never works there, so two-step verification holds.
 */
export function WebdavSettings() {
  const available = useServerCapability("files_webdav", false);
  const all = useAppTokens(available);
  const tokens = all.data?.filter((t) => isWebdavToken(t.scope));
  const create = useCreateWebdavPassword();
  const revoke = useRevokeAppToken();
  const login = useAuthStore((s) => s.accounts.find((a) => a.id === s.activeAccountId)?.email ?? "");
  const t = useTranslations("settings.webdav");
  const tc = useTranslations("common");
  const [adding, setAdding] = useState(false);
  const [name, setName] = useState("");
  const [created, setCreated] = useState<CreatedAppToken | null>(null);

  if (!available) return null;

  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return;
    create.mutate(name.trim(), {
      onSuccess: (token) => {
        setCreated(token);
        setAdding(false);
        setName("");
      },
      onError: (err) => toast.error(t("createFailed", { error: err.message })),
    });
  };

  const remove = async (token: AppToken) => {
    if (!(await confirmDialog({ message: t("confirmRevoke", { name: token.name }), confirmLabel: t("revoke"), destructive: true }))) return;
    revoke.mutate(token.id, {
      onSuccess: () => toast.success(t("revoked")),
      onError: (err) => toast.error(t("revokeFailed", { error: err.message })),
    });
  };

  return (
    <SettingsSection
      id="setting-files-webdav"
      title={t("title")}
      description={t("description")}
      actions={
        !adding && (
          <Button variant="outline" size="sm" onClick={() => setAdding(true)}>
            <Plus className="size-4" />
            {t("create")}
          </Button>
        )
      }
    >
      <div className="space-y-3 p-4">
        <CopyField label={t("address")} value={webdavUrl()} testId="webdav-url" />
        {isLinuxDesktop() && (
          <>
            <CopyField label={t("addressGnome")} value={webdavUrlFor("davs")} testId="webdav-url-gnome" />
            <CopyField label={t("addressKde")} value={webdavUrlFor("webdavs")} testId="webdav-url-kde" />
          </>
        )}
        <CopyField label={t("userName")} value={created?.login || login} />
        <p className="text-xs text-muted-foreground">{t("howTo")}</p>
      </div>
      {created && (
        <div className="space-y-3 p-4" data-testid="new-webdav-password">
          <CopyField label={t("passwordFor", { name: created.name })} value={created.token} testId="webdav-password" />
          <p role="note" className="rounded-md bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-400">
            {t("shownOnce")}
          </p>
          <div className="flex justify-end">
            <Button size="sm" onClick={() => setCreated(null)}>
              {tc("done")}
            </Button>
          </div>
        </div>
      )}
      {adding && (
        <form onSubmit={submit} className="flex flex-col gap-2 p-4 sm:flex-row sm:items-center">
          <Input
            autoFocus
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder={t("namePlaceholder")}
            aria-label={t("name")}
            maxLength={64}
            className="sm:flex-1"
          />
          <div className="flex gap-2">
            <Button type="submit" size="sm" disabled={!name.trim() || create.isPending}>
              {tc("create")}
            </Button>
            <Button type="button" variant="outline" size="sm" onClick={() => setAdding(false)}>
              {tc("cancel")}
            </Button>
          </div>
        </form>
      )}
      {all.isLoading && (
        <div className="p-4">
          <SettingsLoading label={t("loading")} />
        </div>
      )}
      {all.isError && <p className="p-4 text-sm text-destructive">{t("loadFailed")}</p>}
      {tokens?.length === 0 && !created && !adding && <p className="p-4 text-sm text-muted-foreground">{t("none")}</p>}
      {tokens?.map((token) => (
        <div key={token.id} className="flex items-center gap-3 p-4" data-testid="webdav-row">
          <div className="rounded-md bg-muted p-1.5 text-muted-foreground">
            <HardDrive className="size-4" />
          </div>
          <div className="min-w-0 flex-1">
            <div className="truncate text-sm font-medium">{token.name}</div>
            <p className="mt-0.5 text-xs text-muted-foreground">
              {t("created", { time: formatDateTime(token.created_at) })}
              {" · "}
              {token.last_used_at ? t("lastUsed", { ago: formatAgo(token.last_used_at).toLocaleLowerCase() }) : t("neverUsed")}
            </p>
            {token.expired && (
              <p className="mt-1 text-xs text-destructive" data-testid="webdav-expired">
                {t("expired")}
              </p>
            )}
          </div>
          <Button
            variant="outline"
            size="sm"
            onClick={() => void remove(token)}
            disabled={revoke.isPending && revoke.variables === token.id}
            aria-label={t("revokeNamed", { name: token.name })}
          >
            {t("revoke")}
          </Button>
        </div>
      ))}
    </SettingsSection>
  );
}

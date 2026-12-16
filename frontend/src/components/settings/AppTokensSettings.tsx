"use client";

import { isNativeApp } from "@/lib/nativeBridge";
import { useState, type FormEvent } from "react";
import { Check, Copy, KeyRound, Plus } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import {
  useAppTokens,
  useCreateAppToken,
  useRevokeAppToken,
  isMcpToken,
  isWebdavToken,
  type AppToken,
  type CreatedAppToken,
} from "@/hooks/useAppTokens";
import { useTranslations } from "@/lib/i18n";
import { formatAgo, formatDateTime } from "./format";
import { SettingsLoading, SettingsSection } from "./SettingsUi";
import { copyText } from "@/lib/clipboard";
import { confirmDialog } from "@/components/shared/ConfirmDialog";

/**
 * Settings → Security → App tokens: tokens for programs of the user's own
 * that read only the unread count (the Linux badge script), so they need no
 * mail password. A new token is shown once; the server keeps only its hash.
 */
export function AppTokensSettings() {
  const all = useAppTokens();
  // AI agents' tokens are listed under Settings → AI agents, WebDAV app
  // passwords under Files on your computer.
  const tokens = { ...all, data: all.data?.filter((t) => !isMcpToken(t.scope) && !isWebdavToken(t.scope)) };
  const create = useCreateAppToken();
  const revoke = useRevokeAppToken();
  const t = useTranslations("settings.appTokens");
  const tc = useTranslations("common");
  const [adding, setAdding] = useState(false);
  const [name, setName] = useState("");
  const [created, setCreated] = useState<CreatedAppToken | null>(null);
  const [copied, setCopied] = useState(false);

  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return;
    create.mutate(name.trim(), {
      onSuccess: (token) => {
        setCreated(token);
        setCopied(false);
        setAdding(false);
        setName("");
      },
      onError: (err) => toast.error(t("createFailed", { error: err.message })),
    });
  };

  const copy = async () => {
    if (!created) return;
    // On failure the token stays selectable to copy by hand.
    if (await copyText(created.token)) setCopied(true);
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
      id="setting-app-tokens"
      title={t("title")}
      // The badge script is for Linux desktops; in the Android app it does not apply.
      description={isNativeApp() ? t("descriptionApp") : t("description")}
      actions={
        !adding && (
          <Button variant="outline" size="sm" onClick={() => setAdding(true)}>
            <Plus className="size-4" />
            {t("create")}
          </Button>
        )
      }
    >
      {created && (
        <div className="space-y-3 p-4" data-testid="new-app-token">
          <p className="text-sm">{t("createdFor", { name: created.name })}</p>
          <div className="flex items-center gap-2">
            <code className="min-w-0 flex-1 select-all break-all rounded-md border border-border bg-muted px-3 py-2 font-mono text-sm">
              {created.token}
            </code>
            <Button variant="outline" size="sm" onClick={copy} aria-label={tc("copy")}>
              {copied ? <Check className="size-3.5" /> : <Copy className="size-3.5" />}
              {copied ? tc("copied") : tc("copy")}
            </Button>
          </div>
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
      {tokens.isLoading && (
        <div className="p-4">
          <SettingsLoading label={t("loading")} />
        </div>
      )}
      {tokens.isError && <p className="p-4 text-sm text-destructive">{t("loadFailed")}</p>}
      {tokens.data?.length === 0 && !created && !adding && (
        <p className="p-4 text-sm text-muted-foreground">{t("none")}</p>
      )}
      {tokens.data?.map((token) => (
        <div key={token.id} className="flex items-center gap-3 p-4" data-testid="app-token-row">
          <div className="rounded-md bg-muted p-1.5 text-muted-foreground">
            <KeyRound className="size-4" />
          </div>
          <div className="min-w-0 flex-1">
            <div className="truncate text-sm font-medium">{token.name}</div>
            <p className="mt-0.5 text-xs text-muted-foreground">
              {t("created", { time: formatDateTime(token.created_at) })}
              {" · "}
              {token.last_used_at
                ? t("lastUsed", { ago: formatAgo(token.last_used_at).toLocaleLowerCase() })
                : t("neverUsed")}
            </p>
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

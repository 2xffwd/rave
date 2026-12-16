"use client";

import { useState, type FormEvent } from "react";
import { create } from "zustand";
import { Images, Loader2, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { AlertDialog } from "@/components/ui/AlertDialog";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/Dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { useConnectImmich, useDisconnectImmich } from "@/hooks/useImmich";
import { errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { useUiStore } from "@/stores/useUiStore";
import type { ImmichAccountView, ImmichProblem } from "@/types/files";
import { formatDate } from "../format";
import { CardShell, ServiceChip } from "./CardShell";

/** The permissions Rave asks the key for, as Immich names them. */
export const IMMICH_PERMISSIONS = ["asset.read", "asset.view", "asset.download", "album.read"] as const;

/** The connect dialog (also opened again from the card, to change the key). */
export const useImmichDialog = create<{ open: boolean; openNew: () => void; close: () => void }>((set) => ({
  open: false,
  openNew: () => set({ open: true }),
  close: () => set({ open: false }),
}));

/** Connect an Immich server: its address and an API key made in Immich. */
export function ImmichDialog({ allowsPrivate }: { allowsPrivate: boolean }) {
  const { open, close } = useImmichDialog();
  if (!open) return null;
  return <ImmichForm onClose={close} allowsPrivate={allowsPrivate} />;
}

function ImmichForm({ onClose, allowsPrivate }: { onClose: () => void; allowsPrivate: boolean }) {
  const t = useTranslations("settings.immich");
  const tc = useTranslations("common");
  const connect = useConnectImmich();
  const [url, setUrl] = useState("");
  const [key, setKey] = useState("");
  const [error, setError] = useState<string | null>(null);

  const submit = (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    if (!url.trim() || !key.trim()) return;
    connect.mutate(
      { url: url.trim(), api_key: key.trim() },
      {
        onSuccess: () => {
          toast.success(t("connected"));
          onClose();
        },
        onError: (err) => setError(errorMessage(err)),
      },
    );
  };

  return (
    <Dialog
      title={t("dialogTitle")}
      description={t("dialogDescription")}
      onClose={onClose}
      testId="immich-dialog"
      footer={
        <>
          <Button type="button" variant="outline" onClick={onClose}>
            {tc("cancel")}
          </Button>
          <Button type="submit" form="immich-form" disabled={connect.isPending || !url.trim() || !key.trim()}>
            {connect.isPending && <Loader2 className="size-4 animate-spin" />}
            {connect.isPending ? t("connecting") : t("connect")}
          </Button>
        </>
      }
    >
      {error && (
        <div role="alert" className="mb-4 rounded-md bg-destructive/10 px-4 py-3 text-sm text-destructive">
          {error}
        </div>
      )}
      <form id="immich-form" onSubmit={submit} className="space-y-4">
        <div className="space-y-1.5">
          <Label htmlFor="immich-url">{t("server")}</Label>
          <Input
            id="immich-url"
            type="url"
            inputMode="url"
            autoComplete="off"
            spellCheck={false}
            placeholder="https://photos.example.com"
            value={url}
            onChange={(e) => setUrl(e.target.value)}
            required
          />
          <p className="text-xs text-muted-foreground">{allowsPrivate ? t("serverHintPrivate") : t("serverHint")}</p>
        </div>
        <div className="space-y-1.5">
          <Label htmlFor="immich-key">{t("apiKey")}</Label>
          <Input id="immich-key" type="password" autoComplete="off" spellCheck={false} value={key} onChange={(e) => setKey(e.target.value)} required />
          <p className="text-xs text-muted-foreground">{t("apiKeyHint")}</p>
          <ul className="flex flex-wrap gap-1.5" aria-label={t("permissions")}>
            {IMMICH_PERMISSIONS.map((p) => (
              <li key={p}>
                <code className="rounded bg-muted px-1.5 py-0.5 text-xs">{p}</code>
              </li>
            ))}
          </ul>
          <p className="text-xs text-muted-foreground">{t("permissionsHint")}</p>
        </div>
      </form>
    </Dialog>
  );
}

/** The connected Immich server's card in Settings → Accounts → Connected accounts. */
/** What the card says about a saved connection that does not work. */
const PROBLEM_TEXT = {
  key_rejected: "problemKeyRejected",
  address_refused: "problemAddressRefused",
  unreadable: "problemUnreadable",
  unreachable: "problemUnreachable",
} as const satisfies Record<ImmichProblem, string>;

export function ImmichCard({
  account,
  problem = null,
  open,
  onToggle,
}: {
  account: ImmichAccountView;
  /** The saved connection does not work (the server checked it). */
  problem?: ImmichProblem | null;
  open: boolean;
  onToggle: () => void;
}) {
  const t = useTranslations("settings.immich");
  // Unreachable may pass; the others need the user (or the administrator).
  const broken = problem !== null && problem !== "unreachable";
  const disconnect = useDisconnectImmich();
  const openDialog = useImmichDialog((d) => d.openNew);
  const [confirming, setConfirming] = useState(false);
  const summary = (
    <div className="flex flex-wrap gap-1.5">
      {broken && <ServiceChip tone="error">{t("chipProblem")}</ServiceChip>}
      <ServiceChip tone={broken ? "muted" : "ok"}>{t("chipBrowse")}</ServiceChip>
      <ServiceChip tone={account.can_download ? "ok" : "muted"}>{account.can_download ? t("chipDownload") : t("chipNoDownload")}</ServiceChip>
      {account.can_albums && <ServiceChip tone="ok">{t("chipAlbums")}</ServiceChip>}
      {account.smart_search && <ServiceChip tone="ok">{t("chipSmart")}</ServiceChip>}
    </div>
  );
  return (
    <CardShell
      cardKey="immich"
      label={t("title")}
      open={open}
      onToggle={onToggle}
      icon={
        <span aria-hidden className="flex size-10 shrink-0 items-center justify-center rounded-full border border-border bg-primary/10 text-primary">
          <Images className="size-5" />
        </span>
      }
      title={t("title")}
      subtitle={account.version ? `${account.host} · Immich ${account.version}` : account.host}
      summary={summary}
      actions={
        <Button type="button" size="icon" variant="ghost" aria-label={t("disconnect")} title={t("disconnect")} onClick={() => setConfirming(true)}>
          <Trash2 className="size-4" />
        </Button>
      }
    >
      <div className="space-y-3 px-4 pb-4 text-sm">
        {problem && (
          <p
            role={broken ? "alert" : "status"}
            data-testid="immich-problem"
            className={broken ? "rounded-md bg-destructive/10 px-3 py-2 text-destructive" : "rounded-md bg-amber-500/10 px-3 py-2 text-amber-800 dark:text-amber-300"}
          >
            {t(PROBLEM_TEXT[problem])}
          </p>
        )}
        <p>{t("keyName", { name: account.key_name || "—", date: formatDate(account.connected_at) })}</p>
        <div>
          <p className="text-xs text-muted-foreground">{t("permissions")}</p>
          <ul className="mt-1 flex flex-wrap gap-1.5">
            {account.permissions.map((p) => (
              <li key={p}>
                <code className="rounded bg-muted px-1.5 py-0.5 text-xs">{p}</code>
              </li>
            ))}
          </ul>
        </div>
        {account.broad && <p className="rounded-md bg-amber-500/10 px-3 py-2 text-amber-800 dark:text-amber-300">{t("broad")}</p>}
        {!account.can_download && <p className="text-muted-foreground">{t("noDownload")}</p>}
        <p className="text-muted-foreground">{t("readOnly")}</p>
        <div className="flex flex-wrap gap-2">
          <Button type="button" variant="outline" size="sm" onClick={() => useUiStore.getState().setFilesPlace("immich", true)}>
            {t("open")}
          </Button>
          <Button type="button" variant={broken ? "default" : "outline"} size="sm" onClick={openDialog}>
            {t("changeKey")}
          </Button>
        </div>
      </div>
      {confirming && (
        <AlertDialog
          title={t("disconnectTitle")}
          description={t("disconnectText")}
          confirmLabel={t("disconnect")}
          destructive
          pending={disconnect.isPending}
          onCancel={() => setConfirming(false)}
          onConfirm={() =>
            disconnect.mutate(undefined, {
              onSuccess: () => {
                setConfirming(false);
                toast.success(t("disconnected"));
              },
              onError: (e) => toast.error(errorMessage(e)),
            })
          }
        />
      )}
    </CardShell>
  );
}

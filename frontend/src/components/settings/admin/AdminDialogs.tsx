"use client";

import { useState, type FormEvent } from "react";
import { Check, Copy, Loader2 } from "lucide-react";
import { errorMessage } from "@/lib/apiErrors";
import { reauthenticate, useReauthStore } from "@/hooks/useAdmin";
import { ReauthPrompt } from "@/components/settings/ReauthDialog";
import { Dialog } from "@/components/ui/Dialog";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { useTranslations } from "@/lib/i18n";
import type { OneTimePassword } from "@/types/admin";
import { LOGIN_INPUT_PROPS } from "@/lib/loginInput";
import { copyText } from "@/lib/clipboard";

/**
 * Asked for when an admin call answers REAUTH_REQUIRED (see `adminCall`):
 * the password, and the second factor when the administrator has one (the
 * authenticator app's code, or a passkey).
 */
export function ReauthDialog() {
  const t = useTranslations("settings.admin.reauth");
  return (
    <ReauthPrompt
      store={useReauthStore}
      reauthenticate={reauthenticate}
      title={t("title")}
      description={t("description")}
      idPrefix="admin-reauth"
    />
  );
}

/** Add user: the login. The password comes back from the server. */
export function AddUserDialog({
  onAdd,
  onClose,
}: {
  onAdd: (login: string) => Promise<void>;
  onClose: () => void;
}) {
  const t = useTranslations("settings.admin");
  const tc = useTranslations("common");
  const [login, setLogin] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!login.trim() || busy) return;
    setBusy(true);
    setError(null);
    try {
      await onAdd(login.trim().toLowerCase());
    } catch (err) {
      setError(errorMessage(err));
      setBusy(false);
    }
  }

  return (
    <Dialog
      title={t("addTitle")}
      description={t("addDescription")}
      onClose={onClose}
      size="sm"
      footer={
        <>
          <Button type="button" variant="outline" size="sm" onClick={onClose} disabled={busy}>
            {tc("cancel")}
          </Button>
          <Button type="submit" form="admin-add-form" size="sm" disabled={!login.trim() || busy}>
            {busy && <Loader2 className="size-3.5 animate-spin" />}
            {t("addUser")}
          </Button>
        </>
      }
    >
      <form id="admin-add-form" onSubmit={submit} className="space-y-4">
        <div className="space-y-1.5">
          <Label htmlFor="admin-add-login">{t("login")}</Label>
          <Input
            id="admin-add-login"
            {...LOGIN_INPUT_PROPS}
            autoComplete="off"
            autoFocus
            placeholder="anna@example.com"
            value={login}
            onChange={(e) => setLogin(e.target.value)}
            disabled={busy}
          />
        </div>
        {error && (
          <p role="alert" className="text-xs text-destructive">
            {error}
          </p>
        )}
      </form>
    </Dialog>
  );
}

/** A generated password, shown this once (the server keeps no copy to show again). */
export function OneTimePasswordDialog({ otp, onClose }: { otp: OneTimePassword; onClose: () => void }) {
  const t = useTranslations("settings.admin");
  const tc = useTranslations("common");
  const [copied, setCopied] = useState(false);

  async function copy() {
    // On failure the password stays selectable to copy by hand.
    if (await copyText(otp.password)) setCopied(true);
  }

  return (
    <Dialog
      title={t("oneTimeTitle")}
      description={t("oneTimeDescription", { login: otp.login })}
      onClose={onClose}
      size="sm"
      footer={
        <Button size="sm" onClick={onClose}>
          {tc("done")}
        </Button>
      }
    >
      <div className="space-y-4">
        <div className="flex items-center gap-2">
          <code
            data-testid="one-time-password"
            className="min-w-0 flex-1 select-all break-all rounded-md border border-border bg-muted px-3 py-2 font-mono text-sm"
          >
            {otp.password}
          </code>
          <Button variant="outline" size="sm" onClick={copy} aria-label={tc("copy")}>
            {copied ? <Check className="size-3.5" /> : <Copy className="size-3.5" />}
            {copied ? tc("copied") : tc("copy")}
          </Button>
        </div>
        <p role="note" className="rounded-md bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-400">
          {t("oneTimeNote")}
        </p>
      </div>
    </Dialog>
  );
}

/**
 * Delete, or Delete now: the administrator types the login before the
 * button works (the server checks it too).
 */
export function DeleteUserDialog({
  login,
  title,
  description,
  onDelete,
  onClose,
}: {
  login: string;
  title: string;
  description: string;
  onDelete: () => Promise<void>;
  onClose: () => void;
}) {
  const t = useTranslations("settings.admin");
  const tc = useTranslations("common");
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const matches = typed.trim().toLowerCase() === login;

  async function submit(e: FormEvent) {
    e.preventDefault();
    if (!matches || busy) return;
    setBusy(true);
    setError(null);
    try {
      await onDelete();
    } catch (err) {
      setError(errorMessage(err));
      setBusy(false);
    }
  }

  return (
    <Dialog
      title={title}
      description={description}
      onClose={onClose}
      size="sm"
      footer={
        <>
          <Button type="button" variant="outline" size="sm" onClick={onClose} disabled={busy}>
            {tc("cancel")}
          </Button>
          <Button type="submit" form="admin-delete-form" variant="destructive" size="sm" disabled={!matches || busy}>
            {busy && <Loader2 className="size-3.5 animate-spin" />}
            {t("deleteConfirm")}
          </Button>
        </>
      }
    >
      <form id="admin-delete-form" onSubmit={submit} className="space-y-4">
        <div className="space-y-1.5">
          <Label htmlFor="admin-delete-confirm">{t("confirmLogin", { login })}</Label>
          <Input
            id="admin-delete-confirm"
            type="text"
            autoComplete="off"
            autoFocus
            spellCheck={false}
            value={typed}
            onChange={(e) => setTyped(e.target.value)}
            disabled={busy}
          />
        </div>
        {error && (
          <p role="alert" className="text-xs text-destructive">
            {error}
          </p>
        )}
      </form>
    </Dialog>
  );
}

/**
 * A user's own Files quota: in MB (0: no limit), or the server's
 * (FILES_QUOTA_MB). Files already stored stay; new ones are refused while
 * the user is over it.
 */
export function FilesQuotaDialog({
  login,
  current,
  serverDefault,
  pending,
  onSave,
  onClose,
}: {
  login: string;
  /** Their own quota in MB, or null for the server's. */
  current: number | null;
  /** The server's quota, as text. */
  serverDefault: string;
  pending: boolean;
  onSave: (quotaMb: number | null) => void;
  onClose: () => void;
}) {
  const t = useTranslations("settings.admin");
  const tc = useTranslations("common");
  const [own, setOwn] = useState(current !== null);
  const [mb, setMb] = useState(current !== null ? String(current) : "");
  const value = Number(mb);
  const valid = !own || (mb.trim() !== "" && Number.isInteger(value) && value >= 0);

  function submit(e?: FormEvent) {
    e?.preventDefault();
    if (!valid || pending) return;
    onSave(own ? value : null);
  }

  return (
    <Dialog
      title={t("filesQuotaTitle", { login })}
      description={t("filesQuotaDescription")}
      onClose={onClose}
      size="sm"
      testId="files-quota-dialog"
      footer={
        <>
          <Button type="button" variant="outline" size="sm" onClick={onClose}>
            {tc("cancel")}
          </Button>
          <Button type="submit" form="files-quota-form" size="sm" disabled={!valid || pending}>
            {pending && <Loader2 className="size-3.5 animate-spin" />}
            {tc("save")}
          </Button>
        </>
      }
    >
      <form id="files-quota-form" onSubmit={submit} className="space-y-3">
        <fieldset className="space-y-2">
          <legend className="sr-only">{t("filesQuota")}</legend>
          <label className="flex items-center gap-2 text-sm">
            <input type="radio" name="files-quota" checked={!own} onChange={() => setOwn(false)} className="accent-primary" />
            {t("filesQuotaServer", { quota: serverDefault })}
          </label>
          <label className="flex items-center gap-2 text-sm">
            <input type="radio" name="files-quota" checked={own} onChange={() => setOwn(true)} className="accent-primary" />
            {t("filesQuotaOwn")}
          </label>
        </fieldset>
        {own && (
          <div className="space-y-1.5">
            <Label htmlFor="files-quota-mb">{t("filesQuotaMb")}</Label>
            <Input id="files-quota-mb" type="number" min={0} step={1} inputMode="numeric" value={mb} onChange={(e) => setMb(e.target.value)} autoFocus />
            <p className="text-xs text-muted-foreground">{t("filesQuotaHint")}</p>
          </div>
        )}
      </form>
    </Dialog>
  );
}

"use client";

import { useState, type FormEvent } from "react";
import { Loader2 } from "lucide-react";
import { ApiRequestError, errorMessage } from "@/lib/apiErrors";
import { reauthenticateSecurity, reauthPasskeyAnswer, useSecurityReauthStore, type Reauthenticate, type ReauthStore } from "@/hooks/useReauth";
import { useMfaStatus } from "@/hooks/useMfa";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/Dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { useTranslations } from "@/lib/i18n";

/**
 * The password again, and the second factor when the account has one: the
 * authenticator app's code, or a passkey (a second-factor one, or a
 * passwordless one when that is the only factor). Shown while `store` asks
 * (see `withReauth`).
 */
export function ReauthPrompt({
  store,
  reauthenticate,
  title,
  description,
  idPrefix,
}: {
  store: ReauthStore;
  reauthenticate: Reauthenticate;
  title: string;
  description: string;
  idPrefix: string;
}) {
  const t = useTranslations("settings.admin.reauth");
  const tc = useTranslations("common");
  const open = store((s) => s.pending !== null);
  const finish = store((s) => s.finish);
  const { data: mfa } = useMfaStatus();
  const [password, setPassword] = useState("");
  const [code, setCode] = useState("");
  const [askCode, setAskCode] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const needCode = askCode || (mfa?.totp_enabled ?? false);
  const [askPasskey, setAskPasskey] = useState(false);
  const canPasskey =
    askPasskey ||
    (mfa?.second_factor_count ?? 0) > 0 ||
    (!(mfa?.totp_enabled ?? false) && (mfa?.passkey_count ?? 0) > 0);
  // With only a passkey, Continue confirms with it.
  const passkeyOnly = canPasskey && !needCode;

  const close = (ok: boolean) => {
    setPassword("");
    setCode("");
    setError(null);
    finish(ok);
  };

  async function confirm(withPasskey: boolean) {
    if (!password || busy) return;
    setBusy(true);
    setError(null);
    try {
      if (withPasskey) await reauthenticate(password, undefined, await reauthPasskeyAnswer());
      else await reauthenticate(password, needCode ? code : undefined);
      close(true);
    } catch (err) {
      if (err instanceof ApiRequestError && err.code === "TOTP_REQUIRED") setAskCode(true);
      if (err instanceof ApiRequestError && err.code === "PASSKEY_REQUIRED") setAskPasskey(true);
      setError(err instanceof ApiRequestError || !withPasskey ? errorMessage(err) : t("passkeyNotCompleted"));
    } finally {
      setBusy(false);
    }
  }

  function submit(e: FormEvent) {
    e.preventDefault();
    void confirm(passkeyOnly);
  }

  if (!open) return null;
  return (
    <Dialog
      title={title}
      description={description}
      onClose={() => close(false)}
      size="sm"
      footer={
        <>
          <Button type="button" variant="outline" size="sm" onClick={() => close(false)} disabled={busy}>
            {tc("cancel")}
          </Button>
          {canPasskey && !passkeyOnly && (
            <Button type="button" variant="outline" size="sm" disabled={!password || busy} onClick={() => void confirm(true)}>
              {t("usePasskey")}
            </Button>
          )}
          <Button type="submit" form={`${idPrefix}-form`} size="sm" disabled={!password || (needCode && code.length !== 6) || busy}>
            {busy && <Loader2 className="size-3.5 animate-spin" />}
            {passkeyOnly ? t("usePasskey") : tc("continue")}
          </Button>
        </>
      }
    >
      <form id={`${idPrefix}-form`} onSubmit={submit} className="space-y-4">
        <div className="space-y-1.5">
          <Label htmlFor={`${idPrefix}-password`}>{t("password")}</Label>
          <Input
            id={`${idPrefix}-password`}
            type="password"
            autoComplete="current-password"
            autoFocus
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            disabled={busy}
          />
        </div>
        {needCode && (
          <div className="space-y-1.5">
            <Label htmlFor={`${idPrefix}-code`}>{t("code")}</Label>
            <Input
              id={`${idPrefix}-code`}
              type="text"
              inputMode="numeric"
              autoComplete="one-time-code"
              maxLength={6}
              placeholder="000000"
              value={code}
              onChange={(e) => setCode(e.target.value.replace(/[^0-9]/g, ""))}
              disabled={busy}
              className="font-mono tracking-widest"
            />
          </div>
        )}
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
 * Settings → Security: asked for when a change to how one signs in answers
 * REAUTH_REQUIRED (see `securityCall`).
 */
export function SecurityReauthDialog() {
  const t = useTranslations("settings.security.reauth");
  return (
    <ReauthPrompt
      store={useSecurityReauthStore}
      reauthenticate={reauthenticateSecurity}
      title={t("title")}
      description={t("description")}
      idPrefix="security-reauth"
    />
  );
}

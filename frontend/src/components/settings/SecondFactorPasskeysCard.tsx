"use client";

import { useEffect, useRef, useState } from "react";
import { KeyRound, Loader2, Plus, Trash2 } from "lucide-react";
import { toast } from "sonner";
import { useQueryClient } from "@tanstack/react-query";
import { useSecondFactorKeyDelete, useSecondFactorKeys } from "@/hooks/useMfa";
import { apiPost } from "@/lib/api";
import { securityCall } from "@/hooks/useReauth";
import { ApiRequestError, errorMessage } from "@/lib/apiErrors";
import { enrolFailedKey, prepareCreationOptions, serializeCreationCredential } from "@/lib/webauthn";
import { Button } from "@/components/ui/button";
import { StatusBadge } from "./SettingsUi";
import { cn } from "@/lib/utils";
import { useTranslations } from "@/lib/i18n";
import { formatDate } from "@/lib/i18n/format";
import type { PasskeyRegisterBeginResponse, PasskeyRegisterCompleteResponse } from "@/types/mfa";

/**
 * Settings → Security: passkeys asked for after the password (two-step
 * verification), beside the authenticator app. They need no PRF, so any
 * passkey provider works (Bitwarden, 1Password, security keys, the device).
 * `naming` opens the name field (the passwordless card offers this when its
 * passkey cannot work).
 */
export function SecondFactorPasskeysCard({
  naming,
  onNamingChange,
  totpEnabled,
}: {
  naming: boolean;
  onNamingChange: (naming: boolean) => void;
  totpEnabled: boolean;
}) {
  const t = useTranslations("settings.security");
  const tc = useTranslations("common");
  const queryClient = useQueryClient();
  const list = useSecondFactorKeys();
  const remove = useSecondFactorKeyDelete();
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [confirmId, setConfirmId] = useState<string | null>(null);
  const cardRef = useRef<HTMLDivElement>(null);
  const nameRef = useRef<HTMLInputElement>(null);

  // Opened from elsewhere on the page: bring the field into view.
  useEffect(() => {
    if (!naming) return;
    cardRef.current?.scrollIntoView?.({ block: "nearest", behavior: "smooth" });
    nameRef.current?.focus();
  }, [naming]);

  const keys = list.data?.keys ?? [];

  async function enrol() {
    setBusy(true);
    setError(null);
    try {
      const begin = await securityCall(() =>
        apiPost<PasskeyRegisterBeginResponse>("/mfa/second-factor/register/begin", { name: name.trim() }),
      );
      let cred: PublicKeyCredential | null;
      try {
        cred = (await navigator.credentials.create({
          publicKey: prepareCreationOptions(begin.options.publicKey),
        })) as PublicKeyCredential | null;
      } catch (e) {
        setError(t(enrolFailedKey(e)));
        return;
      }
      if (!cred) {
        setError(t("noCredential"));
        return;
      }
      const credential = serializeCreationCredential(cred) as unknown as Record<string, unknown>;
      const added = await securityCall(() =>
        apiPost<PasskeyRegisterCompleteResponse>("/mfa/second-factor/register/complete", { nonce: begin.nonce, credential }),
      );
      toast.success(t("secondFactorAdded", { name: added.name }));
      setName("");
      onNamingChange(false);
      queryClient.invalidateQueries({ queryKey: ["mfa", "second-factor"] });
      queryClient.invalidateQueries({ queryKey: ["mfa", "status"] });
    } catch (err) {
      setError(err instanceof ApiRequestError ? errorMessage(err) : t("passkeyAddFailed"));
    } finally {
      setBusy(false);
    }
  }

  async function removeKey(id: string) {
    try {
      await remove.mutateAsync(id);
      toast.success(t("passkeyRemovedToast"));
      setConfirmId(null);
    } catch {
      toast.error(t("passkeyRemoveFailed"));
    }
  }

  return (
    <div id="setting-second-factor-passkeys" ref={cardRef} className="scroll-mt-6 p-4">
      <div className="flex items-start gap-3">
        <div
          className={cn(
            "mt-0.5 rounded-md p-1.5",
            keys.length > 0 ? "bg-green-500/10 text-green-600 dark:text-green-400" : "bg-muted text-muted-foreground",
          )}
        >
          <KeyRound className="size-4" />
        </div>
        <div className="flex-1 min-w-0">
          <div className="text-sm font-medium">{t("secondFactorPasskeys")}</div>
          <p className="mt-0.5 text-xs text-muted-foreground">
            {keys.length > 0 ? t("secondFactorActiveDescription") : t("secondFactorOffDescription")}
          </p>
        </div>
        <StatusBadge tone={keys.length > 0 ? "ok" : "muted"}>
          {keys.length > 0 ? t("passkeysActiveCount", { count: keys.length }) : tc("none")}
        </StatusBadge>
      </div>

      {keys.length > 0 && (
        <ul className="mt-4 flex flex-col gap-2" aria-label={t("secondFactorPasskeys")}>
          {keys.map((k) => (
            <li key={k.id}>
              <div className="flex items-center justify-between rounded-md border border-border px-3 py-2">
                <div className="flex flex-col gap-0.5">
                  <span className="text-sm font-medium">{k.name}</span>
                  <span className="text-xs text-muted-foreground">
                    {t("enrolledOn", { date: formatDate(k.created_at * 1000) })}
                    {k.last_used_at != null && ` · ${t("lastUsedOn", { date: formatDate(k.last_used_at * 1000) })}`}
                  </span>
                </div>
                <Button
                  variant="destructive"
                  size="xs"
                  onClick={() => setConfirmId(k.id)}
                  disabled={remove.isPending && confirmId === k.id}
                >
                  <Trash2 />
                  {tc("remove")}
                </Button>
              </div>
              {confirmId === k.id && (
                <div className="mt-1 rounded-md bg-destructive/10 p-3">
                  <p className="text-sm text-destructive font-medium">{t("removePasskeyConfirm", { name: k.name })}</p>
                  <p className="mt-1 text-xs text-destructive/80">
                    {t("removeSecondFactorWarning")}
                    {keys.length === 1 && !totpEnabled && ` ${t("removeLastSecondFactorWarning")}`}
                  </p>
                  <div className="mt-3 flex gap-2">
                    <Button variant="destructive" size="sm" onClick={() => removeKey(k.id)} disabled={remove.isPending}>
                      {remove.isPending && <Loader2 className="size-3.5 animate-spin" />}
                      {tc("remove")}
                    </Button>
                    <button
                      type="button"
                      onClick={() => setConfirmId(null)}
                      disabled={remove.isPending}
                      className="rounded-md px-3 py-1.5 text-sm font-medium text-muted-foreground hover:text-foreground transition-colors"
                    >
                      {tc("cancel")}
                    </button>
                  </div>
                </div>
              )}
            </li>
          ))}
        </ul>
      )}

      {error && (
        <div role="alert" className="mt-3 rounded-md bg-destructive/10 px-3 py-2 text-xs text-destructive">
          {error}
        </div>
      )}

      {naming ? (
        <div className="mt-4 flex gap-2">
          <input
            ref={nameRef}
            type="text"
            placeholder={t("passkeyNamePlaceholder")}
            aria-label={t("passkeyName")}
            value={name}
            maxLength={64}
            onChange={(e) => setName(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") void enrol();
            }}
            disabled={busy}
            className="flex-1 rounded-md border border-border bg-background px-3 py-1.5 text-sm focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary disabled:opacity-50"
          />
          <button
            type="button"
            onClick={() => void enrol()}
            disabled={busy}
            className="inline-flex items-center gap-1.5 rounded-md bg-primary px-3 py-1.5 text-sm font-medium text-primary-foreground hover:bg-primary/90 disabled:opacity-50 transition-colors"
          >
            {busy && <Loader2 className="size-3.5 animate-spin" />}
            {busy ? t("enrolling") : t("enroll")}
          </button>
          <button
            type="button"
            onClick={() => {
              onNamingChange(false);
              setName("");
              setError(null);
            }}
            disabled={busy}
            className="rounded-md px-3 py-1.5 text-sm font-medium text-muted-foreground hover:text-foreground transition-colors"
          >
            {tc("cancel")}
          </button>
        </div>
      ) : (
        <div className="mt-4">
          <button
            type="button"
            onClick={() => {
              onNamingChange(true);
              setError(null);
            }}
            aria-label={`${t("addSecondFactorPasskey")} (${t("secondFactorPasskeys")})`}
            className="inline-flex items-center gap-1.5 rounded-md bg-primary px-3 py-1.5 text-sm font-medium text-primary-foreground hover:bg-primary/90 transition-colors"
          >
            <Plus className="size-3.5" />
            {t("addSecondFactorPasskey")}
          </button>
        </div>
      )}
    </div>
  );
}

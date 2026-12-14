"use client";

import { useState, useRef, useEffect, useMemo } from "react";
import { createPortal } from "react-dom";
import { AnimatePresence } from "framer-motion";
import {
  ShieldCheck,
  ShieldOff,
  Copy,
  Loader2,
  KeyRound,
  Fingerprint,
  Plus,
  Trash2,
  X,
} from "lucide-react";
import { toast } from "sonner";
import { useQueryClient } from "@tanstack/react-query";
import QRCode from "react-qr-code";
import {
  useMfaStatus,
  useTotpSetup,
  useTotpConfirm,
  useTotpDelete,
  usePasskeyList,
  usePasskeyDelete,
  usePasskeySetOnly,
} from "@/hooks/useMfa";
import { useServerCapability } from "@/hooks/usePgp";
import { apiPost } from "@/lib/api";
import { ChangePasswordCard } from "@/components/settings/ChangePasswordCard";
import { SessionsSettings } from "./SessionsSettings";
import { AppTokensSettings } from "./AppTokensSettings";
import { SettingsLoading, SettingsPage, SettingsSection, StatusBadge } from "./SettingsUi";
import { Button } from "@/components/ui/button";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import { createFadeSlideVariants, createScaleFadeVariants } from "@/lib/motion/variants";
import { useUiStore } from "@/stores/useUiStore";
import type {
  TotpSetupResponse,
  PasskeyRegisterBeginResponse,
  PasskeyRegisterCompleteResponse,
} from "@/types/mfa";
import { ApiRequestError } from "@/lib/apiErrors";
import { enrolFailedKey, prepareCreationOptions, prfSupport, serializeCreationCredential } from "@/lib/webauthn";
import { SecondFactorPasskeysCard } from "./SecondFactorPasskeysCard";
import { SecurityReauthDialog } from "./ReauthDialog";
import { securityCall } from "@/hooks/useReauth";
import { cn } from "@/lib/utils";
import { useTranslations } from "@/lib/i18n";
import { formatDate } from "@/lib/i18n/format";
import { copyText } from "@/lib/clipboard";

type TotpStep = "idle" | "setup";
type PkStep = "idle" | "naming" | "confirm_delete";

export function SecuritySettings() {
  const t = useTranslations("settings.security");
  const tc = useTranslations("common");
  const queryClient = useQueryClient();
  const effectiveAnimationMode = useUiStore((s) => s.effectiveAnimationMode);
  const overlayMotionProps = useMemo(
    () => createFadeSlideVariants(effectiveAnimationMode, "y"),
    [effectiveAnimationMode],
  );
  const contentMotionProps = useMemo(
    () => createScaleFadeVariants(effectiveAnimationMode),
    [effectiveAnimationMode],
  );

  const { data: status, isLoading } = useMfaStatus();
  const canChangePassword = useServerCapability("password_change");
  const setup = useTotpSetup();
  const confirm = useTotpConfirm();
  const remove = useTotpDelete();

  const [step, setStep] = useState<TotpStep>("idle");
  const [setupData, setSetupData] = useState<TotpSetupResponse | null>(null);
  const [code, setCode] = useState("");
  const [showRemoveDialog, setShowRemoveDialog] = useState(false);
  const codeInputRef = useRef<HTMLInputElement>(null);

  const pkList = usePasskeyList();
  const pkDelete = usePasskeyDelete();
  const pkSetOnly = usePasskeySetOnly();

  const [pkStep, setPkStep] = useState<PkStep>("idle");
  const [newKeyName, setNewKeyName] = useState("");
  const [confirmDeleteId, setConfirmDeleteId] = useState<string | null>(null);
  const [pkError, setPkError] = useState<string | null>(null);
  // The passkey could not be used for lack of PRF: offer the second-factor kind.
  const [pkOfferSecondFactor, setPkOfferSecondFactor] = useState(false);
  const [pkLoading, setPkLoading] = useState(false);
  // What the browser says about PRF (passwordless passkeys need it).
  const [prf, setPrf] = useState<"supported" | "unsupported" | "unknown">("unknown");
  const [prfOverride, setPrfOverride] = useState(false);
  const [sfNaming, setSfNaming] = useState(false);

  useEffect(() => {
    let cancelled = false;
    void prfSupport().then((r) => {
      if (!cancelled) setPrf(r);
    });
    return () => {
      cancelled = true;
    };
  }, []);

  function switchToSecondFactor() {
    setPkStep("idle");
    setPkError(null);
    setPkOfferSecondFactor(false);
    setSfNaming(true);
  }

  useEffect(() => {
    if (step === "setup" && codeInputRef.current) {
      codeInputRef.current.focus();
    }
  }, [step]);

  // Close remove dialog on Escape
  useEffect(() => {
    if (!showRemoveDialog) return;
    function handleKey(e: KeyboardEvent) {
      if (e.key === "Escape") setShowRemoveDialog(false);
    }
    document.addEventListener("keydown", handleKey);
    return () => document.removeEventListener("keydown", handleKey);
  }, [showRemoveDialog]);

  async function handleStartSetup() {
    try {
      const data = await setup.mutateAsync();
      setSetupData(data);
      setCode("");
      setStep("setup");
    } catch {
      toast.error(t("setupCodeFailed"));
    }
  }

  async function handleConfirm() {
    if (!setupData || code.replace(/\s/g, "").length !== 6) return;
    try {
      await confirm.mutateAsync({ secret: setupData.secret, code: code.replace(/\s/g, "") });
      toast.success(t("totpEnabledToast"));
      setStep("idle");
      setSetupData(null);
      setCode("");
    } catch (err) {
      toast.error(err instanceof Error ? err.message : t("invalidCode"));
    }
  }

  async function handleRemove() {
    try {
      // Confirmed with the password and the code (or a passkey) in the
      // re-authentication dialog when the server asks for it.
      await remove.mutateAsync();
      toast.success(t("totpRemovedToast"));
      setShowRemoveDialog(false);
    } catch (err) {
      toast.error(err instanceof Error ? err.message : t("updateFailed"));
    }
  }

  function copySecret() {
    if (!setupData) return;
    void copyText(setupData.secret).then((ok) => {
      if (ok) toast.success(t("secretCopied"));
    });
  }

  async function handleEnrollPasskey() {
    setPkLoading(true);
    setPkError(null);
    setPkOfferSecondFactor(false);
    try {
      const begin = await securityCall(() =>
        apiPost<PasskeyRegisterBeginResponse>("/mfa/passkey/register/begin", { name: newKeyName.trim() }),
      );

      let cred: PublicKeyCredential;
      try {
        cred = (await navigator.credentials.create({
          publicKey: prepareCreationOptions(begin.options.publicKey),
        })) as PublicKeyCredential;
      } catch {
        setPkError(t(enrolFailedKey()));
        setPkLoading(false);
        return;
      }

      if (!cred) {
        setPkError(t("noCredential"));
        setPkLoading(false);
        return;
      }

      const credential = serializeCreationCredential(cred) as unknown as Record<string, unknown>;
      await securityCall(() =>
        apiPost<PasskeyRegisterCompleteResponse>("/mfa/passkey/register/complete", { nonce: begin.nonce, credential }),
      );

      toast.success(t("passkeyAdded", { name: newKeyName.trim() || t("passkeyDefaultName") }));
      setNewKeyName("");
      setPkStep("idle");
      queryClient.invalidateQueries({ queryKey: ["mfa", "passkeys"] });
      queryClient.invalidateQueries({ queryKey: ["mfa", "status"] });
    } catch (err) {
      if (err instanceof ApiRequestError && err.code === "PRF_NOT_SUPPORTED") {
        setPkError(t("prfFailed"));
        setPkOfferSecondFactor(true);
      } else {
        setPkError(err instanceof Error ? err.message : t("passkeyAddFailed"));
      }
    } finally {
      setPkLoading(false);
    }
  }

  async function handleDeletePasskey(id: string) {
    try {
      await pkDelete.mutateAsync(id);
      toast.success(t("passkeyRemovedToast"));
      setConfirmDeleteId(null);
      setPkStep("idle");
    } catch {
      toast.error(t("passkeyRemoveFailed"));
    }
  }

  async function handleSetPasskeyOnly(enabled: boolean) {
    try {
      await pkSetOnly.mutateAsync(enabled);
      toast.success(enabled ? t("passkeyOnlyEnabledToast") : t("passkeyOnlyDisabledToast"));
    } catch (err) {
      toast.error(err instanceof Error ? err.message : t("updateFailed"));
    }
  }

  if (isLoading) return <SettingsLoading label={t("loading")} />;

  const totpEnabled = status?.totp_enabled ?? false;
  const passkeyCount = status?.passkey_count ?? 0;
  const passkeys = pkList.data?.passkeys ?? [];

  return (
    <SettingsPage
      title={t("title")}
      description={
        canChangePassword
          ? t("descriptionWithPassword")
          : t("description")
      }
    >
      <SettingsSection
        title={t("signIn")}
        description={t("signInDescription")}
      >
      {canChangePassword && (
        <ChangePasswordCard passkeyCount={passkeyCount} passkeyOnly={status?.passkey_only ?? false} />
      )}

      {/* TOTP status card */}
      <div id="setting-authenticator" className="scroll-mt-6 p-4">
        <div className="flex items-start gap-3">
          <div className={cn(
            "mt-0.5 rounded-md p-1.5",
            totpEnabled ? "bg-green-500/10 text-green-600 dark:text-green-400" : "bg-muted text-muted-foreground"
          )}>
            {totpEnabled ? <ShieldCheck className="size-4" /> : <ShieldOff className="size-4" />}
          </div>
          <div className="flex-1 min-w-0">
            <div className="text-sm font-medium">{t("authenticatorApp")}</div>
            <p className="mt-0.5 text-xs text-muted-foreground">
              {totpEnabled
                ? t("totpActiveDescription")
                : t("totpOffDescription")}
            </p>
          </div>
          <StatusBadge tone={totpEnabled ? "ok" : "muted"}>{totpEnabled ? t("active") : tc("off")}</StatusBadge>
        </div>

        {/* Action area */}
        {step === "idle" && (
          <div className="mt-4 flex gap-2">
            {totpEnabled ? (
              <Button
                variant="destructive"
                size="sm"
                onClick={() => setShowRemoveDialog(true)}
              >
                <Trash2 className="size-3.5" />
                {t("disable")}
              </Button>
            ) : (
              <button
                type="button"
                onClick={handleStartSetup}
                disabled={setup.isPending}
                className="inline-flex items-center gap-1.5 rounded-md bg-primary px-3 py-1.5 text-sm font-medium text-primary-foreground hover:bg-primary/90 disabled:opacity-50 transition-colors"
              >
                {setup.isPending ? (
                  <Loader2 className="size-3.5 animate-spin" />
                ) : (
                  <KeyRound className="size-3.5" />
                )}
                {t("setUpAuthenticator")}
              </button>
            )}
          </div>
        )}

        {/* Setup flow */}
        {step === "setup" && setupData && (
          <div className="mt-4 ml-3 mr-3 mb-3 space-y-6 pt-3 border-t border-border">
            <div className="space-y-3">
              <h3 className="text-sm font-medium">{t("completeSetup")}</h3>
              <div className="flex flex-col sm:flex-row gap-6">
                <div className="shrink-0 rounded-md bg-white p-3 self-start">
                  <QRCode value={setupData.url} size={128} level="M" />
                </div>
                <div className="space-y-3 flex-1">
                  <p className="text-xs text-muted-foreground">
                    {t("setupStep1")}
                  </p>
                  <div className="flex items-center gap-2 max-w-md">
                    <code className="flex-1 rounded-md border bg-muted px-3 py-1.5 font-mono text-xs break-all">
                      {setupData.secret}
                    </code>
                    <button onClick={copySecret} aria-label={t("copySecret")} title={t("copySecret")} className="p-1.5 rounded-md border hover:bg-accent">
                      <Copy className="size-4" />
                    </button>
                  </div>
                  <div className="flex flex-col gap-2">
                    <p className="text-xs font-medium text-muted-foreground">
                      {t("setupStep2")}
                    </p>
                    <div className="flex gap-2">
                      <input
                        ref={codeInputRef}
                        type="text"
                        inputMode="numeric"
                        pattern="[0-9]*"
                        maxLength={6}
                        placeholder="000000"
                        value={code}
                        onChange={(e) => setCode(e.target.value.replace(/[^0-9 ]/g, ""))}
                        onKeyDown={(e) => { if (e.key === "Enter") handleConfirm(); }}
                        className="w-[9ch] box-content rounded-md border border-border bg-background px-2 py-1 text-sm tracking-[0.5ch] font-mono focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary"
                      />
                      <button
                        type="button"
                        onClick={handleConfirm}
                        disabled={confirm.isPending || code.replace(/\s/g, "").length !== 6}
                        className="inline-flex items-center gap-1.5 rounded-md bg-primary px-3 py-1.5 text-sm font-medium text-primary-foreground hover:bg-primary/90 disabled:opacity-50 transition-colors"
                      >
                        {confirm.isPending && <Loader2 className="size-3.5 animate-spin" />}
                        {t("activate")}
                      </button>
                      <button
                        type="button"
                        onClick={() => { setStep("idle"); setSetupData(null); setCode(""); }}
                        className="rounded-md px-3 py-1.5 text-sm font-medium text-muted-foreground hover:text-foreground transition-colors"
                      >
                        {tc("cancel")}
                      </button>
                    </div>
                  </div>
                </div>
              </div>
            </div>
          </div>
        )}
      </div>

      {/* Passkey card */}
      <div id="setting-passkeys" className="scroll-mt-6 p-4">
        <div className="flex items-start gap-3">
          <div className={cn(
            "mt-0.5 rounded-md p-1.5",
            passkeyCount > 0
              ? "bg-green-500/10 text-green-600 dark:text-green-400"
              : "bg-muted text-muted-foreground"
          )}>
            <Fingerprint className="size-4" />
          </div>
          <div className="flex-1 min-w-0">
            <div className="text-sm font-medium">{t("passkeys")}</div>
            <p className="mt-0.5 text-xs text-muted-foreground">
              {passkeyCount > 0
                ? t("passkeysActiveDescription")
                : t("passkeysOffDescription")}
            </p>
            <p className="mt-1 text-xs text-muted-foreground">{t("passkeysPrfHint")}</p>
          </div>
          <StatusBadge tone={passkeyCount > 0 ? "ok" : "muted"}>{passkeyCount > 0 ? t("passkeysActiveCount", { count: passkeyCount }) : tc("none")}</StatusBadge>
        </div>

        {/* Passkey list */}
        {passkeys.length > 0 && (
          <div className="mt-4 flex flex-col gap-2">
            {passkeys.map((pk) => (
              <div key={pk.id}>
                <div className="flex items-center justify-between rounded-md border border-border px-3 py-2">
                  <div className="flex flex-col gap-0.5">
                    <span className="text-sm font-medium">{pk.name}</span>
                    <span className="text-xs text-muted-foreground">
                      {t("enrolledOn", { date: formatDate(pk.created_at * 1000) })}
                    </span>
                  </div>
                  <Button
                    variant="destructive"
                    size="xs"
                    onClick={() => {
                      setConfirmDeleteId(pk.id);
                      setPkStep("confirm_delete");
                      setPkError(null);
                    }}
                    disabled={pkDelete.isPending && confirmDeleteId === pk.id}
                  >
                    <Trash2 />
                    {tc("remove")}
                  </Button>
                </div>
                {pkStep === "confirm_delete" && confirmDeleteId === pk.id && (
                  <div className="mt-1 rounded-md bg-destructive/10 p-3">
                    <p className="text-sm text-destructive font-medium">{t("removePasskeyConfirm", { name: pk.name })}</p>
                    <p className="mt-1 text-xs text-destructive/80">
                      {t("removePasskeyWarning")}
                      {status?.passkey_only && passkeyCount === 1 && (
                        ` ${t("removeLastPasskeyWarning")}`
                      )}
                    </p>
                    <div className="mt-3 flex gap-2">
                      <Button
                        variant="destructive"
                        size="sm"
                        onClick={() => handleDeletePasskey(pk.id)}
                        disabled={pkDelete.isPending}
                      >
                        {pkDelete.isPending && <Loader2 className="size-3.5 animate-spin" />}
                        {tc("remove")}
                      </Button>
                      <button
                        type="button"
                        onClick={() => { setPkStep("idle"); setConfirmDeleteId(null); }}
                        disabled={pkDelete.isPending}
                        className="rounded-md px-3 py-1.5 text-sm font-medium text-muted-foreground hover:text-foreground transition-colors"
                      >
                        {tc("cancel")}
                      </button>
                    </div>
                  </div>
                )}
              </div>
            ))}
          </div>
        )}

        {/* Error */}
        {pkError && (
          <div role="alert" className="mt-3 rounded-md bg-destructive/10 px-3 py-2 text-xs text-destructive">
            {pkError}
            {pkOfferSecondFactor && (
              <div className="mt-2">
                <Button variant="outline" size="xs" onClick={switchToSecondFactor}>
                  {t("useSecondFactorInstead")}
                </Button>
              </div>
            )}
          </div>
        )}

        {/* Add passkey / naming */}
        {pkStep === "idle" && (
          <div className="mt-4">
            <button
              type="button"
              onClick={() => { setPkStep("naming"); setPkError(null); }}
              className="inline-flex items-center gap-1.5 rounded-md bg-primary px-3 py-1.5 text-sm font-medium text-primary-foreground hover:bg-primary/90 transition-colors"
            >
              <Plus className="size-3.5" />
              {t("addPasskey")}
            </button>
          </div>
        )}

        {pkStep === "naming" && prf === "unsupported" && !prfOverride && (
          <div role="status" className="mt-4 rounded-md border border-amber-500/30 bg-amber-500/10 px-3 py-2 text-xs">
            <p>{t("prfUnsupportedNotice")}</p>
            <div className="mt-2 flex flex-wrap gap-2">
              <Button size="xs" onClick={switchToSecondFactor}>
                {t("useSecondFactorInstead")}
              </Button>
              <Button variant="ghost" size="xs" onClick={() => setPrfOverride(true)}>
                {t("tryAnyway")}
              </Button>
              <Button variant="ghost" size="xs" onClick={() => setPkStep("idle")}>
                {tc("cancel")}
              </Button>
            </div>
          </div>
        )}

        {pkStep === "naming" && (prf !== "unsupported" || prfOverride) && (
          <div className="mt-4 flex gap-2">
            <input
              type="text"
              placeholder={t("passkeyNamePlaceholder")}
              aria-label={t("passkeyName")}
              value={newKeyName}
              onChange={(e) => setNewKeyName(e.target.value)}
              onKeyDown={(e) => { if (e.key === "Enter") handleEnrollPasskey(); }}
              disabled={pkLoading}
              className="flex-1 rounded-md border border-border bg-background px-3 py-1.5 text-sm focus:border-primary focus:outline-none focus:ring-1 focus:ring-primary disabled:opacity-50"
            />
            <button
              type="button"
              onClick={handleEnrollPasskey}
              disabled={pkLoading}
              className="inline-flex items-center gap-1.5 rounded-md bg-primary px-3 py-1.5 text-sm font-medium text-primary-foreground hover:bg-primary/90 disabled:opacity-50 transition-colors"
            >
              {pkLoading && <Loader2 className="size-3.5 animate-spin" />}
              {pkLoading ? t("enrolling") : t("enroll")}
            </button>
            <button
              type="button"
              onClick={() => { setPkStep("idle"); setNewKeyName(""); setPkError(null); }}
              disabled={pkLoading}
              className="rounded-md px-3 py-1.5 text-sm font-medium text-muted-foreground hover:text-foreground transition-colors"
            >
              {tc("cancel")}
            </button>
          </div>
        )}

        {/* Passkey-only toggle */}
        {passkeyCount > 0 && pkStep !== "naming" && (
          <div className="mt-4 pt-4 border-t border-border">
            <label className="flex items-start gap-3 cursor-pointer select-none">
              <input
                type="checkbox"
                checked={status?.passkey_only ?? false}
                onChange={(e) => handleSetPasskeyOnly(e.target.checked)}
                disabled={pkSetOnly.isPending}
                className="mt-0.5 size-4 rounded border-muted-foreground/40 accent-primary"
              />
              <div>
                <div className="text-sm font-medium">{t("passkeyOnly")}</div>
                <p className="mt-0.5 text-xs text-muted-foreground">
                  {t("passkeyOnlyDescription")}
                </p>
              </div>
            </label>
          </div>
        )}
      </div>

      <SecondFactorPasskeysCard naming={sfNaming} onNamingChange={setSfNaming} totpEnabled={totpEnabled} />

      </SettingsSection>

      <SessionsSettings />

      <AppTokensSettings />

      <SecurityReauthDialog />

      {/* TOTP removal dialog */}
      {typeof document !== "undefined" &&
        createPortal(
          <AnimatePresence>
            {showRemoveDialog && (
              <div className="fixed inset-0 z-50 flex items-center justify-center">
                <AnimatedDiv
                  variants={overlayMotionProps}
                  initial={overlayMotionProps.initial}
                  animate={overlayMotionProps.animate}
                  exit={overlayMotionProps.exit}
                  className="absolute inset-0 bg-black/50"
                  onClick={() => setShowRemoveDialog(false)}
                />
                <AnimatedDiv
                  variants={contentMotionProps}
                  initial={contentMotionProps.initial}
                  animate={contentMotionProps.animate}
                  exit={contentMotionProps.exit}
                  className="relative z-10 w-full max-w-sm rounded-lg border border-border bg-background p-6 shadow-xl"
                >
                  <div className="flex items-center justify-between mb-4">
                    <h2 className="text-base font-semibold">{t("disableTotpTitle")}</h2>
                    <Button
                      variant="ghost"
                      size="icon-sm"
                      onClick={() => setShowRemoveDialog(false)}
                      className="text-muted-foreground"
                      aria-label={tc("close")}
                    >
                      <X className="size-4" />
                    </Button>
                  </div>

                  <p className="text-sm text-muted-foreground mb-4">
                    {t("disableTotpDescription")}
                  </p>

                  <div className="space-y-4">
                    <div className="flex gap-2">
                      <Button
                        variant="destructive"
                        className="flex-1"
                        onClick={handleRemove}
                        disabled={remove.isPending}
                      >
                        {remove.isPending && <Loader2 className="size-4 animate-spin" />}
                        {t("disable")}
                      </Button>
                      <Button
                        variant="outline"
                        onClick={() => setShowRemoveDialog(false)}
                        disabled={remove.isPending}
                      >
                        {tc("cancel")}
                      </Button>
                    </div>
                  </div>
                </AnimatedDiv>
              </div>
            )}
          </AnimatePresence>,
          document.body,
        )}
    </SettingsPage>
  );
}

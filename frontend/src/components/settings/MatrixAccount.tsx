"use client";

import { useEffect, useState, type FormEvent, type ReactNode } from "react";
import { CheckCircle2, KeyRound, Loader2, ShieldAlert, ShieldCheck } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/Dialog";
import { Input } from "@/components/ui/input";
import {
  cancelDeviceCode,
  CHAT_DEVICE_LOGIN_KEY,
  startMatrixOAuth,
  useChatCrypto,
  useChatVerification,
  useConnectMatrixPassword,
  useDeviceCodeStatus,
  useDisconnectExternal,
  useDiscoverMatrix,
  useRecoverChat,
  useStartDeviceCode,
  useVerifyAction,
  type VerifyAction,
} from "@/hooks/useChat";
import { translate, useTranslations } from "@/lib/i18n";
import type { ChatDiscovery, ChatExternalAccount, ChatVerification } from "@/types/chat";
import { fieldLabelClass, SettingsBlock, SettingsRow, SettingsSection, StatusBadge } from "./SettingsUi";
import { confirmDialog } from "@/components/shared/ConfirmDialog";

const OUTCOMES = {
  connected: ["oauthConnected", "success"],
  cancelled: ["oauthCancelled", "error"],
  expired: ["oauthExpired", "error"],
  failed: ["oauthFailed", "error"],
} as const;

/** Back from the homeserver's sign-in page: `?chat_connect=<outcome>`; say how it went, then drop it from the URL. */
export function announceChatConnect(): boolean {
  const m = window.location.search.match(/[?&]chat_connect=(\w+)/);
  if (!m) return false;
  const [key, kind] = OUTCOMES[m[1] as keyof typeof OUTCOMES] ?? OUTCOMES.failed;
  const text = translate("settings.chatMatrix")(key);
  if (kind === "success") toast.success(text);
  else toast.error(text);
  history.replaceState(null, "", window.location.pathname + window.location.hash);
  return true;
}

function ModalShell({ title, description, onClose, testId, children }: { title: string; description?: string; onClose: () => void; testId: string; children: ReactNode }) {
  return (
    <Dialog title={title} description={description} onClose={onClose} testId={testId}>
      {children}
    </Dialog>
  );
}

/** The trust wording the design asks for before any sign-in (§9.3). */
export function MatrixTrustNote({ short = false }: { short?: boolean }) {
  const t = useTranslations("settings.chatMatrix");
  return (
    <div role="note" className="space-y-1 rounded-md bg-muted/60 px-3 py-2 text-xs text-muted-foreground" data-testid="matrix-trust">
      <p className="font-medium text-foreground">{t("trustTitle")}</p>
      <p>{short ? t("trustShort") : t("trust")}</p>
    </div>
  );
}

function PasswordForm({ server, discovery, onDone }: { server: string; discovery: ChatDiscovery; onDone: () => void }) {
  const t = useTranslations("settings.chatMatrix");
  const connect = useConnectMatrixPassword();
  const fromId = server.trim().startsWith("@") ? server.trim() : "";
  const [user, setUser] = useState(fromId);
  const [password, setPassword] = useState("");
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!user.trim() || !password) return;
    connect.mutate(
      { homeserver: discovery.homeserver, user: user.trim(), password },
      {
        onSuccess: () => {
          toast.success(t("oauthConnected"));
          onDone();
        },
        onError: (err) => toast.error(t("signInFailed", { error: err.message })),
      },
    );
  };
  return (
    <form onSubmit={submit} className="space-y-3" data-testid="matrix-password-form">
      <div>
        <label className={fieldLabelClass} htmlFor="mx-user">
          {t("user")}
        </label>
        <Input id="mx-user" value={user} autoComplete="username" onChange={(e) => setUser(e.target.value)} />
      </div>
      <div>
        <label className={fieldLabelClass} htmlFor="mx-password">
          {t("password")}
        </label>
        <Input id="mx-password" type="password" value={password} autoComplete="current-password" onChange={(e) => setPassword(e.target.value)} />
        <p className="mt-1 text-xs text-muted-foreground">{t("passwordNote")}</p>
      </div>
      <Button type="submit" disabled={connect.isPending || !user.trim() || !password}>
        {connect.isPending && <Loader2 className="size-4 animate-spin" />}
        {connect.isPending ? t("signingIn") : t("signIn")}
      </Button>
    </form>
  );
}

function DeviceCodeStep({ onDone, onBack }: { onDone: () => void; onBack: () => void }) {
  const t = useTranslations("settings.chatMatrix");
  const status = useDeviceCodeStatus(true);
  const login = status.data;
  useEffect(() => {
    if (login?.status === "connected") {
      toast.success(t("oauthConnected"));
      onDone();
    }
  }, [login?.status, onDone, t]);
  if (!login || login.status === "pending") {
    const link = login?.status === "pending" ? (login.verification_uri_complete ?? login.verification_uri) : null;
    return (
      <div className="space-y-3" data-testid="matrix-device-code">
        <p className="text-sm">{t("codeOpen")}</p>
        {login?.status === "pending" && (
          <>
            <p className="select-all rounded-md bg-muted py-3 text-center font-mono text-2xl tracking-widest" data-testid="matrix-user-code">
              {login.user_code}
            </p>
            {link && (
              <a href={link} target="_blank" rel="noopener noreferrer" className="block text-center text-sm text-primary underline-offset-4 hover:underline">
                {t("openLink")}
              </a>
            )}
          </>
        )}
        <p className="flex items-center justify-center gap-2 text-xs text-muted-foreground">
          <Loader2 className="size-3.5 animate-spin" />
          {t("codeWaiting")}
        </p>
      </div>
    );
  }
  const message =
    login.status === "denied"
      ? t("codeDenied")
      : login.status === "expired"
        ? t("codeExpired")
        : login.status === "failed"
          ? t("signInFailed", { error: login.error })
          : null;
  return (
    <div className="space-y-3">
      {message && <p className="text-sm text-destructive">{message}</p>}
      <Button variant="outline" onClick={onBack}>
        {t("tryAgain")}
      </Button>
    </div>
  );
}

/** Connect a Matrix account: the trust note, the server, then the sign-in it offers. */
export function ConnectMatrixDialog({ onClose }: { onClose: () => void }) {
  const t = useTranslations("settings.chatMatrix");
  const qc = useQueryClient();
  const discover = useDiscoverMatrix();
  const startCode = useStartDeviceCode();
  const [server, setServer] = useState("");
  const [step, setStep] = useState<"server" | "methods" | "code">("server");
  const [redirecting, setRedirecting] = useState(false);
  const d = discover.data;
  const name = d?.server_name ?? d?.homeserver ?? server;

  const find = (e: FormEvent) => {
    e.preventDefault();
    if (!server.trim()) return;
    discover.mutate(server.trim(), { onSuccess: () => setStep("methods") });
  };
  const browser = async () => {
    setRedirecting(true);
    try {
      const { url } = await startMatrixOAuth(d?.homeserver ?? server.trim());
      window.location.assign(url);
    } catch (err) {
      setRedirecting(false);
      toast.error(t("signInFailed", { error: (err as Error).message }));
    }
  };
  const code = () =>
    startCode.mutate(d?.homeserver ?? server.trim(), {
      onSuccess: () => setStep("code"),
      onError: (err) => toast.error(t("signInFailed", { error: err.message })),
    });
  const close = () => {
    if (step === "code") {
      void cancelDeviceCode().catch(() => undefined);
      qc.removeQueries({ queryKey: CHAT_DEVICE_LOGIN_KEY });
    }
    onClose();
  };
  const back = () => {
    qc.removeQueries({ queryKey: CHAT_DEVICE_LOGIN_KEY });
    setStep("server");
  };

  const canBrowser = !!d?.oauth?.registration && d.oauth_redirect;
  const canCode = !!d?.oauth?.registration && !!d.oauth.device_code;

  return (
    <ModalShell title={t("dialogTitle")} onClose={close} testId="matrix-connect-dialog">
      <div className="space-y-4">
        {step === "server" && (
          <>
            <MatrixTrustNote />
            <form onSubmit={find} className="space-y-3">
              <div>
                <label className={fieldLabelClass} htmlFor="mx-server">
                  {t("serverLabel")}
                </label>
                <Input
                  id="mx-server"
                  value={server}
                  autoFocus
                  autoCapitalize="off"
                  spellCheck={false}
                  placeholder="@anna:matrix.org"
                  onChange={(e) => setServer(e.target.value)}
                />
                <p className="mt-1 text-xs text-muted-foreground">{t("serverHint")}</p>
              </div>
              {discover.isError && <p className="text-sm text-destructive">{t("discoverFailed", { error: discover.error.message })}</p>}
              <Button type="submit" disabled={discover.isPending || !server.trim()}>
                {discover.isPending && <Loader2 className="size-4 animate-spin" />}
                {discover.isPending ? t("finding") : t("find")}
              </Button>
            </form>
          </>
        )}
        {step === "methods" && d && (
          <div className="space-y-4" data-testid="matrix-methods">
            <p className="text-sm text-muted-foreground">{t("serverFound", { server: name })}</p>
            {!d.sliding_sync ? (
              <p className="text-sm text-destructive">{t("noSlidingSync", { server: name })}</p>
            ) : (
              <>
                {canBrowser && (
                  <div className="space-y-1">
                    <Button className="w-full" onClick={browser} disabled={redirecting}>
                      {redirecting && <Loader2 className="size-4 animate-spin" />}
                      {t("signInBrowser", { server: name })}
                    </Button>
                    <p className="text-xs text-muted-foreground">{t("signInBrowserHint")}</p>
                  </div>
                )}
                {canCode && (
                  <div className="space-y-1">
                    <Button className="w-full" variant={canBrowser ? "outline" : "default"} onClick={code} disabled={startCode.isPending}>
                      {startCode.isPending && <Loader2 className="size-4 animate-spin" />}
                      {t("signInCode")}
                    </Button>
                    <p className="text-xs text-muted-foreground">{t("signInCodeHint")}</p>
                  </div>
                )}
                {d.password && (
                  <div className="space-y-2">
                    {(canBrowser || canCode) && <p className="text-xs font-medium text-muted-foreground">{t("orPassword")}</p>}
                    <PasswordForm server={server} discovery={d} onDone={onClose} />
                  </div>
                )}
                {!canBrowser && !canCode && !d.password && <p className="text-sm text-destructive">{t("noMethod", { server: name })}</p>}
              </>
            )}
            <Button variant="ghost" size="sm" onClick={back}>
              {t("back")}
            </Button>
          </div>
        )}
        {step === "code" && <DeviceCodeStep onDone={onClose} onBack={back} />}
      </div>
    </ModalShell>
  );
}

function RecoveryDialog({ onClose }: { onClose: () => void }) {
  const t = useTranslations("settings.chatMatrix");
  const recover = useRecoverChat("external");
  const [key, setKey] = useState("");
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!key.trim()) return;
    recover.mutate(key.trim(), {
      onSuccess: () => {
        toast.success(t("recovered"));
        onClose();
      },
    });
  };
  return (
    <ModalShell title={t("recoveryTitle")} description={t("recoveryNote")} onClose={onClose} testId="matrix-recovery-dialog">
      <form onSubmit={submit} className="space-y-3">
        <div>
          <label className={fieldLabelClass} htmlFor="mx-recovery">
            {t("recoveryLabel")}
          </label>
          <Input id="mx-recovery" type="password" autoComplete="off" spellCheck={false} value={key} onChange={(e) => setKey(e.target.value)} />
        </div>
        {recover.isError && <p className="text-sm text-destructive">{t("recoverFailed")}</p>}
        <Button type="submit" disabled={recover.isPending || !key.trim()}>
          {recover.isPending && <Loader2 className="size-4 animate-spin" />}
          {recover.isPending ? t("unlocking") : t("unlock")}
        </Button>
      </form>
    </ModalShell>
  );
}

function VerifyBody({ v, act, busy }: { v: ChatVerification | undefined; act: (a: VerifyAction) => void; busy: boolean }) {
  const t = useTranslations("settings.chatMatrix");
  const phase = v?.phase ?? "waiting";
  const device = v?.other_device?.name || v?.other_device?.device_id;
  switch (phase) {
    case "incoming":
      return (
        <div className="space-y-3">
          <p className="text-sm">{device ? t("verifyIncoming", { device }) : t("verifyIncomingUnknown")}</p>
          <div className="flex gap-2">
            <Button onClick={() => act("accept")} disabled={busy}>
              {t("accept")}
            </Button>
            <Button variant="outline" onClick={() => act("cancel")} disabled={busy}>
              {t("decline")}
            </Button>
          </div>
        </div>
      );
    case "emoji":
      return (
        <div className="space-y-4">
          <p className="text-sm">{t("compareEmoji")}</p>
          <ol className="grid grid-cols-4 gap-2 sm:grid-cols-7" data-testid="matrix-emoji">
            {(v?.emoji ?? []).map((e, i) => (
              <li key={i} className="flex flex-col items-center gap-1 text-center">
                <span className="text-3xl" aria-hidden>
                  {e.symbol}
                </span>
                <span className="text-[10px] leading-tight text-muted-foreground">{e.description}</span>
              </li>
            ))}
          </ol>
          <div className="flex flex-wrap gap-2">
            <Button onClick={() => act("confirm")} disabled={busy}>
              {t("theyMatch")}
            </Button>
            <Button variant="outline" onClick={() => act("mismatch")} disabled={busy}>
              {t("theyDontMatch")}
            </Button>
          </div>
        </div>
      );
    case "confirmed":
      return (
        <p className="flex items-center gap-2 text-sm text-muted-foreground">
          <Loader2 className="size-4 animate-spin" />
          {t("verifyConfirmed")}
        </p>
      );
    case "done":
      return (
        <p className="flex items-center gap-2 text-sm text-green-700 dark:text-green-400" data-testid="matrix-verify-done">
          <CheckCircle2 className="size-4 shrink-0" />
          {t("verifyDone")}
        </p>
      );
    case "cancelled":
      return (
        <div className="space-y-3">
          <p className="text-sm text-destructive">{v?.cancel_reason ? t("verifyCancelledReason", { reason: v.cancel_reason }) : t("verifyCancelled")}</p>
          <Button variant="outline" onClick={() => act("start")} disabled={busy}>
            {t("tryAgain")}
          </Button>
        </div>
      );
    default:
      return (
        <div className="space-y-3">
          <p className="flex items-center gap-2 text-sm">
            <Loader2 className="size-4 shrink-0 animate-spin text-muted-foreground" />
            {t("verifyWaiting")}
          </p>
          <Button variant="outline" onClick={() => act("cancel")} disabled={busy}>
            {t("cancel")}
          </Button>
        </div>
      );
  }
}

/** Emoji verification with another of the user's devices; `start`: Rave asks (else it answers a request). */
function VerifyDialog({ start, onClose }: { start: boolean; onClose: () => void }) {
  const t = useTranslations("settings.chatMatrix");
  const qc = useQueryClient();
  const verification = useChatVerification("external", true, 1000);
  const action = useVerifyAction("external");
  const act = (a: VerifyAction) =>
    action.mutate(a, { onError: (err) => toast.error(t("verifyFailed", { error: err.message })) });
  useEffect(() => {
    if (start) act("start");
    // Once, when the dialog opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const phase = verification.data?.phase;
  useEffect(() => {
    if (phase === "done") void qc.invalidateQueries({ queryKey: ["chat", "crypto"] });
  }, [phase, qc]);
  const close = () => {
    if (phase && !["none", "done", "cancelled"].includes(phase)) act("cancel");
    onClose();
  };
  return (
    <ModalShell title={t("verifyTitle")} onClose={close} testId="matrix-verify-dialog">
      <VerifyBody v={verification.data} act={act} busy={action.isPending} />
    </ModalShell>
  );
}

function Encryption({ account }: { account: ChatExternalAccount }) {
  const t = useTranslations("settings.chatMatrix");
  const crypto = useChatCrypto("external");
  const c = crypto.data;
  // The SDK always trusts its own device locally; what other clients see is
  // whether our cross-signing identity has signed this device.
  const verified = !!c?.device_cross_signed_by_owner;
  // An incoming request from another device: offered here (polled while this page is open).
  const incoming = useChatVerification("external", !verified, 5000);
  const [dialog, setDialog] = useState<"verify" | "answer" | "recover" | null>(null);
  const backupOpen = c?.backup_state === "Enabled" || c?.recovery === "Enabled";
  return (
    <SettingsBlock
      id="setting-chat-matrix-encryption"
      label={t("encryptionTitle")}
      description={account.device_id ? t("deviceId", { device: account.device_id }) : undefined}
    >
      {crypto.isLoading ? (
        <Loader2 className="size-4 animate-spin text-muted-foreground" />
      ) : c ? (
        <div className="space-y-3" data-testid="matrix-encryption">
          <div className="flex flex-wrap items-center gap-2">
            {verified ? (
              <StatusBadge tone="ok">
                <ShieldCheck className="mr-1 size-3.5" />
                {t("deviceVerified")}
              </StatusBadge>
            ) : (
              <StatusBadge tone="warn">
                <ShieldAlert className="mr-1 size-3.5" />
                {t("deviceNotVerified")}
              </StatusBadge>
            )}
            <StatusBadge tone={backupOpen ? "ok" : "muted"}>{backupOpen ? t("backupOn") : t("backupOff")}</StatusBadge>
          </div>
          {!c.identity ? (
            <p className="text-xs text-muted-foreground">{t("noIdentity")}</p>
          ) : (
            !verified && <p className="text-xs text-muted-foreground">{t("notVerifiedHint")}</p>
          )}
          {incoming.data?.phase === "incoming" && !dialog && (
            <div className="flex flex-wrap items-center gap-2 rounded-md bg-amber-500/10 px-3 py-2 text-xs" data-testid="matrix-incoming">
              <span className="flex-1">{t("incomingBanner")}</span>
              <Button size="sm" onClick={() => setDialog("answer")}>
                {t("review")}
              </Button>
            </div>
          )}
          <div className="flex flex-wrap gap-2">
            {c.identity && !verified && (
              <Button size="sm" onClick={() => setDialog("verify")}>
                {t("verify")}
              </Button>
            )}
            {c.identity && (!verified || !backupOpen) && (
              <Button size="sm" variant="outline" onClick={() => setDialog("recover")}>
                <KeyRound className="size-4" />
                {t("enterRecovery")}
              </Button>
            )}
          </div>
        </div>
      ) : null}
      {(dialog === "verify" || dialog === "answer") && <VerifyDialog start={dialog === "verify"} onClose={() => setDialog(null)} />}
      {dialog === "recover" && <RecoveryDialog onClose={() => setDialog(null)} />}
    </SettingsBlock>
  );
}

/** Settings → Chat → Your Matrix account: connect, the account and its encryption, disconnect. */
export function MatrixAccountSection({ account }: { account: ChatExternalAccount | null }) {
  const t = useTranslations("settings.chatMatrix");
  const disconnect = useDisconnectExternal();
  const [connecting, setConnecting] = useState(false);
  const server = account?.server_name ?? account?.homeserver ?? "";

  const doDisconnect = async () => {
    if (!account || !(await confirmDialog({ message: t("confirmDisconnect", { userId: account.user_id ?? "" }), confirmLabel: t("disconnect"), destructive: true }))) return;
    disconnect.mutate(undefined, {
      onSuccess: () => toast.success(t("disconnected")),
      onError: (err) => toast.error(t("disconnectFailed", { error: err.message })),
    });
  };

  return (
    <SettingsSection id="setting-chat-matrix" title={t("title")} description={t("description")}>
      {account ? (
        <>
          <SettingsRow label={t("connectedAs", { userId: account.user_id ?? "" })} description={t("trustShort")}>
            <Button variant="outline" size="sm" onClick={() => void doDisconnect()} disabled={disconnect.isPending}>
              {t("disconnect")}
            </Button>
          </SettingsRow>
          {account.token_rejected && (
            <p className="p-4 text-sm text-destructive" data-testid="matrix-reconnect">
              {t("reconnectNeeded", { server })}
            </p>
          )}
          <Encryption account={account} />
        </>
      ) : (
        <SettingsBlock>
          <MatrixTrustNote />
          <div>
            <Button size="sm" onClick={() => setConnecting(true)} data-testid="matrix-connect">
              {t("connect")}
            </Button>
          </div>
        </SettingsBlock>
      )}
      {connecting && <ConnectMatrixDialog onClose={() => setConnecting(false)} />}
    </SettingsSection>
  );
}

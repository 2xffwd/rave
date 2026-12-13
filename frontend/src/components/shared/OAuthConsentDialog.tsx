"use client";

import { useEffect, useState } from "react";
import { Dialog } from "radix-ui";
import { AlertTriangle, Bot, Loader2, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { CheckRow } from "@/components/settings/SettingsUi";
import { ReauthPrompt } from "@/components/settings/ReauthDialog";
import { MCP_SCOPES, SCOPE_KEYS, type McpScope } from "@/hooks/useAppTokens";
import { reauthenticateSecurity, useConsentReauthStore, withReauth } from "@/hooks/useReauth";
import { apiGet, apiPost } from "@/lib/api";
import { ApiRequestError, errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { clearPendingAuthorize, framed, pendingAuthorize, stashAuthorizeFromLocation } from "@/lib/oauthAuthorize";

/** What the server says about an app's authorization request (`GET /api/oauth/consent`). */
export interface ConsentInfo {
  /** The name the app registered itself with: anyone can choose any name. */
  client_name: string;
  client_id: string;
  redirect_uri: string;
  /** Where the browser goes after the answer: scheme, host and port, an international name decoded. */
  redirect_origin: string;
  /** The same as sent over the network (punycode). */
  redirect_origin_ascii: string;
  /** The host has non-ASCII letters, which can pass for others (a Cyrillic а for a Latin a). */
  redirect_idn: boolean;
  /** The account the app gets. */
  account: string;
  /** The scopes the app asked for (that this user can have); ticked only those an earlier connection of this app had, never sending. */
  scopes: { scope: McpScope; checked: boolean }[];
  /** The user connected this app before (and still has it): allowing replaces that connection. */
  reconnect: boolean;
}

const SEND_SCOPES: McpScope[] = ["mail.send", "chat.send"];

/**
 * The consent dialog for an app connecting with OAuth (claude.ai connectors,
 * see lib/oauthAuthorize): which app (by the name it gave itself), as whom,
 * the address it goes back to (in full, flagged when it has letters that
 * can pass for others), whether the user connected it before, and what it
 * may do. Nothing is ticked for an app never connected, sending never;
 * sending needs the password again. Allow and Deny send the browser back to
 * the app. Never shown inside a frame. Mounted once on the mail page.
 */
export function OAuthConsentDialog() {
  const [request, setRequest] = useState<string | null>(null);

  useEffect(() => {
    // The layout stashes it too, but this page's effects run first.
    stashAuthorizeFromLocation();
    const pending = pendingAuthorize();
    if (pending === null) return;
    if (framed()) {
      clearPendingAuthorize();
      return;
    }
    setRequest(pending); // eslint-disable-line react-hooks/set-state-in-effect -- session storage is only readable after hydration
  }, []);

  if (request === null) return null;
  return (
    <ConsentForm
      request={request}
      onClose={() => {
        clearPendingAuthorize();
        setRequest(null);
      }}
    />
  );
}

function ConsentForm({ request, onClose }: { request: string; onClose: () => void }) {
  const t = useTranslations("oauthConsent");
  const ta = useTranslations("settings.agents");
  const ts = useTranslations("settings.agents.scopes");
  const [info, setInfo] = useState<ConsentInfo | null>(null);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [scopes, setScopes] = useState<McpScope[]>([]);
  const [busy, setBusy] = useState(false);
  const [answerError, setAnswerError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    apiGet<ConsentInfo>(`/oauth/consent?${new URLSearchParams({ request }).toString()}`)
      .then((data) => {
        if (cancelled) return;
        setInfo(data);
        setScopes(data.scopes.filter((s) => s.checked).map((s) => s.scope));
      })
      .catch((err) => !cancelled && setLoadError(errorMessage(err)));
    return () => {
      cancelled = true;
    };
  }, [request]);

  const toggle = (s: McpScope) => setScopes((cur) => (cur.includes(s) ? cur.filter((x) => x !== s) : [...cur, s]));

  const answer = async (approve: boolean) => {
    setBusy(true);
    setAnswerError(null);
    try {
      const ordered = MCP_SCOPES.filter((s) => scopes.includes(s));
      // Sending asks for the password again (REAUTH_REQUIRED), then answers once more.
      const res = await withReauth(useConsentReauthStore, () =>
        apiPost<{ redirect: string }>("/oauth/consent", { request, approve, scopes: approve ? ordered : [] }),
      );
      clearPendingAuthorize();
      window.location.assign(res.redirect);
    } catch (err) {
      // The password prompt was closed: stay on the dialog, nothing to say.
      if (!(err instanceof ApiRequestError && err.code === "REAUTH_REQUIRED")) setAnswerError(errorMessage(err));
      setBusy(false);
    }
  };

  const reauthOpen = useConsentReauthStore((s) => s.pending !== null);
  if (reauthOpen) {
    // Instead of the dialog (a modal dialog would keep the prompt from being used).
    return (
      <ReauthPrompt
        store={useConsentReauthStore}
        reauthenticate={reauthenticateSecurity}
        title={t("reauthTitle")}
        description={t("reauthDescription")}
        idPrefix="oauth-consent-reauth"
      />
    );
  }

  const client = info?.client_name ?? "";
  const sending = scopes.some((s) => SEND_SCOPES.includes(s));
  return (
    <Dialog.Root open onOpenChange={(o) => !o && !busy && onClose()}>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-50 bg-black/50 backdrop-blur-sm" />
        <Dialog.Content
          data-testid="oauth-consent"
          onOpenAutoFocus={(e) => e.preventDefault()}
          className="fixed left-1/2 top-1/2 z-50 max-h-[90vh] w-[calc(100%-2rem)] max-w-md -translate-x-1/2 -translate-y-1/2 overflow-y-auto rounded-xl border border-border bg-background p-6 shadow-2xl"
        >
          <Dialog.Close asChild>
            <button
              type="button"
              aria-label={t("close")}
              className="absolute right-4 top-4 rounded-md p-1 text-muted-foreground transition-colors hover:text-foreground"
            >
              <X className="size-4" />
            </button>
          </Dialog.Close>
          {loadError ? (
            <>
              <Dialog.Title className="mb-2 pr-6 text-lg font-semibold">{t("invalidTitle")}</Dialog.Title>
              <Dialog.Description role="alert" className="rounded-md bg-destructive/10 px-4 py-3 text-sm text-destructive">
                {t("invalid", { error: loadError })}
              </Dialog.Description>
              <div className="mt-4 flex justify-end">
                <Button variant="outline" onClick={onClose}>
                  {t("close")}
                </Button>
              </div>
            </>
          ) : !info ? (
            <>
              <Dialog.Title className="sr-only">{t("loading")}</Dialog.Title>
              <Dialog.Description className="flex items-center gap-2 text-sm text-muted-foreground">
                <Loader2 className="size-4 animate-spin" />
                {t("loading")}
              </Dialog.Description>
            </>
          ) : (
            <>
              <div className="mb-3 flex items-center gap-3 pr-6">
                <div className="rounded-md bg-muted p-1.5 text-muted-foreground">
                  <Bot className="size-5" />
                </div>
                <Dialog.Title className="text-lg font-semibold" data-testid="oauth-consent-title">
                  {t("title", { client })}
                </Dialog.Title>
              </div>
              <Dialog.Description className="space-y-2 text-sm">
                <span className="block text-xs text-muted-foreground" data-testid="oauth-consent-self-named">
                  {t("selfNamed", { client })}
                </span>
                <span className="block">{t("intro", { client, account: info.account })}</span>
              </Dialog.Description>
              {!info.reconnect && (
                <p className="mt-3 rounded-md border border-amber-500/40 px-3 py-2 text-xs" data-testid="oauth-consent-new">
                  <span className="mr-1 font-semibold">{t("notSeenBefore")}</span>
                  {t("notSeenBeforeHint")}
                </p>
              )}
              <div className="mt-3 rounded-md bg-muted px-3 py-2">
                <span className="block text-xs text-muted-foreground">{t("returnsTo")}</span>
                <span className="block break-all font-mono text-sm font-semibold" data-testid="oauth-consent-origin">
                  {info.redirect_origin}
                </span>
                {info.redirect_idn && (
                  <span role="alert" className="mt-1 flex items-start gap-2 text-xs text-destructive" data-testid="oauth-consent-idn">
                    <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
                    {t("idnWarning", { ascii: info.redirect_origin_ascii })}
                  </span>
                )}
              </div>
              <p role="note" className="mt-3 flex items-start gap-2 rounded-md bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-400">
                <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
                {t("onlyIfYou")}
              </p>
              {info.reconnect && <p className="mt-2 text-xs text-muted-foreground">{t("reconnect")}</p>}
              <fieldset className="mt-4">
                <legend className="text-sm font-medium">{t("scopesLabel")}</legend>
                <div className="mt-1">
                  {info.scopes.map(({ scope }) => (
                    <CheckRow key={scope} checked={scopes.includes(scope)} onChange={() => toggle(scope)}>
                      <span className="block">{ts(SCOPE_KEYS[scope])}</span>
                      <span className="block text-xs text-muted-foreground">{ts(`${SCOPE_KEYS[scope]}Hint`)}</span>
                    </CheckRow>
                  ))}
                </div>
              </fieldset>
              {scopes.includes("mail.send") && (
                <p role="alert" className="mt-2 flex items-start gap-2 rounded-md bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-400">
                  <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
                  {ta("sendWarning")}
                </p>
              )}
              {scopes.includes("chat.send") && (
                <p role="alert" className="mt-2 flex items-start gap-2 rounded-md bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-400">
                  <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
                  {ta("chatSendWarning")}
                </p>
              )}
              {sending && <p className="mt-2 text-xs text-muted-foreground">{t("sendNeedsPassword")}</p>}
              {scopes.length === 0 && <p className="mt-2 text-xs text-muted-foreground">{ta("noScope")}</p>}
              <p className="mt-3 text-xs text-muted-foreground">{t("manage")}</p>
              {answerError && (
                <p role="alert" className="mt-3 rounded-md bg-destructive/10 px-4 py-3 text-sm text-destructive">
                  {t("failed", { error: answerError })}
                </p>
              )}
              <div className="mt-5 flex justify-end gap-3">
                <Button variant="outline" disabled={busy} onClick={() => void answer(false)}>
                  {t("deny")}
                </Button>
                <Button disabled={busy || scopes.length === 0} onClick={() => void answer(true)}>
                  {t("allow")}
                </Button>
              </div>
            </>
          )}
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

"use client";

import { useEffect, useState } from "react";
import { Dialog } from "radix-ui";
import { AlertTriangle, Bot, Loader2, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { CheckRow } from "@/components/settings/SettingsUi";
import { MCP_SCOPES, SCOPE_KEYS, type McpScope } from "@/hooks/useAppTokens";
import { apiGet, apiPost } from "@/lib/api";
import { errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { clearPendingAuthorize, framed, pendingAuthorize, stashAuthorizeFromLocation } from "@/lib/oauthAuthorize";

/** What the server says about an app's authorization request (`GET /api/oauth/consent`). */
export interface ConsentInfo {
  client_name: string;
  client_id: string;
  redirect_uri: string;
  /** Where the browser goes back to after the answer. */
  redirect_host: string;
  /** The account the app gets. */
  account: string;
  /** The scopes the app asked for (that this user can have), ticked as for a new agent token. */
  scopes: { scope: McpScope; checked: boolean }[];
  /** The app is connected already: allowing replaces that connection. */
  reconnect: boolean;
}

/**
 * The consent dialog for an app connecting with OAuth (claude.ai connectors,
 * see lib/oauthAuthorize): which app, as whom, where it goes back to, and
 * what it may do. The user unticks what it should not; sending is never
 * ticked by itself. Allow and Deny send the browser back to the app. Never
 * shown inside a frame. Mounted once on the mail page.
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
      const res = await apiPost<{ redirect: string }>("/oauth/consent", { request, approve, scopes: approve ? ordered : [] });
      clearPendingAuthorize();
      window.location.assign(res.redirect);
    } catch (err) {
      setAnswerError(errorMessage(err));
      setBusy(false);
    }
  };

  const client = info?.client_name ?? "";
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
                <span className="block">{t("intro", { client, account: info.account })}</span>
                <span className="block text-muted-foreground" data-testid="oauth-consent-host">
                  {t("returnsTo", { host: info.redirect_host })}
                </span>
              </Dialog.Description>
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
              {scopes.length === 0 && <p className="mt-2 text-xs text-destructive">{ta("noScope")}</p>}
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

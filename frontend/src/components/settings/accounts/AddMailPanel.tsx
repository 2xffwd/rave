"use client";

import { useState } from "react";
import { Check, Loader2 } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { useOAuthStart, useSaveFetchAccount } from "@/hooks/useFetchAccounts";
import { errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { CheckRow } from "../SettingsUi";
import { ExistingMailChoice, type ExistingMail } from "./ExistingMailChoice";
import type { AccountsContext, ConnectedAccount } from "./model";
import { DEFAULT_PORT, ServerFields, type ServerState } from "./SignInForm";
import { ProviderIcon } from "./ProviderIcon";

/**
 * Mail for a Google account that so far only has its calendar here: the same
 * choices as when adding an account (spam, existing mail, how to sign in)
 * before anything is connected.
 */
export function AddMailPanel({ account, ctx, onCancel }: { account: ConnectedAccount; ctx: AccountsContext; onCancel: () => void }) {
  const t = useTranslations("settings.accounts");
  const to = useTranslations("settings.otherAccounts");
  const tc = useTranslations("common");
  const ti = useTranslations("settings.accounts.import");
  const oauthStart = useOAuthStart();
  const save = useSaveFetchAccount();
  const canOauth = ctx.oauth.includes("google");
  const [fetchSpam, setFetchSpam] = useState(true);
  const [existing, setExisting] = useState<ExistingMail>("days");
  const [backfillDays, setBackfillDays] = useState("2");
  const [usePassword, setUsePassword] = useState(!canOauth);
  const [server, setServer] = useState<ServerState>({ host: "imap.gmail.com", port: "993", security: "tls", username: account.email, password: "" });
  const [error, setError] = useState<string | null>(null);
  const days = Math.max(1, Math.min(365, parseInt(backfillDays, 10) || 2));
  const busy = oauthStart.isPending || save.isPending;

  const options = {
    name: account.email,
    fetch_spam: fetchSpam,
    apply_filters: true,
    cleanup_days: null,
    backfill_days: existing === "days" ? days : null,
    import_whole: existing === "all",
  };

  const signIn = () => {
    setError(null);
    oauthStart.mutate(
      // Sending through the account is on by default, as when adding an account.
      { provider: "google", options: { ...options, login_hint: account.email, calendar: true, send: ctx.identitySmtp } },
      { onError: (e) => setError(errorMessage(e)) },
    );
  };

  const addWithPassword = () => {
    setError(null);
    save.mutate(
      {
        input: {
          ...options,
          enabled: true,
          deliver_folder: null,
          send: ctx.identitySmtp,
          host: server.host.trim(),
          port: parseInt(server.port, 10) || DEFAULT_PORT[server.security],
          security: server.security,
          username: server.username.trim(),
          password: server.password,
        },
      },
      {
        onSuccess: (created) => {
          toast.success(existing === "all" ? ti("addedOffered") : to("added"));
          if (created.send_error) toast.error(t("sendNotOn", { reason: created.send_error.message }));
          onCancel();
        },
        onError: (e) => setError(errorMessage(e)),
      },
    );
  };

  return (
    <div className="space-y-3" data-testid="add-mail-panel">
      <div className="divide-y divide-border rounded-md border border-border bg-background px-3">
        <CheckRow checked={fetchSpam} onChange={() => setFetchSpam(!fetchSpam)}>
          {to("fetchSpam")}
        </CheckRow>
        <ExistingMailChoice
          idPrefix={`add-mail-${account.email}`}
          value={existing}
          onChange={setExisting}
          days={backfillDays}
          onDays={setBackfillDays}
        />
      </div>

      {usePassword ? (
        <div className="space-y-3">
          <p className="text-xs text-amber-700 dark:text-amber-400">{to("hintAppPasswordGoogle")}</p>
          <ServerFields idPrefix={`add-mail-${account.email}`} value={server} onChange={(p) => setServer((s) => ({ ...s, ...p }))} allowPlain={ctx.allowPlain} />
          <div className="flex flex-wrap items-center gap-2">
            <Button type="button" onClick={addWithPassword} disabled={busy || !server.host.trim() || !server.username.trim() || !server.password}>
              {save.isPending ? <Loader2 className="size-4 animate-spin" /> : <Check className="size-4" />}
              {t("mailConnect")}
            </Button>
            {canOauth && (
              <button type="button" className="text-xs text-muted-foreground underline underline-offset-2 hover:text-foreground" onClick={() => setUsePassword(false)}>
                {to("signInWith", { provider: "Google" })}
              </button>
            )}
          </div>
        </div>
      ) : (
        <div className="flex flex-wrap items-center gap-3">
          <Button type="button" onClick={signIn} disabled={busy}>
            {oauthStart.isPending ? <Loader2 className="size-4 animate-spin" /> : <ProviderIcon provider="google" className="size-5 border-0 bg-transparent" />}
            {to("signInWith", { provider: "Google" })}
          </Button>
          <Button type="button" variant="outline" onClick={() => setUsePassword(true)}>
            {t("usePassword")}
          </Button>
        </div>
      )}

      {error && (
        <p className="text-sm text-destructive" role="alert">
          {error}
        </p>
      )}
      <Button type="button" variant="ghost" size="sm" onClick={onCancel}>
        {tc("cancel")}
      </Button>
    </div>
  );
}

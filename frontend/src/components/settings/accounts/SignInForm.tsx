"use client";

import { useState } from "react";
import { Check, Loader2 } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import {
  useFetchAccounts,
  useOAuthStart,
  useSaveFetchAccount,
  useTestFetchAccount,
  type FetchAccount,
  type FetchSecurity,
  type FetchTestResult,
} from "@/hooks/useFetchAccounts";
import { errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { fieldLabelClass, inputClass, selectClass } from "../SettingsUi";
import { accountInput, googlePasswordRefused, nameTaken, type AccountsContext } from "./model";

export const PROVIDER_NAME: Record<string, string> = { google: "Google", microsoft: "Microsoft" };
export const DEFAULT_PORT: Record<FetchSecurity, number> = { tls: 993, starttls: 143, plain: 143 };

export interface ServerState {
  host: string;
  port: string;
  security: FetchSecurity;
  username: string;
  password: string;
}

/** IMAP server, port, security, username and password. */
export function ServerFields({
  value,
  onChange,
  allowPlain,
  passwordPlaceholder,
  idPrefix,
}: {
  value: ServerState;
  onChange: (patch: Partial<ServerState>) => void;
  allowPlain: boolean;
  passwordPlaceholder?: string;
  idPrefix: string;
}) {
  const t = useTranslations("settings.otherAccounts");
  return (
    <div className="grid gap-4 sm:grid-cols-2">
      <div>
        <label htmlFor={`${idPrefix}-username`} className={fieldLabelClass}>{t("username")}</label>
        <input id={`${idPrefix}-username`} autoComplete="off" value={value.username} onChange={(e) => onChange({ username: e.target.value })} className={inputClass} />
      </div>
      <div>
        <label htmlFor={`${idPrefix}-host`} className={fieldLabelClass}>{t("host")}</label>
        <input id={`${idPrefix}-host`} autoComplete="off" value={value.host} onChange={(e) => onChange({ host: e.target.value })} className={inputClass} placeholder="imap.example.com" />
      </div>
      <div className="flex gap-2 sm:col-span-2">
        <div className="w-24">
          <label htmlFor={`${idPrefix}-port`} className={fieldLabelClass}>{t("port")}</label>
          <input id={`${idPrefix}-port`} inputMode="numeric" value={value.port} onChange={(e) => onChange({ port: e.target.value.replace(/\D/g, "") })} className={inputClass} />
        </div>
        <div className="min-w-0 flex-1">
          <label htmlFor={`${idPrefix}-security`} className={fieldLabelClass}>{t("security")}</label>
          <select
            id={`${idPrefix}-security`}
            value={value.security}
            onChange={(e) => {
              const security = e.target.value as FetchSecurity;
              onChange({ security, port: String(DEFAULT_PORT[security]) });
            }}
            className={`${selectClass} w-full py-2`}
          >
            <option value="tls">{t("securityTls")}</option>
            <option value="starttls">{t("securityStarttls")}</option>
            {(allowPlain || value.security === "plain") && <option value="plain">{t("securityPlain")}</option>}
          </select>
        </div>
      </div>
      <div className="sm:col-span-2">
        <label htmlFor={`${idPrefix}-password`} className={fieldLabelClass}>{t("password")}</label>
        <input
          id={`${idPrefix}-password`}
          type="password"
          autoComplete="new-password"
          value={value.password}
          onChange={(e) => onChange({ password: e.target.value })}
          className={inputClass}
          placeholder={passwordPlaceholder}
        />
        <p className="mt-1 text-xs text-muted-foreground">{t("passwordHint")}</p>
      </div>
    </div>
  );
}

/** A saved account's name and sign-in: server and password, or the provider's sign-in again. */
export function SignInForm({ account, ctx, onDone }: { account: FetchAccount; ctx: AccountsContext; onDone: () => void }) {
  const t = useTranslations("settings.otherAccounts");
  const ta = useTranslations("settings.accounts");
  const tc = useTranslations("common");
  const viaOauth = account.auth !== "password";
  const [name, setName] = useState(account.name);
  const [server, setServer] = useState<ServerState>({
    host: account.host,
    port: String(account.port),
    security: account.security,
    username: account.username,
    password: "",
  });
  const [tested, setTested] = useState<FetchTestResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [googleRefused, setGoogleRefused] = useState(false);
  const save = useSaveFetchAccount();
  const test = useTestFetchAccount();
  const oauthStart = useOAuthStart();

  const input = () =>
    accountInput(account, {
      name: name.trim(),
      ...(viaOauth
        ? {}
        : {
            host: server.host.trim(),
            port: parseInt(server.port, 10) || DEFAULT_PORT[server.security],
            security: server.security,
            username: server.username.trim(),
            password: server.password || undefined,
          }),
    });

  /** The error to show; Google refusing the password also gets the app-password hint. */
  const failed = (e: unknown) => {
    setError(errorMessage(e));
    setGoogleRefused(!viaOauth && googlePasswordRefused(e, server.host));
  };

  const others = (useFetchAccounts({ poll: false }).data?.accounts ?? []).filter((a) => a.id !== account.id);

  const submit = () => {
    if (nameTaken(name, others)) {
      setError(ta("nameTaken"));
      setGoogleRefused(false);
      return;
    }
    save.mutate(
      { id: account.id, input: input() },
      {
        onSuccess: () => {
          toast.success(t("saved"));
          onDone();
        },
        onError: failed,
      },
    );
  };

  return (
    <div className="space-y-4" data-testid="sign-in-form">
      <div>
        <label htmlFor={`account-name-${account.id}`} className={fieldLabelClass}>{t("name")}</label>
        <input id={`account-name-${account.id}`} value={name} onChange={(e) => setName(e.target.value)} className={inputClass} placeholder={t("namePlaceholder")} />
      </div>
      {viaOauth ? (
        <div className="flex flex-wrap items-center gap-3">
          <p className="min-w-0 flex-1 text-sm text-muted-foreground">
            {ta("signedInWith", { provider: PROVIDER_NAME[account.auth] ?? account.auth, user: account.username })}
          </p>
          {ctx.oauth.includes(account.auth) && (
            <Button
              type="button"
              variant="outline"
              size="sm"
              disabled={oauthStart.isPending}
              onClick={() =>
                oauthStart.mutate(
                  {
                    provider: account.auth,
                    options: { name: account.name, fetch_spam: account.fetch_spam, apply_filters: account.apply_filters, cleanup_days: account.cleanup_days, backfill_days: null, login_hint: account.username },
                  },
                  { onError: (e) => setError(errorMessage(e)) },
                )
              }
            >
              {ta("signInAgain")}
            </Button>
          )}
        </div>
      ) : (
        <ServerFields
          idPrefix={`account-${account.id}`}
          value={server}
          onChange={(p) => {
            setServer((s) => ({ ...s, ...p }));
            setTested(null);
            setError(null);
            setGoogleRefused(false);
          }}
          allowPlain={ctx.allowPlain}
          passwordPlaceholder={t("passwordKeep")}
        />
      )}
      {tested && (
        <p className="flex items-center gap-1.5 text-sm text-green-700 dark:text-green-400" role="status">
          <Check className="size-4" />
          {t("testOk", { folders: tested.folders })}
          {tested.spam_folder && ` ${t("testSpam", { folder: tested.spam_folder })}`}
        </p>
      )}
      {error && (
        <p className="text-sm text-destructive" role="alert">
          {error}
        </p>
      )}
      {error && googleRefused && <p className="text-xs text-amber-700 dark:text-amber-400">{t("hintAppPasswordGoogle")}</p>}
      <div className="flex flex-wrap items-center gap-2">
        <Button
          type="button"
          variant="outline"
          onClick={() => test.mutate({ ...input(), id: account.id }, { onSuccess: setTested, onError: failed })}
          disabled={test.isPending}
        >
          {test.isPending && <Loader2 className="size-4 animate-spin" />}
          {t("test")}
        </Button>
        <Button type="button" onClick={submit} disabled={save.isPending || !name.trim()}>
          {save.isPending ? <Loader2 className="size-4 animate-spin" /> : <Check className="size-4" />}
          {tc("save")}
        </Button>
        <Button type="button" variant="ghost" onClick={onDone}>
          {tc("cancel")}
        </Button>
      </div>
    </div>
  );
}

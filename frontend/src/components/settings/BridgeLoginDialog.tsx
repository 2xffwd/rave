"use client";

import { useEffect, useRef, useState, useSyncExternalStore, type FormEvent } from "react";
import QRCode from "react-qr-code";
import { AlertTriangle, Check, CheckCircle2, Circle, ExternalLink, Loader2, Smartphone } from "lucide-react";
import { useQueryClient } from "@tanstack/react-query";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/Dialog";
import { Input } from "@/components/ui/input";
import {
  bridgeLoginKey,
  cancelBridgeLogin,
  CHAT_BRIDGES_KEY,
  loginIsOver,
  useBridgeLoginInput,
  useBridgeLoginStatus,
  useStartBridgeLogin,
} from "@/hooks/useChat";
import { fieldLabel, fieldsFromPaste, fieldValueFor, fieldValueOk, stepValues } from "@/lib/bridgeCookies";
import { appCapabilities, isNativeApp, startBridgeLogin, subscribeAppCapabilities } from "@/lib/nativeBridge";
import { useIsMobile } from "@/hooks/useIsMobile";
import { networkName } from "@/lib/chat";
import { useTranslations } from "@/lib/i18n";
import type { BridgeCookiesParams, BridgeInputAttachment, BridgeInputField, BridgeStep, ChatBridge } from "@/types/chat";
import { NetworkIcon } from "@/components/chat/NetworkIcon";
import {
  COOKIE_HINTS,
  cookiesHost,
  cookiesUrl,
  fieldDefault,
  FLOW_NOTES,
  loginFlows,
  NO_APP_SIGN_IN,
  PHONE_NETWORKS,
  SLACK_API_FILTER,
  knownIssueUrl,
  splitFlows,
  UNOFFICIAL_NETWORKS,
} from "./bridgeNetworks";
import { fieldLabelClass, inputClass } from "./SettingsUi";

export function WhatsAppWarning() {
  const t = useTranslations("settings.chat");
  return (
    <p role="note" className="flex gap-2 rounded-md bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-400">
      <AlertTriangle className="mt-px size-3.5 shrink-0" aria-hidden />
      {t("whatsappWarning")}
    </p>
  );
}

/** The warning for networks that forbid third-party clients, if any. */
export function NetworkWarning({ network }: { network: string }) {
  const t = useTranslations("settings.chat");
  if (network === "whatsapp") return <WhatsAppWarning />;
  if (!UNOFFICIAL_NETWORKS.has(network)) return null;
  return (
    <p role="note" className="flex gap-2 rounded-md bg-amber-500/10 px-3 py-2 text-xs text-amber-700 dark:text-amber-400">
      <AlertTriangle className="mt-px size-3.5 shrink-0" aria-hidden />
      {t("unofficialWarning", { network: networkName(network) })}
    </p>
  );
}

/**
 * "Beta" next to a network with a known problem (bridgeNetworks.ts,
 * KNOWN_ISSUES), linking to its GitHub issue; nothing for the others.
 */
export function NetworkBetaBadge({ network }: { network: string }) {
  const t = useTranslations("settings.chat");
  const url = knownIssueUrl(network);
  if (!url) return null;
  return (
    <a
      href={url}
      target="_blank"
      rel="noopener noreferrer"
      title={t("knownIssue")}
      aria-label={`${t("networkBeta")}. ${t("knownIssue")}`}
      className="shrink-0 rounded-full bg-amber-500 px-1.5 py-px text-[10px] font-semibold uppercase leading-4 tracking-wide text-black hover:bg-amber-400"
      data-testid="network-beta-badge"
      data-network={network}
    >
      {t("networkBeta")}
    </a>
  );
}

function fieldMatches(field: { pattern?: string }, value: string): boolean {
  if (!field.pattern) return true;
  try {
    return new RegExp(`^(?:${field.pattern})$`).test(value);
  } catch {
    return true;
  }
}

const INPUT_TYPES: Record<string, string> = {
  phone_number: "tel",
  email: "email",
  password: "password",
  url: "url",
};

const AUTOCOMPLETE: Record<string, string> = {
  phone_number: "tel",
  email: "email",
  username: "username",
  password: "current-password",
  "2fa_code": "one-time-code",
};

/** Images shown with an input step (a captcha, say): base64 images only. */
function Attachments({ items }: { items: BridgeInputAttachment[] }) {
  const images = items.filter((a) => a.content && /^image\/(png|jpeg|gif|webp)$/.test(a.info?.mimetype ?? ""));
  if (images.length === 0) return null;
  return (
    <div className="flex flex-wrap justify-center gap-2">
      {images.map((a, i) => (
        // eslint-disable-next-line @next/next/no-img-element -- a data: URL from the bridge, not a page asset
        <img key={i} alt={a.filename ?? ""} src={`data:${a.info?.mimetype};base64,${a.content}`} className="max-h-40 rounded border border-border" />
      ))}
    </div>
  );
}

function InputStep({
  fields,
  network,
  busy,
  onSubmit,
}: {
  fields: BridgeInputField[];
  network: string;
  busy: boolean;
  onSubmit: (v: Record<string, string>) => void;
}) {
  const t = useTranslations("settings.chat");
  const [values, setValues] = useState<Record<string, string>>(() =>
    Object.fromEntries(fields.map((f) => [f.id, f.default_value || fieldDefault(network, f.id) || (f.type === "select" ? (f.options?.[0] ?? "") : "")])),
  );
  const [tried, setTried] = useState(false);
  const invalid = (f: BridgeInputField, v: string) => (v ? !fieldMatches(f, v) : !f.optional);
  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTried(true);
    // Passwords as typed; everything else trimmed.
    const clean = Object.fromEntries(fields.map((f) => [f.id, f.type === "password" ? (values[f.id] ?? "") : (values[f.id] ?? "").trim()]));
    if (fields.some((f) => invalid(f, clean[f.id]))) return;
    onSubmit(clean);
  };
  return (
    <form onSubmit={submit} className="space-y-3" data-testid="bridge-input-step">
      {fields.map((f, i) => {
        const value = values[f.id] ?? "";
        const bad = tried && invalid(f, f.type === "password" ? value : value.trim());
        const id = `bridge-field-${f.id}`;
        const label = f.type === "phone_number" ? t("phoneNumber") : f.name || f.id;
        return (
          <div key={f.id}>
            <label htmlFor={id} className={fieldLabelClass}>
              {label}
              {f.optional && <span className="font-normal"> {t("optional")}</span>}
            </label>
            {f.type === "select" && f.options?.length ? (
              <select
                id={id}
                className={inputClass}
                value={value}
                onChange={(e) => setValues((v) => ({ ...v, [f.id]: e.target.value }))}
              >
                {f.options.map((o) => (
                  <option key={o} value={o}>
                    {o}
                  </option>
                ))}
              </select>
            ) : (
              <Input
                id={id}
                autoFocus={i === 0}
                type={INPUT_TYPES[f.type] ?? "text"}
                inputMode={f.type === "phone_number" ? "tel" : f.type === "2fa_code" ? "numeric" : undefined}
                autoComplete={AUTOCOMPLETE[f.type] ?? "off"}
                spellCheck={false}
                placeholder={f.type === "phone_number" ? "+46 70 123 45 67" : undefined}
                value={value}
                aria-invalid={bad || undefined}
                onChange={(e) => setValues((v) => ({ ...v, [f.id]: e.target.value }))}
              />
            )}
            {f.type === "phone_number" ? (
              <p className="mt-1 text-xs text-muted-foreground">{t("phoneNumberHint")}</p>
            ) : (
              f.description && <p className="mt-1 text-xs text-muted-foreground">{f.description}</p>
            )}
            {bad && <p className="mt-1 text-xs text-destructive">{t("invalidValue")}</p>}
          </div>
        );
      })}
      <div className="flex justify-end">
        <Button type="submit" size="sm" disabled={busy}>
          {busy && <Loader2 className="size-3.5 animate-spin" />}
          {t("continue")}
        </Button>
      </div>
    </form>
  );
}

/** Whether the Android app around this page can sign in to a network itself. */
function useAppBridgeLogin(): boolean {
  return useSyncExternalStore(subscribeAppCapabilities, () => appCapabilities().bridgeLogin, () => false);
}

/**
 * The cookie step in the Rave Android app: the app opens the network's
 * sign-in page, picks up the fields once the user is signed in and hands
 * them back ([onFields] submits them; false when something is missing).
 * Elsewhere: a note that the app can do it.
 */
function AppSignIn({
  params,
  network,
  networkId,
  onFields,
}: {
  params: BridgeCookiesParams | undefined;
  network: string;
  networkId: string;
  onFields: (fields: Record<string, string>) => boolean;
}) {
  const t = useTranslations("settings.chat");
  const canApp = useAppBridgeLogin();
  const mobile = useIsMobile();
  const [state, setState] = useState<"idle" | "waiting" | "cancelled" | "busy" | "error" | "incomplete">("idle");
  const url = cookiesUrl(params);
  const fields = params?.fields ?? [];
  if (!url || fields.length === 0 || NO_APP_SIGN_IN.has(networkId)) return null;

  if (!isNativeApp()) {
    const android = typeof navigator !== "undefined" && /Android/i.test(navigator.userAgent);
    return (
      <p className="flex gap-2 text-xs text-muted-foreground" data-testid="bridge-app-note">
        <Smartphone className="mt-px size-3.5 shrink-0" aria-hidden />
        {android || mobile ? t("appSignInPhone", { network }) : t("appSignInDesktop", { network })}
      </p>
    );
  }
  if (!canApp) {
    return (
      <p className="text-xs text-muted-foreground" data-testid="bridge-app-note">
        {t("appSignInUpdate", { network })}
      </p>
    );
  }

  const open = async () => {
    setState("waiting");
    const r = await startBridgeLogin({
      network: networkId,
      name: network,
      url,
      userAgent: params?.user_agent,
      fields,
      extractJs: params?.extract_js,
    });
    if (r.status === "ok") setState(onFields(r.fields) ? "idle" : "incomplete");
    else if (r.status === "cancelled") setState("cancelled");
    else if (r.status === "busy") setState("busy");
    else setState("error");
  };

  const message =
    state === "waiting"
      ? t("appSignInWaiting")
      : state === "cancelled"
        ? t("appSignInCancelled")
        : state === "busy"
          ? t("appSignInBusy")
          : state === "error"
            ? t("appSignInFailed")
            : state === "incomplete"
              ? t("appSignInIncomplete")
              : t("appSignInHint", { network });
  return (
    <div className="space-y-2 rounded-lg border border-border p-3" data-testid="bridge-app-signin">
      <Button type="button" className="w-full" onClick={() => void open()} disabled={state === "waiting"}>
        {state === "waiting" ? <Loader2 className="size-4 animate-spin" /> : <Smartphone className="size-4" aria-hidden />}
        {t("appSignIn")}
      </Button>
      <p
        role={state === "error" || state === "incomplete" || state === "cancelled" ? "alert" : undefined}
        className={`text-xs ${state === "error" || state === "incomplete" ? "text-destructive" : "text-muted-foreground"}`}
        data-testid="bridge-app-status"
      >
        {message}
      </p>
      <p className="text-xs text-muted-foreground" data-testid="bridge-app-google">
        {t("appSignInNoGoogle")}
      </p>
    </div>
  );
}

/** What to type in the developer tools' filter box, set apart from the text. */
function filterCode(chunks: React.ReactNode) {
  return <code className="rounded bg-muted px-1 font-mono text-foreground">{chunks}</code>;
}

/**
 * The cookie sign-in without a webview: the user signs in on the network's
 * site in their own browser, copies a request from the developer tools and
 * pastes it; the fields the bridge asks for are picked out here
 * (lib/bridgeCookies). What cannot be found can be typed in.
 */
function CookiesStep({
  params,
  network,
  networkName: shownName,
  busy,
  onSubmit,
  onOtherMethod,
}: {
  params: BridgeCookiesParams | undefined;
  network: string;
  networkName: string;
  busy: boolean;
  onSubmit: (v: Record<string, string>) => void;
  onOtherMethod: () => void;
}) {
  const t = useTranslations("settings.chat");
  const name = networkName(network);
  const fields = params?.fields ?? [];
  const url = cookiesUrl(params);
  const host = cookiesHost(params);
  const hint = COOKIE_HINTS[network];
  const [paste, setPaste] = useState("");
  const [typed, setTyped] = useState<Record<string, string>>({});
  const [tried, setTried] = useState(false);
  // What the Android app picked up on the network's own page.
  const [fromApp, setFromApp] = useState<Record<string, string>>({});
  const found = { ...fieldsFromPaste(fields, paste), ...fromApp };
  const raw = (id: string) => (typed[id] ?? "").trim() || found[id] || "";
  const value = (f: (typeof fields)[number]) => fieldValueFor(f, raw(f.id));
  const required = fields.filter((f) => f.required);
  const ok = (f: (typeof fields)[number]) => !!value(f) && fieldValueOk(f, value(f));
  // Inputs for what the paste lacks (required ones), once something is pasted.
  // Slack: always, as its steps also say how to fill them in by hand.
  const missing =
    paste.trim() || network === "slack" || Object.keys(fromApp).length > 0 ? required.filter((f) => !found[f.id] || !fieldValueOk(f, fieldValueFor(f, found[f.id]))) : [];

  const submit = (e: FormEvent) => {
    e.preventDefault();
    setTried(true);
    const out = stepValues(fields, raw);
    if (out) onSubmit(out);
  };

  // The app's values go in as found; complete, they are sent as a form submit would.
  const fromAppSignIn = (values: Record<string, string>) => {
    setFromApp(values);
    const pasted = fieldsFromPaste(fields, paste);
    const out = stepValues(fields, (id) => (typed[id] ?? "").trim() || values[id] || pasted[id] || "");
    if (!out) return false;
    onSubmit(out);
    return true;
  };

  if (fields.length === 0) {
    return (
      <div className="space-y-3">
        <p className="text-sm">{t("cookiesUnsupported")}</p>
        <div className="flex justify-end">
          <Button size="sm" variant="outline" onClick={onOtherMethod}>
            {t("otherMethod")}
          </Button>
        </div>
      </div>
    );
  }

  return (
    <form onSubmit={submit} className="space-y-3" data-testid="bridge-cookies-step">
      <AppSignIn params={params} network={shownName} networkId={network} onFields={fromAppSignIn} />
      {network === "slack" ? (
        <SlackCookieSteps />
      ) : (
        <>
      <p className="text-sm">{t("cookiesIntro", { network: name })}</p>
      <ol className="list-decimal space-y-1.5 pl-5 text-xs text-muted-foreground">
        <li>
          {t("cookiesStepOpen")}{" "}
          {url && (
            <a href={url} target="_blank" rel="noopener noreferrer" className="inline-flex items-center gap-0.5 text-primary underline">
              {new URL(url).hostname}
              <ExternalLink className="size-3" aria-hidden />
            </a>
          )}
          {hint && <span className="mt-0.5 block">{t(hint)}</span>}
        </li>
        <li>{t("cookiesStepDevtools")}</li>
        <li data-testid="bridge-cookies-filter">{t.rich("cookiesStepFilter", { host, code: filterCode })}</li>
        <li>{t("cookiesStepCopy")}</li>
        <li>{t("cookiesStepPaste")}</li>
      </ol>
        </>
      )}
      <div>
        <label htmlFor="bridge-cookies-paste" className={fieldLabelClass}>
          {t("cookiesPasteLabel")}
        </label>
        <textarea
          id="bridge-cookies-paste"
          rows={4}
          spellCheck={false}
          autoComplete="off"
          className={`${inputClass} font-mono text-xs`}
          placeholder="curl 'https://…' -H 'cookie: …'"
          value={paste}
          onChange={(e) => setPaste(e.target.value)}
        />
      </div>
      <ul className="flex flex-wrap gap-x-3 gap-y-1 text-xs" aria-label={t("cookiesFoundLabel")} data-testid="bridge-cookie-fields">
        {required.map((f) => (
          <li key={f.id} className={ok(f) ? "text-green-700 dark:text-green-500" : "text-muted-foreground"} data-found={ok(f) || undefined}>
            {ok(f) ? <Check className="mr-0.5 inline size-3" aria-hidden /> : <Circle className="mr-0.5 inline size-2.5" aria-hidden />}
            <span className="font-mono">{fieldLabel(f)}</span>
          </li>
        ))}
      </ul>
      {missing.length > 0 && (
        <div className="space-y-2">
          <p className="text-xs text-muted-foreground">{network === "slack" && !paste.trim() ? t("cookiesSlackFields") : t("cookiesMissing")}</p>
          {missing.map((f) => (
            <div key={f.id}>
              <label htmlFor={`bridge-cookie-${f.id}`} className={`${fieldLabelClass} font-mono`}>
                {fieldLabel(f)}
              </label>
              <Input
                id={`bridge-cookie-${f.id}`}
                autoComplete="off"
                spellCheck={false}
                value={typed[f.id] ?? ""}
                aria-invalid={(tried && !ok(f)) || undefined}
                onChange={(e) => setTyped((v) => ({ ...v, [f.id]: e.target.value }))}
              />
            </div>
          ))}
        </div>
      )}
      {tried && required.some((f) => !ok(f)) && <p className="text-xs text-destructive">{t("cookiesIncomplete")}</p>}
      <p className="text-xs text-muted-foreground">{t("cookiesSecurity", { network: name })}</p>
      <div className="flex justify-between gap-2">
        <Button type="button" size="sm" variant="outline" onClick={onOtherMethod}>
          {t("otherMethod")}
        </Button>
        <Button type="submit" size="sm" disabled={busy}>
          {busy && <Loader2 className="size-3.5 animate-spin" />}
          {t("continue")}
        </Button>
      </div>
    </form>
  );
}

/**
 * Copies the user's Slack token (xoxc-…) in the browser's console: the token
 * alone with one workspace, else "Workspace: token" lines (the field takes
 * the token out of the line pasted). Says what to do on a page without them.
 */
export const SLACK_TOKEN_SCRIPT =
  '(() => { const c = localStorage.localConfig_v2; if (!c) return "Open app.slack.com signed in, then run this again"; const t = Object.values(JSON.parse(c).teams); copy(t.length === 1 ? t[0].token : t.map((x) => x.name + ": " + x.token).join("\\n")); return "Copied"; })()';

/**
 * Slack's own steps: a copied request to its API carries both values (the
 * token in the body, the d cookie); by hand, the token comes from a line in
 * the console and d from the cookie list (it is HttpOnly: no script reads it).
 */
function SlackCookieSteps() {
  const t = useTranslations("settings.chat");
  const [copied, setCopied] = useState(false);
  const copyScript = () => {
    void navigator.clipboard?.writeText(SLACK_TOKEN_SCRIPT).then(() => setCopied(true));
  };
  return (
    <div className="space-y-2" data-testid="bridge-slack-steps">
      <p className="text-sm">
        {t("cookiesSlackIntro")}{" "}
        <a href="https://app.slack.com/" target="_blank" rel="noopener noreferrer" className="inline-flex items-center gap-0.5 text-primary underline">
          app.slack.com
          <ExternalLink className="size-3" aria-hidden />
        </a>
      </p>
      <ol className="list-decimal space-y-1.5 pl-5 text-xs text-muted-foreground">
        <li data-testid="bridge-cookies-filter">{t.rich("cookiesSlackDevtools", { host: SLACK_API_FILTER, code: filterCode })}</li>
        <li>{t("cookiesSlackCopy")}</li>
      </ol>
      <details className="text-xs text-muted-foreground">
        <summary className="cursor-pointer select-none">{t("cookiesSlackManual")}</summary>
        <ul className="mt-1.5 list-disc space-y-1.5 pl-5">
          <li>
            {t("cookiesSlackToken")}
            <div className="mt-1 flex items-start gap-1.5">
              <code className="min-w-0 flex-1 break-all rounded bg-muted px-1.5 py-1 font-mono text-[11px] text-foreground" data-testid="bridge-slack-script">
                {SLACK_TOKEN_SCRIPT}
              </code>
              <Button type="button" size="sm" variant="outline" className="h-7 shrink-0 px-2 text-xs" onClick={copyScript}>
                {copied ? <Check className="size-3.5" aria-hidden /> : null}
                {copied ? t("cookiesSlackCopied") : t("cookiesSlackCopyScript")}
              </Button>
            </div>
          </li>
          <li>{t("cookiesSlackCookie")}</li>
        </ul>
      </details>
      <p className="text-xs text-muted-foreground">{t("cookiesSlackKeep")}</p>
    </div>
  );
}

function StepView({
  step,
  network,
  networkId,
  busy,
  onInput,
  onOtherMethod,
}: {
  step: BridgeStep;
  network: string;
  networkId: string;
  busy: boolean;
  onInput: (v: Record<string, string>) => void;
  onOtherMethod: () => void;
}) {
  const t = useTranslations("settings.chat");
  const canApp = useAppBridgeLogin() && isNativeApp();
  switch (step.type) {
    case "display_and_wait": {
      const d = step.display_and_wait;
      return (
        <div className="space-y-4 text-center" data-testid="bridge-wait-step">
          {d.type === "qr" && d.data && (
            <>
              <p className="text-sm">{t("scanQr", { network })}</p>
              <div className="mx-auto w-fit rounded-lg bg-white p-3" data-testid="bridge-qr" data-value={d.data}>
                <QRCode value={d.data} size={208} />
              </div>
            </>
          )}
          {d.type === "code" && d.data && (
            <>
              <p className="text-sm">{t("enterCode", { network })}</p>
              <p className="select-all font-mono text-2xl font-semibold tracking-widest" data-testid="bridge-code">
                {d.data}
              </p>
            </>
          )}
          {d.type === "emoji" && d.data && (
            <>
              <p className="text-sm">{t("matchEmoji", { network })}</p>
              <p className="text-4xl">{d.data}</p>
            </>
          )}
          {step.instructions && <p className="whitespace-pre-line text-xs text-muted-foreground">{step.instructions}</p>}
          <p className="flex items-center justify-center gap-2 text-xs text-muted-foreground">
            <Loader2 className="size-3.5 animate-spin" />
            {PHONE_NETWORKS.has(networkId) ? t("waiting") : t("waitingNetwork", { network })}
          </p>
        </div>
      );
    }
    case "user_input":
      return (
        <div className="space-y-3">
          {step.instructions && <p className="whitespace-pre-line text-sm text-muted-foreground">{step.instructions}</p>}
          <Attachments items={step.user_input?.attachments ?? []} />
          <InputStep key={step.step_id} fields={step.user_input?.fields ?? []} network={networkId} busy={busy} onSubmit={onInput} />
        </div>
      );
    case "cookies":
      // A captcha (Slack's email sign-in) has to be solved in the network's
      // own page, which Rave cannot embed: say so and offer another method.
      if ((step.cookies?.fields ?? []).some((f) => f.id === "captcha_token")) {
        if (canApp) {
          // The app shows the network's own page, so its captcha can be solved there.
          const captchaFields = step.cookies?.fields ?? [];
          return (
            <div className="space-y-3">
              <AppSignIn
                params={step.cookies}
                network={network}
                networkId={networkId}
                onFields={(values) => {
                  const out = stepValues(captchaFields, (id) => values[id] ?? "");
                  if (out) onInput(out);
                  return !!out;
                }}
              />
              <Button type="button" variant="outline" onClick={onOtherMethod}>
                {t("otherMethod")}
              </Button>
            </div>
          );
        }
        return (
          <div className="space-y-3">
            <p role="alert" className="rounded-md bg-amber-500/10 px-4 py-3 text-sm" data-testid="bridge-captcha">
              {t("captchaNotSupported", { network })}
            </p>
            <Button type="button" variant="outline" onClick={onOtherMethod}>
              {t("otherMethod")}
            </Button>
          </div>
        );
      }
      return (
        <CookiesStep
          key={step.step_id}
          params={step.cookies}
          network={networkId}
          networkName={network}
          busy={busy}
          onSubmit={onInput}
          onOtherMethod={onOtherMethod}
        />
      );
    default:
      return <p className="text-sm text-muted-foreground">{t("unknownStep")}</p>;
  }
}

/**
 * Add account: choose how to sign in (QR code, pairing code by phone
 * number, ...), then follow the bridge's steps. New QR or pairing codes
 * come over the WebSocket (ChatBridgeLogin), with polling every 2 s as the
 * fallback. Closing the dialog before the end cancels the sign-in.
 */
export function BridgeLoginDialog({ bridge, onClose }: { bridge: ChatBridge; onClose: () => void }) {
  const t = useTranslations("settings.chat");
  const tc = useTranslations("common");
  const qc = useQueryClient();
  const networkId = String(typeof bridge.network === "string" ? bridge.network : bridge.id).toLowerCase();
  const network = networkName(networkId);
  // A sign-in already running (another tab, a reload) is picked up.
  const [active, setActive] = useState(!!bridge.active_login);
  const initialLogin = useRef(bridge.active_login);
  useEffect(() => {
    if (initialLogin.current) qc.setQueryData(bridgeLoginKey(bridge.id), initialLogin.current);
    else qc.removeQueries({ queryKey: bridgeLoginKey(bridge.id) });
  }, [qc, bridge.id]);
  const start = useStartBridgeLogin(bridge.id);
  const input = useBridgeLoginInput(bridge.id);
  const status = useBridgeLoginStatus(bridge.id, active);
  const current = active ? status.data : undefined;
  const over = loginIsOver(current);
  const flows = loginFlows(networkId, bridge.login_flows, (k) => t(k));
  // In the app the captcha can be solved in the app's own sign-in page.
  const appLogin = useAppBridgeLogin() && isNativeApp();

  const result: "complete" | "error" | "cancelled" | null = current?.finished
    ? current.finished.result
    : current?.step?.type === "complete"
      ? "complete"
      : current?.step?.type === "error"
        ? "error"
        : null;
  const errorStep = current?.finished?.step ?? current?.step;
  const errorText = errorStep && errorStep.type === "error" ? errorStep.error : undefined;

  useEffect(() => {
    if (result === "complete") qc.invalidateQueries({ queryKey: CHAT_BRIDGES_KEY });
  }, [result, qc]);

  // Cancel a sign-in still running when the dialog goes away.
  const live = useRef<string | null>(null);
  const liveId = active && current && !over ? current.login_id : null;
  useEffect(() => {
    live.current = liveId;
  }, [liveId]);
  useEffect(
    () => () => {
      if (live.current) void cancelBridgeLogin(bridge.id, live.current).catch(() => {});
    },
    [bridge.id],
  );

  const choose = (flow: string) => {
    qc.removeQueries({ queryKey: bridgeLoginKey(bridge.id) });
    start.mutate(flow, { onSuccess: () => setActive(true) });
  };

  const restart = () => {
    if (live.current) void cancelBridgeLogin(bridge.id, live.current).catch(() => {});
    live.current = null;
    qc.removeQueries({ queryKey: bridgeLoginKey(bridge.id) });
    start.reset();
    input.reset();
    setActive(false);
  };

  const submitInput = (values: Record<string, string>) => {
    if (!current) return;
    input.mutate({ loginId: current.login_id, values });
  };

  const { main: mainFlows, other: otherFlows } = splitFlows(networkId, flows);
  const flowButton = (f: (typeof flows)[number]) => (
    <button
      key={f.id}
      type="button"
      onClick={() => choose(f.id)}
      className="w-full rounded-lg border border-border p-3 text-left transition-colors hover:bg-accent"
    >
      <div className="text-sm font-medium">{f.name}</div>
      {f.description && <div className="mt-0.5 text-xs text-muted-foreground">{f.description}</div>}
      {FLOW_NOTES[networkId]?.[f.id] && !(appLogin && FLOW_NOTES[networkId][f.id] === "flowNoteSlackEmail") && (
        <div className="mt-1 text-xs text-amber-600 dark:text-amber-400">{t(FLOW_NOTES[networkId][f.id])}</div>
      )}
    </button>
  );

  let body: React.ReactNode;
  if (result === "complete") {
    body = (
      <div className="space-y-4 text-center" data-testid="bridge-login-complete">
        <CheckCircle2 className="mx-auto size-10 text-green-600" aria-hidden />
        <p className="text-sm">{t("success", { network })}</p>
        <Button size="sm" onClick={onClose}>
          {tc("done")}
        </Button>
      </div>
    );
  } else if (result) {
    body = (
      <div className="space-y-4" data-testid="bridge-login-failed">
        <p role="alert" className="rounded-md bg-destructive/10 px-4 py-3 text-sm text-destructive">
          {result === "cancelled" ? t("cancelled") : errorText ? t("failed", { error: errorText }) : t("failedUnknown")}
        </p>
        <div className="flex justify-end">
          <Button size="sm" variant="outline" onClick={restart}>
            {t("tryAgain")}
          </Button>
        </div>
      </div>
    );
  } else if (active && current?.step) {
    body = (
      <>
        {input.error && (
          <p role="alert" className="mb-3 rounded-md bg-destructive/10 px-4 py-3 text-sm text-destructive">
            {t("failed", { error: input.error.message })}
          </p>
        )}
        <StepView
          step={current.step}
          network={network}
          networkId={networkId}
          busy={input.isPending}
          onInput={submitInput}
          onOtherMethod={restart}
        />
      </>
    );
  } else if (active || start.isPending) {
    body = (
      <div className="flex justify-center p-6">
        <Loader2 className="size-5 animate-spin text-muted-foreground" />
      </div>
    );
  } else {
    body = (
      <div className="space-y-3">
        {start.error && (
          <p role="alert" className="rounded-md bg-destructive/10 px-4 py-3 text-sm text-destructive">
            {t("startFailed", { error: start.error.message })}
          </p>
        )}
        <p className="text-sm">{t("chooseMethod")}</p>
        {!isNativeApp() && (networkId === "slack" || networkId in COOKIE_HINTS) && !NO_APP_SIGN_IN.has(networkId) && (
          <p className="flex gap-2 text-xs text-muted-foreground" data-testid="bridge-app-tip">
            <Smartphone className="mt-px size-3.5 shrink-0" aria-hidden />
            {/Android/i.test(typeof navigator === "undefined" ? "" : navigator.userAgent)
              ? t("appSignInPhone", { network })
              : t("appSignInDesktop", { network })}
          </p>
        )}
        <div className="space-y-2">
          {mainFlows.map(flowButton)}
          {flows.length === 0 && <p className="text-sm text-muted-foreground">{t("noMethods")}</p>}
        </div>
        {otherFlows.length > 0 && (
          <details className="text-sm" data-testid="bridge-other-methods">
            <summary className="cursor-pointer select-none text-xs text-muted-foreground">{t("otherWays")}</summary>
            <div className="mt-2 space-y-2">{otherFlows.map(flowButton)}</div>
          </details>
        )}
      </div>
    );
  }

  return (
    <Dialog
      title={
        <span className="flex items-center gap-2">
          <NetworkIcon network={networkId} className="size-5" />
          {t("dialogTitle", { network })}
          <NetworkBetaBadge network={networkId} />
        </span>
      }
      description={PHONE_NETWORKS.has(networkId) ? t("dialogDescription", { network }) : t("dialogDescriptionAccount", { network })}
      onClose={onClose}
      testId="bridge-login-dialog"
    >
      {!result && (networkId === "whatsapp" || UNOFFICIAL_NETWORKS.has(networkId)) && (
        <div className="mb-4">
          <NetworkWarning network={networkId} />
        </div>
      )}
      {body}
    </Dialog>
  );
}

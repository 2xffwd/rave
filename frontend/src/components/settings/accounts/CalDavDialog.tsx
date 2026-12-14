"use client";

import { useRef, useState, type FormEvent } from "react";
import { ExternalLink, Loader2, Search } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/Dialog";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import {
  CALDAV_PRESETS,
  CALDAV_REFRESH_CHOICES,
  nextcloudUrl,
  useAddCalDav,
  useCalDavDialog,
  useProbeCalDav,
  type CalDavPreset,
} from "@/hooks/useCalDavAccounts";
import { ApiRequestError, errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { caldavError } from "./CalDavAccountCard";

const selectClass =
  "h-9 w-full rounded-md border border-input bg-background px-3 text-base text-foreground shadow-xs outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 dark:bg-input/30 md:text-sm";

/** Add a CalDAV account (Settings → Accounts). */
export function CalDavDialog() {
  const { open, close } = useCalDavDialog();
  if (!open) return null;
  return <CalDavForm onClose={close} />;
}

/** Where to create an app password, when the provider has a page for it. */
function passwordPage(preset: CalDavPreset, nextcloudHost: string): string | null {
  if (preset === "nextcloud") {
    const base = nextcloudUrl(nextcloudHost).replace(/\/remote\.php\/dav$/i, "");
    return base ? `${base}/index.php/settings/user/security` : null;
  }
  return CALDAV_PRESETS.find((p) => p.id === preset)?.passwordHelp ?? null;
}

function CalDavForm({ onClose }: { onClose: () => void }) {
  const t = useTranslations("calendar.caldav");
  const tc = useTranslations("common");
  const add = useAddCalDav();
  const probe = useProbeCalDav();
  const [preset, setPreset] = useState<CalDavPreset>("icloud");
  const [server, setServer] = useState("");
  const [nextcloudHost, setNextcloudHost] = useState("");
  const [email, setEmail] = useState("");
  const [found, setFound] = useState<string | null>(null);
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [name, setName] = useState("");
  const [refresh, setRefresh] = useState(15);
  const [calendars, setCalendars] = useState(true);
  const [contacts, setContacts] = useState(true);
  const [tasks, setTasks] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const firstRef = useRef<HTMLSelectElement>(null);

  const fixed = CALDAV_PRESETS.find((p) => p.id === preset)?.url;
  const url = fixed ?? (preset === "nextcloud" ? nextcloudUrl(nextcloudHost) : server.trim());
  const helpLink = passwordPage(preset, nextcloudHost);

  const findServer = () => {
    setFound(null);
    probe.mutate(email.trim(), {
      onSuccess: (r) => {
        if (r.url) {
          setServer(r.url);
          setFound(r.url);
          if (!username) setUsername(email.trim());
        } else {
          setError(t("notFound"));
        }
      },
      onError: (err) => setError(errorMessage(err)),
    });
  };

  const submit = (e: FormEvent) => {
    e.preventDefault();
    setError(null);
    if (!url || !username.trim() || !password || (!calendars && !contacts)) return;
    add.mutate(
      {
        url,
        username: username.trim(),
        password,
        preset,
        refresh_minutes: refresh,
        calendars,
        contacts,
        tasks,
        ...(name.trim() ? { name: name.trim() } : {}),
      },
      {
        onSuccess: (a) => {
          toast.success(
            calendars ? t("added", { count: a.calendars.length }) : t("addedBooks", { count: a.contacts?.books.length ?? 0 }),
          );
          onClose();
        },
        onError: (err) => {
          if (err instanceof ApiRequestError && (err.code === "CALDAV_DISCOVERY" || err.code === "CARDDAV_DISCOVERY")) {
            setError(t("notAdded", { reason: caldavError(t, err.detail ?? null, null) }));
          } else {
            setError(errorMessage(err));
          }
        },
      },
    );
  };

  return (
    <Dialog
      title={t("dialogTitle")}
      description={t("dialogDescription")}
      onClose={onClose}
      testId="caldav-dialog"
      initialFocus={firstRef}
      footer={
        <>
          <Button type="button" variant="outline" onClick={onClose}>
            {tc("cancel")}
          </Button>
          <Button type="submit" form="caldav-form" disabled={add.isPending || !url || (!calendars && !contacts)}>
            {add.isPending && <Loader2 className="size-4 animate-spin" />}
            {add.isPending ? t("connecting") : t("connect")}
          </Button>
        </>
      }
    >
      {error && (
        <div role="alert" className="mb-4 rounded-md bg-destructive/10 px-4 py-3 text-sm text-destructive">
          {error}
        </div>
      )}

      <form id="caldav-form" onSubmit={submit} className="space-y-4">
        <div className="space-y-1.5">
          <Label htmlFor="caldav-preset">{t("provider")}</Label>
          <select
            id="caldav-preset"
            ref={firstRef}
            className={selectClass}
            value={preset}
            onChange={(e) => {
              setPreset(e.target.value as CalDavPreset);
              setError(null);
              setFound(null);
            }}
          >
            {CALDAV_PRESETS.map((p) => (
              <option key={p.id} value={p.id}>
                {t(`presets.${p.id}`)}
              </option>
            ))}
          </select>
          <p className="text-xs text-muted-foreground">{t(`presetHints.${preset}`)}</p>
        </div>

        {preset === "nextcloud" && (
          <div className="space-y-1.5">
            <Label htmlFor="caldav-nextcloud">{t("nextcloudHost")}</Label>
            <Input
              id="caldav-nextcloud"
              inputMode="url"
              autoComplete="off"
              spellCheck={false}
              placeholder={t("nextcloudHostPlaceholder")}
              value={nextcloudHost}
              onChange={(e) => setNextcloudHost(e.target.value)}
              required
            />
            {url && <p className="truncate text-xs text-muted-foreground">{url}</p>}
          </div>
        )}

        {(preset === "radicale" || preset === "other") && (
          <>
            <div className="space-y-1.5">
              <Label htmlFor="caldav-server">{t("server")}</Label>
              <Input
                id="caldav-server"
                type="url"
                inputMode="url"
                autoComplete="off"
                spellCheck={false}
                placeholder={t("serverPlaceholder")}
                value={server}
                onChange={(e) => {
                  setServer(e.target.value);
                  setFound(null);
                }}
                required
              />
            </div>
            {preset === "other" && (
              <div className="space-y-1.5">
                <Label htmlFor="caldav-email">{t("email")}</Label>
                <div className="flex gap-2">
                  <Input
                    id="caldav-email"
                    type="email"
                    autoComplete="email"
                    value={email}
                    onChange={(e) => setEmail(e.target.value)}
                  />
                  <Button type="button" variant="outline" disabled={!email.includes("@") || probe.isPending} onClick={findServer}>
                    {probe.isPending ? <Loader2 className="size-4 animate-spin" /> : <Search className="size-4" />}
                    {t("findServer")}
                  </Button>
                </div>
                <p className="text-xs text-muted-foreground" role={found ? "status" : undefined}>
                  {found ? t("found", { url: found }) : t("emailHint")}
                </p>
              </div>
            )}
          </>
        )}

        <div className="space-y-1.5">
          <Label htmlFor="caldav-username">{t("username")}</Label>
          <Input
            id="caldav-username"
            autoComplete="username"
            spellCheck={false}
            value={username}
            onChange={(e) => setUsername(e.target.value)}
            required
          />
        </div>
        <div className="space-y-1.5">
          <Label htmlFor="caldav-password">{t("password")}</Label>
          <Input
            id="caldav-password"
            type="password"
            autoComplete="new-password"
            value={password}
            onChange={(e) => setPassword(e.target.value)}
            required
          />
          <p className="flex flex-wrap items-center gap-x-2 text-xs text-muted-foreground">
            <span>{t("passwordHint")}</span>
            {helpLink && (
              <a href={helpLink} target="_blank" rel="noopener noreferrer" className="inline-flex items-center gap-1 text-primary hover:underline">
                {t("appPasswordLink")}
                <ExternalLink className="size-3" />
              </a>
            )}
          </p>
        </div>

        <div className="grid gap-4 sm:grid-cols-2">
          <div className="space-y-1.5">
            <Label htmlFor="caldav-name">{t("name")}</Label>
            <Input id="caldav-name" maxLength={200} placeholder={t("namePlaceholder")} value={name} onChange={(e) => setName(e.target.value)} />
          </div>
          <div className="space-y-1.5">
            <Label htmlFor="caldav-refresh">{t("refresh")}</Label>
            <select id="caldav-refresh" className={selectClass} value={refresh} onChange={(e) => setRefresh(Number(e.target.value))}>
              {CALDAV_REFRESH_CHOICES.map((m) => (
                <option key={m} value={m}>
                  {t("refreshEvery", { minutes: String(m) })}
                </option>
              ))}
            </select>
          </div>
        </div>

        <fieldset className="space-y-1.5">
          <legend className="mb-1.5 text-sm font-medium">{t("services")}</legend>
          <label className="flex items-center gap-2 text-sm">
            <input type="checkbox" checked={calendars} onChange={(e) => setCalendars(e.target.checked)} />
            {t("serviceCalendars")}
          </label>
          <label className="flex items-center gap-2 text-sm">
            <input type="checkbox" checked={contacts} onChange={(e) => setContacts(e.target.checked)} />
            {t("serviceContacts")}
          </label>
          <label className="flex items-center gap-2 text-sm">
            <input type="checkbox" checked={tasks} onChange={(e) => setTasks(e.target.checked)} />
            {t("serviceTasks")}
          </label>
          {!calendars && !contacts && <p className="text-xs text-destructive">{t("needOne")}</p>}
        </fieldset>
      </form>
    </Dialog>
  );
}

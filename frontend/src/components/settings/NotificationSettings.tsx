"use client";

import { useCallback, useState } from "react";
import { toast } from "sonner";
import { apiDelete, apiPost } from "@/lib/api";
import {
  useNotificationPreferences,
  useUpdateNotificationPreferences,
} from "@/hooks/useNotificationPreferences";
import { useNotifications } from "@/hooks/useNotifications";
import { useQuietHours } from "@/hooks/useQuietHours";
import { useFolders } from "@/hooks/useFolders";
import { Switch } from "@/components/ui/switch";
import { Button } from "@/components/ui/button";
import { CheckRow, SettingsBlock, SettingsLoading, SettingsPage, SettingsRow, SettingsSection, StatusBadge, fieldLabelClass } from "./SettingsUi";
import { decodeImapUtf7 } from "@/lib/imapUtf7";
import { DateTimeField } from "@/components/calendar/DateTimeField";
import { useTranslations } from "@/lib/i18n";
import { isNativeApp, nativeDeviceId, postToApp, setNativeDeviceId } from "@/lib/nativeBridge";
import { usePushDevices } from "@/hooks/useSessions";
import { useServerCapability } from "@/hooks/usePgp";
import { describePushService } from "@/lib/userAgent";
import { useQueryClient } from "@tanstack/react-query";
import { turnOffPushThisDevice, turnOnPushThisDevice, usePushThisDevice } from "@/lib/pushThisDevice";

export function NotificationSettings() {
  const { data: prefs, isLoading } = useNotificationPreferences();
  const updatePrefs = useUpdateNotificationPreferences();
  const { data: foldersData } = useFolders();
  const { permission: browserPermission, requestPermission } = useNotifications();
  const { prefs: quietHours, update: updateQuietHours } = useQuietHours();
  const t = useTranslations("settings.notifications");
  const thisDevice = usePushThisDevice();
  const [deviceBusy, setDeviceBusy] = useState(false);
  const qc = useQueryClient();

  // This browser only: the server pref above stays the master for all devices.
  const handleThisDevice = useCallback(
    async (on: boolean) => {
      setDeviceBusy(true);
      try {
        if (on) {
          await turnOnPushThisDevice();
          // Picks up the permission the browser was just given.
          await requestPermission();
        } else {
          await turnOffPushThisDevice();
        }
      } catch (e) {
        toast.error(t("updateFailed", { error: e instanceof Error ? e.message : String(e) }));
      } finally {
        setDeviceBusy(false);
        void qc.invalidateQueries({ queryKey: ["push-devices"] });
      }
    },
    [requestPermission, qc, t],
  );

  const handleToggle = useCallback(
    (field: "enabled" | "sound" | "pictures", value: boolean) => {
      updatePrefs.mutate(
        { [field]: value },
        { onError: (e) => toast.error(t("updateFailed", { error: e.message })) },
      );
    },
    [updatePrefs, t],
  );

  const handleFolderToggle = useCallback(
    (folderName: string, add: boolean) => {
      if (!prefs) return;
      const next = add
        ? [...prefs.folders, folderName]
        : prefs.folders.filter((f) => f !== folderName);
      updatePrefs.mutate(
        { folders: next },
        { onError: (e) => toast.error(t("updateFailed", { error: e.message })) },
      );
    },
    [prefs, updatePrefs, t],
  );

  if (isLoading) return <SettingsLoading label={t("loading")} />;

  if (!prefs) return null;

  const folders = foldersData?.folders ?? [];
  // In the Android app the app shows the notifications, not the browser.
  const inApp = isNativeApp();

  return (
    <SettingsPage title={t("title")} description={t("description")}>
      {inApp && <AppNotifications />}

      {!inApp && thisDevice && browserPermission === "default" && (
        <SettingsSection card>
          <SettingsRow label={t("permissionRequired")} description={t("permissionDescription")}>
            <Button size="sm" onClick={requestPermission}>
              {t("allow")}
            </Button>
          </SettingsRow>
        </SettingsSection>
      )}

      {!inApp && browserPermission === "denied" && (
        <div className="rounded-lg border border-amber-500/30 bg-amber-500/10 p-4 text-sm text-amber-700 dark:text-amber-400">
          {t("blocked")}
        </div>
      )}

      <SettingsSection title={t("newMail")}>
        <SettingsRow id="setting-notifications" label={t("enabled")} description={t("enabledDescription")}>
          <Switch aria-label={t("enabled")} checked={prefs.enabled} onChange={(v) => handleToggle("enabled", v)} />
        </SettingsRow>
        {!inApp && (
          <SettingsRow id="setting-notifications-this-device" label={t("thisDevice")} description={t("thisDeviceDescription")}>
            <Switch
              aria-label={t("thisDevice")}
              checked={thisDevice}
              onChange={(v) => void handleThisDevice(v)}
              disabled={deviceBusy || browserPermission === "denied"}
            />
          </SettingsRow>
        )}
        <SettingsRow
          id="setting-notification-sound"
          label={t("sound")}
          description={prefs.enabled ? t("soundOn") : t("soundOff")}
        >
          <Switch aria-label={t("sound")} checked={prefs.sound} onChange={(v) => handleToggle("sound", v)} disabled={!prefs.enabled} />
        </SettingsRow>
        <SettingsRow id="setting-notification-pictures" label={t("pictures")} description={t("picturesDescription")}>
          <Switch
            aria-label={t("pictures")}
            checked={prefs.pictures !== false}
            onChange={(v) => handleToggle("pictures", v)}
            disabled={!prefs.enabled && prefs.chat_enabled === false}
          />
        </SettingsRow>
        <SettingsBlock id="setting-notify-folders" label={t("folders")} description={t("foldersDescription")}>
          <div className="divide-y divide-border">
            {folders.map((folder) => {
              const isChecked = prefs.folders.includes(folder.name);
              return (
                <CheckRow
                  key={folder.name}
                  checked={isChecked}
                  disabled={!prefs.enabled}
                  onChange={() => handleFolderToggle(folder.name, !isChecked)}
                >
                  {decodeImapUtf7(folder.name)}
                </CheckRow>
              );
            })}
          </div>
        </SettingsBlock>
      </SettingsSection>

      <SettingsSection id="setting-quiet-hours" title={t("quietHours")} description={t("quietHoursSectionDescription")}>
        <SettingsRow label={t("quietHours")} description={t("quietHoursDescription")}>
          <Switch
            aria-label={t("quietHours")}
            checked={quietHours.enabled}
            onChange={(v) => updateQuietHours({ enabled: v })}
            disabled={!prefs.enabled}
          />
        </SettingsRow>
        {quietHours.enabled && (
          <div className="flex flex-wrap items-end gap-4 p-4">
            <div className="flex min-w-32 flex-1 flex-col gap-1">
              <label className={fieldLabelClass}>{t("from")}</label>
              <DateTimeField timeOnly ariaLabel={t("from")} value={quietHours.start} onChange={(v) => updateQuietHours({ start: v })} />
            </div>
            <div className="flex min-w-32 flex-1 flex-col gap-1">
              <label className={fieldLabelClass}>{t("to")}</label>
              <DateTimeField timeOnly ariaLabel={t("to")} value={quietHours.end} onChange={(v) => updateQuietHours({ end: v })} />
            </div>
            <p className="pb-2 text-xs text-muted-foreground">{quietHours.start > quietHours.end ? t("overnight") : t("sameDay")}</p>
          </div>
        )}
      </SettingsSection>

      <TestNotification />
    </SettingsPage>
  );
}

/** Sends a push to all your devices after a delay, so you can lock the phone
 *  and see how long it takes to arrive (the body says when it was sent). */
function TestNotification() {
  const t = useTranslations("settings.notifications");
  const send = useCallback(async (delay: number) => {
    try {
      await apiPost("/push/test", { delay_secs: delay });
      toast.success(delay ? t("testScheduled", { count: delay / 60 }) : t("testSent"));
    } catch {
      toast.error(t("testFailed"));
    }
  }, [t]);
  return (
    <SettingsSection title={t("test")}>
      <SettingsRow
        id="setting-test-notification"
        label={t("testNotification")}
        description={t("testDescription")}
      >
        <div className="flex flex-wrap gap-2">
          {[0, 60, 300].map((d) => (
            <Button key={d} variant="outline" size="sm" onClick={() => send(d)}>
              {d === 0 ? t("sendNow") : t("inMinutes", { count: d / 60 })}
            </Button>
          ))}
        </div>
      </SettingsRow>
    </SettingsSection>
  );
}

/** In the Android app: notifications come through the app, listed with its devices. */
function AppNotifications() {
  const t = useTranslations("settings.notifications");
  const available = useServerCapability("native_push", true);
  const devices = usePushDevices();
  const qc = useQueryClient();
  const appDevices = (devices.data ?? []).filter((d) => d.service === "app");
  const thisDevice = appDevices.find((d) => d.current);

  const turnOff = async () => {
    postToApp({ type: "push-disable" });
    const id = nativeDeviceId();
    try {
      if (id) await apiDelete(`/push/native/${encodeURIComponent(id)}`);
      setNativeDeviceId(null);
      toast.success(t("appDisabled"));
    } catch (e) {
      toast.error(t("appDisableFailed", { error: e instanceof Error ? e.message : String(e) }));
    }
    void qc.invalidateQueries({ queryKey: ["push-devices"] });
  };

  return (
    <SettingsSection id="setting-app-notifications" title={t("appTitle")} description={t("appHandled")} card>
      {!available ? (
        <p className="p-4 text-sm text-muted-foreground">{t("appUnavailable")}</p>
      ) : (
        <>
          {appDevices.map((d) => (
            <SettingsRow key={d.id} label={describePushService(d.service, d.name)}>
              {d.current && <StatusBadge tone="ok">{t("appThisDevice")}</StatusBadge>}
            </SettingsRow>
          ))}
          <SettingsRow label={t("appThisDevice")} description={thisDevice ? undefined : t("appNotRegistered")}>
            {thisDevice ? (
              <Button size="sm" variant="outline" onClick={() => void turnOff()}>
                {t("appDisable")}
              </Button>
            ) : (
              <Button size="sm" onClick={() => postToApp({ type: "push-enable" })}>
                {t("appEnable")}
              </Button>
            )}
          </SettingsRow>
        </>
      )}
    </SettingsSection>
  );
}

"use client";

import { DEFAULT_EMAIL_DIM, MAX_EMAIL_DIM, MIN_EMAIL_DIM, setEmailDim, useEmailDim } from "@/lib/emailDim";
import { Keyboard, PanelBottom, PanelRight, Square } from "lucide-react";
import { Button } from "@/components/ui/button";
import { useUiStore } from "@/stores/useUiStore";
import { useDisplayPreferences, useUpdateDisplayPreferences } from "@/hooks/useDisplayPreferences";
import { Switch } from "@/components/ui/switch";
import { useLayoutPrefs } from "@/hooks/useLayoutPrefs";
import { useTranslations } from "@/lib/i18n";
import { ResetButton, SegmentedControl, SettingsLoading, SettingsPage, SettingsRow, SettingsSection, selectClass } from "./SettingsUi";
import { QUICK_FILTERS, parseQuickFilterSetting, quickFilterSetting } from "@/lib/quickFilters";
import { DEFAULT_SHORTCUT_PRESET, SHORTCUT_PRESETS, isShortcutPreset, type ShortcutPresetId } from "@/lib/shortcuts/presets";
import {
  DEFAULT_SENDER_IMAGES,
  SENDER_IMAGE_SOURCES,
  parseSenderImages,
  senderImagesSetting,
  showListAvatars,
  type SenderImageSource,
} from "@/lib/senderImages";
import { useServerCapability } from "@/hooks/usePgp";
import { RemoteImagesSection } from "./RemoteImagesSection";

/** Mark-as-read choices: seconds, 0 = when opened, -1 = never. */
const MARK_READ_SECONDS = [2, 5, 10];

/** Settings → Reading: how messages are listed and opened (all devices). */
export function ReadingSettings() {
  const { data: prefs, isLoading } = useDisplayPreferences();
  const layout = useLayoutPrefs();
  const updatePrefs = useUpdateDisplayPreferences();
  const t = useTranslations("settings.reading");
  const emailDim = useEmailDim();
  const tt = useTranslations("time");
  const tc = useTranslations("common");
  const ts = useTranslations("shortcuts");
  const tm = useTranslations("mailList");
  const avatarsOnServer = useServerCapability("avatars", true);
  const demo = useServerCapability("demo", false);
  const setShortcutPreset = (preset: ShortcutPresetId) => {
    // At once on this device; saved with the account for the others.
    useUiStore.getState().setShortcutPreset(preset);
    updatePrefs.mutate({ keyboard_shortcuts: preset });
  };
  const markReadOptions = [
    { value: "0", label: t("markReadOnOpen") },
    ...MARK_READ_SECONDS.map((s) => ({ value: String(s), label: t("seconds", { count: s }) })),
    { value: "-1", label: tt("never") },
  ];

  const reset = () => {
    layout.setReadingPane("right");
    layout.setConversationView(true);
    layout.setMarkReadDelay(0);
    if (prefs?.after_delete === "list") {
      useUiStore.getState().setAfterDelete("next");
      updatePrefs.mutate({ after_delete: "next" });
    }
    if (prefs?.archive_by_year === false) updatePrefs.mutate({ archive_by_year: true });
    if (prefs?.inbox_by_account === false) updatePrefs.mutate({ inbox_by_account: true });
    if (prefs?.account_dots === false) updatePrefs.mutate({ account_dots: true });
    if (prefs?.light_emails_dark && prefs.light_emails_dark !== "dim") updatePrefs.mutate({ light_emails_dark: "dim" });
    setEmailDim(DEFAULT_EMAIL_DIM);
    if (prefs?.quick_filters != null) updatePrefs.mutate({ quick_filters: null });
    if (prefs?.keyboard_shortcuts && prefs.keyboard_shortcuts !== DEFAULT_SHORTCUT_PRESET) setShortcutPreset(DEFAULT_SHORTCUT_PRESET);
    const defaultSources = senderImagesSetting(DEFAULT_SENDER_IMAGES);
    if (prefs?.sender_images != null && prefs.sender_images !== defaultSources) updatePrefs.mutate({ sender_images: defaultSources });
    if (prefs?.list_avatars_phone === false || prefs?.list_avatars_wide === true) {
      updatePrefs.mutate({ list_avatars_phone: true, list_avatars_wide: false });
    }
  };

  if (isLoading) return <SettingsLoading label={t("loading")} />;
  if (!prefs) return null;

  // One setting: no chips = the row off; switched on again, all of them.
  const quickFilters = parseQuickFilterSetting(prefs.quick_filters);
  const quickFilterLabels = { unread: tm("filterUnread"), flagged: tm("filterStarred"), attachments: tm("filterAttachments") };
  const senderImages = parseSenderImages(prefs.sender_images);
  const senderImageLabels: Record<SenderImageSource, string> = {
    contacts: t("senderImagesContacts"),
    bimi: t("senderImagesBimi"),
    gravatar: t("senderImagesGravatar"),
    favicon: t("senderImagesFavicon"),
  };
  // Only contact photos where the server looks nothing up (AVATARS_ENABLED=false, the demo).
  const serverSourcesOff = !avatarsOnServer || demo;

  return (
    <SettingsPage title={t("title")} description={t("description")}>
      <SettingsSection title={t("messageList")}>
        <SettingsRow id="setting-reading-pane" label={t("readingPane")} description={t("readingPaneDescription")}>
          <SegmentedControl
            ariaLabel={t("readingPane")}
            value={prefs.reading_pane ?? "right"}
            options={[
              { value: "right", label: t("paneRight"), icon: <PanelRight className="size-3.5" /> },
              { value: "bottom", label: t("paneBottom"), icon: <PanelBottom className="size-3.5" /> },
              { value: "off", label: t("paneOff"), icon: <Square className="size-3.5" /> },
            ]}
            onChange={layout.setReadingPane}
          />
        </SettingsRow>
        <SettingsRow id="setting-conversation-view" label={t("conversationView")} description={t("conversationViewDescription")}>
          <SegmentedControl
            ariaLabel={t("conversationView")}
            value={prefs.conversation_view === false ? "off" : "on"}
            options={[
              { value: "on", label: tc("on") },
              { value: "off", label: tc("off") },
            ]}
            onChange={(v) => layout.setConversationView(v === "on")}
          />
        </SettingsRow>
        <SettingsRow id="setting-archive-by-year" label={t("archiveByYear")} description={t("archiveByYearDescription")}>
          <Switch
            aria-label={t("archiveByYear")}
            checked={prefs.archive_by_year !== false}
            onChange={(on) => updatePrefs.mutate({ archive_by_year: on })}
          />
        </SettingsRow>
        <SettingsRow id="setting-inbox-by-account" label={t("inboxByAccount")} description={t("inboxByAccountDescription")}>
          <Switch
            aria-label={t("inboxByAccount")}
            checked={prefs.inbox_by_account !== false}
            onChange={(on) => updatePrefs.mutate({ inbox_by_account: on })}
          />
        </SettingsRow>
        <SettingsRow id="setting-account-dots" label={t("accountDots")} description={t("accountDotsDescription")}>
          <Switch
            aria-label={t("accountDots")}
            checked={prefs.account_dots !== false}
            onChange={(on) => updatePrefs.mutate({ account_dots: on })}
          />
        </SettingsRow>
        <SettingsRow id="setting-darken-light-emails" label={t("darkenLightEmails")} description={t("darkenLightEmailsDescription")}>
          <SegmentedControl
            ariaLabel={t("darkenLightEmails")}
            value={prefs.light_emails_dark ?? "dim"}
            options={[
              { value: "dim", label: t("lightEmailsDim") },
              { value: "show", label: t("lightEmailsShow") },
              { value: "invert", label: t("lightEmailsInvert") },
            ]}
            onChange={(v) => updatePrefs.mutate({ light_emails_dark: v as "dim" | "invert" | "show" })}
          />
        </SettingsRow>
        {(prefs.light_emails_dark ?? "dim") === "dim" && (
          <SettingsRow id="setting-email-dim" label={t("emailDim")} description={t("emailDimDescription")}>
            <div className="flex items-center gap-3">
              <input
                type="range"
                min={MIN_EMAIL_DIM * 100}
                max={MAX_EMAIL_DIM * 100}
                step={5}
                value={Math.round(emailDim * 100)}
                aria-label={t("emailDim")}
                onChange={(e) => setEmailDim(Number(e.target.value) / 100)}
                className="w-40 accent-primary"
              />
              <span className="w-10 text-right text-sm tabular-nums">{Math.round(emailDim * 100)} %</span>
            </div>
          </SettingsRow>
        )}
        {/* One child of the section (its rows are divided by lines), so the chips sit under the switch's row. */}
        <div>
          <SettingsRow id="setting-quick-filters" label={t("quickFilters")} description={t("quickFiltersDescription")}>
            <Switch
              aria-label={t("quickFilters")}
              checked={quickFilters.length > 0}
              onChange={(on) => updatePrefs.mutate({ quick_filters: on ? null : "" })}
            />
          </SettingsRow>
          {quickFilters.length > 0 && (
            <fieldset className="-mt-2 px-4 pb-4">
              <legend className="sr-only">{t("quickFilterChips")}</legend>
              <div className="flex flex-wrap gap-x-5 gap-y-2">
                {QUICK_FILTERS.map((f) => (
                  <label key={f} className="inline-flex items-center gap-2 text-sm">
                    <input
                      type="checkbox"
                      checked={quickFilters.includes(f)}
                      onChange={(e) =>
                        updatePrefs.mutate({
                          quick_filters: quickFilterSetting(
                            e.target.checked ? [...quickFilters, f] : quickFilters.filter((x) => x !== f),
                          ),
                        })
                      }
                      className="rounded border-border"
                    />
                    {quickFilterLabels[f]}
                  </label>
                ))}
              </div>
            </fieldset>
          )}
        </div>
        <SettingsRow id="setting-mark-read" label={t("markRead")} description={t("markReadDescription")}>
          <SegmentedControl
            ariaLabel={t("markRead")}
            value={String(prefs.mark_read_delay ?? 0)}
            options={markReadOptions}
            onChange={(v) => layout.setMarkReadDelay(Number(v))}
          />
        </SettingsRow>
        <SettingsRow id="setting-after-delete" label={t("afterDelete")} description={t("afterDeleteDescription")}>
          <SegmentedControl
            ariaLabel={t("afterDelete")}
            value={prefs.after_delete === "list" ? "list" : "next"}
            options={[
              { value: "next", label: t("afterDeleteNext") },
              { value: "list", label: t("afterDeleteList") },
            ]}
            onChange={(v) => {
              const choice = v === "list" ? "list" : "next";
              // At once on this device; saved with the account for the others.
              useUiStore.getState().setAfterDelete(choice);
              updatePrefs.mutate({ after_delete: choice });
            }}
          />
        </SettingsRow>
      </SettingsSection>

      <SettingsSection title={t("senderImagesSection")}>
        <div>
          <SettingsRow id="setting-sender-images" label={t("senderImages")} description={t("senderImagesDescription")} />
          <fieldset className="-mt-2 px-4 pb-4">
            <legend className="sr-only">{t("senderImages")}</legend>
            <div className="flex flex-col gap-2">
              {SENDER_IMAGE_SOURCES.map((source) => (
                <label key={source} className="inline-flex items-center gap-2 text-sm">
                  <input
                    type="checkbox"
                    checked={senderImages.includes(source)}
                    disabled={source !== "contacts" && serverSourcesOff}
                    onChange={(e) =>
                      updatePrefs.mutate({
                        sender_images: senderImagesSetting(
                          e.target.checked ? [...senderImages, source] : senderImages.filter((x) => x !== source),
                        ),
                      })
                    }
                    className="rounded border-border"
                  />
                  {senderImageLabels[source]}
                </label>
              ))}
            </div>
            {serverSourcesOff && <p className="mt-2 text-xs text-muted-foreground">{t("senderImagesServerOff")}</p>}
          </fieldset>
        </div>
        <div>
          <SettingsRow id="setting-list-avatars" label={t("listAvatars")} description={t("listAvatarsDescription")} />
          <fieldset className="-mt-2 px-4 pb-4">
            <legend className="sr-only">{t("listAvatars")}</legend>
            <div className="flex flex-wrap gap-x-5 gap-y-2">
              <label className="inline-flex items-center gap-2 text-sm">
                <input
                  type="checkbox"
                  checked={showListAvatars(prefs, true)}
                  onChange={(e) => updatePrefs.mutate({ list_avatars_phone: e.target.checked })}
                  className="rounded border-border"
                />
                {t("listAvatarsPhone")}
              </label>
              <label className="inline-flex items-center gap-2 text-sm">
                <input
                  type="checkbox"
                  checked={showListAvatars(prefs, false)}
                  onChange={(e) => updatePrefs.mutate({ list_avatars_wide: e.target.checked })}
                  className="rounded border-border"
                />
                {t("listAvatarsWide")}
              </label>
            </div>
          </fieldset>
        </div>
      </SettingsSection>

      <RemoteImagesSection />

      <SettingsSection title={t("keyboard")}>
        <SettingsRow id="setting-shortcut-set" label={t("shortcutSet")} description={t("shortcutSetDescription")}>
          <select
            aria-label={t("shortcutSet")}
            value={isShortcutPreset(prefs.keyboard_shortcuts) ? prefs.keyboard_shortcuts : DEFAULT_SHORTCUT_PRESET}
            onChange={(e) => {
              if (isShortcutPreset(e.target.value)) setShortcutPreset(e.target.value);
            }}
            className={selectClass}
          >
            {SHORTCUT_PRESETS.map((p) => (
              <option key={p} value={p}>
                {ts(`presets.${p}`)}
              </option>
            ))}
          </select>
        </SettingsRow>
        <SettingsRow id="setting-shortcuts" label={t("shortcuts")} description={t("shortcutsDescription")}>
          <Button variant="outline" size="sm" onClick={() => useUiStore.getState().setShortcutsOpen(true)}>
            <Keyboard className="size-4" /> {tc("show")}
          </Button>
        </SettingsRow>
      </SettingsSection>

      <ResetButton onClick={reset} />
    </SettingsPage>
  );
}

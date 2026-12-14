"use client";

import { useDisplayPreferences, parseMobileNavTabs } from "@/hooks/useDisplayPreferences";
import {
  DEFAULT_SWIPE_LEFT,
  DEFAULT_SWIPE_RIGHT,
  parseSwipeAction,
  swipeActionLabel,
  SWIPE_ACTIONS,
  DEFAULT_READER_SWIPE_LEFT,
  DEFAULT_READER_SWIPE_RIGHT,
  parseReaderSwipeAction,
  readerSwipeActionLabel,
  READER_SWIPE_ACTIONS,
} from "@/lib/swipe";
import { CheckRow, ResetButton, SettingsBlock, SettingsLoading, SettingsPage, SettingsRow, SettingsSection, selectClass } from "./SettingsUi";
import { useSavePrefs, type PrefsPatch } from "./useSavePrefs";
import { useTranslations } from "@/lib/i18n";
import { useFilesEnabled } from "@/hooks/useFiles";

const OPTIONAL_TABS = ["calendar", "contacts", "tasks", "files", "search"] as const;

/** Settings → Mobile: swipes and the bottom navigation on phones. */
export function MobileSettings() {
  const { data: prefs, isLoading } = useDisplayPreferences();
  const save = useSavePrefs();
  const t = useTranslations("settings.mobile");
  const tn = useTranslations("nav");
  const filesOn = useFilesEnabled();

  if (isLoading) return <SettingsLoading label={t("loading")} />;
  if (!prefs) return null;

  const listOptions = SWIPE_ACTIONS.map((a) => ({ value: a, label: swipeActionLabel(a) }));
  const readerOptions = READER_SWIPE_ACTIONS.map((a) => ({ value: a, label: readerSwipeActionLabel(a) }));

  const enabledTabs = parseMobileNavTabs(prefs.mobile_nav_tabs);
  const composeInTabs = (prefs.mobile_compose ?? "fab") === "tab";
  // At most 3 optional tabs; compose counts when it is one.
  const optionalCount = enabledTabs.filter((t) => t !== "compose" && (t !== "files" || filesOn)).length + (composeInTabs ? 1 : 0);
  const atMax = optionalCount >= 3;

  const toggleTab = (tab: string) => {
    const next = enabledTabs.includes(tab) ? enabledTabs.filter((t) => t !== tab) : [...enabledTabs, tab];
    save({ mobile_nav_tabs: JSON.stringify(next) });
  };

  const select = (key: keyof PrefsPatch, value: string, opts: { value: string; label: string }[], label: string) => (
    <select aria-label={label} value={value} onChange={(e) => save({ [key]: e.target.value })} className={selectClass}>
      {opts.map((o) => (
        <option key={o.value} value={o.value}>
          {o.label}
        </option>
      ))}
    </select>
  );

  const reset = () =>
    save({
      swipe_right: DEFAULT_SWIPE_RIGHT,
      swipe_left: DEFAULT_SWIPE_LEFT,
      reader_swipe_right: DEFAULT_READER_SWIPE_RIGHT,
      reader_swipe_left: DEFAULT_READER_SWIPE_LEFT,
      mobile_nav_tabs: null,
      mobile_compose: null,
    });

  return (
    <SettingsPage title={t("title")} description={t("description")}>
      <SettingsSection
        id="setting-swipe-list"
        title={t("swipeActions")}
        description={t("swipeActionsDescription")}
      >
        <SettingsRow label={t("swipeRight")}>
          {select("swipe_right", parseSwipeAction(prefs.swipe_right, DEFAULT_SWIPE_RIGHT), listOptions, t("swipeRight"))}
        </SettingsRow>
        <SettingsRow label={t("swipeLeft")}>
          {select("swipe_left", parseSwipeAction(prefs.swipe_left, DEFAULT_SWIPE_LEFT), listOptions, t("swipeLeft"))}
        </SettingsRow>
      </SettingsSection>

      <SettingsSection
        id="setting-swipe-reader"
        title={t("swipeReader")}
        description={t("swipeReaderDescription")}
      >
        <SettingsRow label={t("swipeRight")}>
          {select(
            "reader_swipe_right",
            parseReaderSwipeAction(prefs.reader_swipe_right, DEFAULT_READER_SWIPE_RIGHT),
            readerOptions,
            t("swipeRightReader"),
          )}
        </SettingsRow>
        <SettingsRow label={t("swipeLeft")}>
          {select(
            "reader_swipe_left",
            parseReaderSwipeAction(prefs.reader_swipe_left, DEFAULT_READER_SWIPE_LEFT),
            readerOptions,
            t("swipeLeftReader"),
          )}
        </SettingsRow>
      </SettingsSection>

      <SettingsSection title={t("bottomNav")} description={t("bottomNavDescription")}>
        <SettingsBlock id="setting-mobile-nav" label={t("tabs")} description={t("tabsDescription")}>
          <div className="divide-y divide-border">
            {OPTIONAL_TABS.filter((tab) => tab !== "files" || filesOn).map((tab) => {
              const checked = enabledTabs.includes(tab);
              return (
                <CheckRow key={tab} checked={checked} disabled={!checked && atMax} onChange={() => toggleTab(tab)}>
                  {tn(tab)}
                </CheckRow>
              );
            })}
            <div id="setting-mobile-compose" className="scroll-mt-6">
              <CheckRow
                checked={composeInTabs}
                disabled={!composeInTabs && atMax}
                onChange={() => save({ mobile_compose: composeInTabs ? "fab" : "tab" })}
                hint={t("composeHint")}
              >
                {tn("compose")}
              </CheckRow>
            </div>
          </div>
        </SettingsBlock>
      </SettingsSection>

      <ResetButton onClick={reset} />
    </SettingsPage>
  );
}

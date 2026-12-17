"use client";
import { useIsCompactDesktop } from "@/hooks/useMediaQuery";

import { ChevronDown, ChevronUp } from "lucide-react";
import {
  useDisplayPreferences,
  orderedMobileTabs,
  serializeMobileTabs,
  MOBILE_TAB_PRODUCTS,
  useMaxBarTabs,
  type MobileTabProduct,
} from "@/hooks/useDisplayPreferences";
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
import { useNotebookEnabled } from "@/hooks/useNotebook";
import { useChatConnected } from "@/hooks/useChat";
import { cn } from "@/lib/utils";

const moveButtonClass =
  "flex size-8 items-center justify-center rounded-md text-muted-foreground transition-colors hover:bg-accent hover:text-foreground disabled:pointer-events-none disabled:opacity-30";

/** Settings → Mobile: swipes and the bottom navigation on phones. */
export function MobileSettings() {
  const { data: prefs, isLoading } = useDisplayPreferences();
  const save = useSavePrefs();
  const maxTabs = useMaxBarTabs();
  const t = useTranslations("settings.mobile");
  const tn = useTranslations("nav");
  const filesOn = useFilesEnabled();
  const notesOn = useNotebookEnabled();
  // This screen's layout has the tab bar but no floating button: Compose is always a tab here.
  const compactLayout = useIsCompactDesktop();
  const chatOn = useChatConnected();

  if (isLoading) return <SettingsLoading label={t("loading")} />;
  if (!prefs) return null;

  const listOptions = SWIPE_ACTIONS.map((a) => ({ value: a, label: swipeActionLabel(a) }));
  const readerOptions = READER_SWIPE_ACTIONS.map((a) => ({ value: a, label: readerSwipeActionLabel(a) }));

  const composeInTabs = (prefs.mobile_compose ?? "fab") === "tab";
  // The chosen tabs in their order; Files and Notes kept even when the server has them off, so saving keeps them.
  const chosen = orderedMobileTabs(prefs.mobile_nav_tabs, { compose: composeInTabs, files: true, notes: true });
  const shown = (tab: MobileTabProduct) => (tab !== "files" || filesOn) && (tab !== "notes" || notesOn);
  const rows: MobileTabProduct[] = [...chosen, ...MOBILE_TAB_PRODUCTS.filter((tab) => !chosen.includes(tab))].filter(shown);
  // Where each chosen tab lands on this screen: Mail (and Chat) come first; past its number of tabs the last place is More.
  const fixedCount = chatOn ? 2 : 1;
  const onBar = chosen.filter(shown);
  const overflow = fixedCount + onBar.length > maxTabs;
  const placeOf = (tab: MobileTabProduct) => (fixedCount + onBar.indexOf(tab) < maxTabs - 1 ? "onBar" : "underMore");

  const saveOrder = (next: MobileTabProduct[], patch: PrefsPatch = {}) =>
    save({ mobile_nav_tabs: serializeMobileTabs(next), ...patch });

  const toggleTab = (tab: MobileTabProduct) => {
    const on = chosen.includes(tab);
    const next = on ? chosen.filter((t) => t !== tab) : [...chosen, tab];
    saveOrder(next, tab === "compose" ? { mobile_compose: on ? "fab" : "tab" } : {});
  };

  // Up or down past the neighbour shown (a hidden Files or Notes row is skipped).
  const move = (tab: MobileTabProduct, by: -1 | 1) => {
    const i = onBar.indexOf(tab);
    const other = onBar[i + by];
    if (other === undefined) return;
    const next = [...chosen];
    const a = next.indexOf(tab);
    const b = next.indexOf(other);
    [next[a], next[b]] = [next[b], next[a]];
    saveOrder(next);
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
        <SettingsBlock
          id="setting-mobile-nav"
          label={t("tabs")}
          description={
            <>
              {t("tabsDescription", { mail: tn("mail"), chat: tn("chat") })} {t("tabsMoreHint")}
            </>
          }
        >
          <ul className="divide-y divide-border" aria-label={t("tabs")}>
            {rows.map((tab) => {
              const checked = chosen.includes(tab);
              const i = onBar.indexOf(tab);
              const row = (
                <CheckRow
                  checked={checked || (tab === "compose" && compactLayout)}
                  disabled={tab === "compose" && compactLayout}
                  onChange={() => toggleTab(tab)}
                  hint={tab === "compose" ? t(compactLayout ? "composeAlwaysHint" : "composeHint") : undefined}
                >
                  {tn(tab)}
                </CheckRow>
              );
              return (
                <li
                  key={tab}
                  id={tab === "compose" ? "setting-mobile-compose" : undefined}
                  className="flex scroll-mt-6 items-center gap-2"
                >
                  <div className="min-w-0 flex-1">{row}</div>
                  {checked && overflow && (
                    <span
                      data-tab-place={placeOf(tab)}
                      className={cn(
                        "shrink-0 rounded-full px-2 py-0.5 text-[11px] font-medium",
                        placeOf(tab) === "onBar" ? "bg-primary/10 text-primary" : "bg-muted text-muted-foreground",
                      )}
                    >
                      {t(placeOf(tab))}
                    </span>
                  )}
                  {checked && (
                    <span className="flex shrink-0">
                      <button
                        type="button"
                        className={moveButtonClass}
                        aria-label={t("moveUp", { tab: tn(tab) })}
                        disabled={i <= 0}
                        onClick={() => move(tab, -1)}
                      >
                        <ChevronUp className="size-4" />
                      </button>
                      <button
                        type="button"
                        className={moveButtonClass}
                        aria-label={t("moveDown", { tab: tn(tab) })}
                        disabled={i < 0 || i >= onBar.length - 1}
                        onClick={() => move(tab, 1)}
                      >
                        <ChevronDown className="size-4" />
                      </button>
                    </span>
                  )}
                </li>
              );
            })}
          </ul>
        </SettingsBlock>
      </SettingsSection>

      <ResetButton onClick={reset} />
    </SettingsPage>
  );
}

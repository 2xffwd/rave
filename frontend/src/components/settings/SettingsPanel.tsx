"use client";

import { useEffect, useRef, useState, type ReactNode } from "react";
import { AnimatePresence } from "framer-motion";
import { ChevronLeft, LogOut } from "lucide-react";
import { useUiStore } from "@/stores/useUiStore";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import { createFadeSlideVariants } from "@/lib/motion/variants";
import { useServerCapability } from "@/hooks/usePgp";
import {
  availableGroups,
  DEFAULT_SETTINGS_TAB,
  settingsTab,
  type SettingsEntry,
  type SettingsRequirement,
  type SettingsTabId,
} from "@/lib/settingsRegistry";
import { useTranslations } from "@/lib/i18n";
import { useSettingsTarget } from "@/lib/settingsTarget";
import { SettingsNav } from "./SettingsNav";
import { AppearanceSettings } from "./AppearanceSettings";
import { ReadingSettings } from "./ReadingSettings";
import { ComposingSettings } from "./ComposingSettings";
import { MobileSettings } from "./MobileSettings";
import { SearchSettings } from "./SearchSettings";
import { NotificationSettings } from "./NotificationSettings";
import { TemplateSettings } from "./TemplateSettings";
import { TagsSettings } from "./TagsSettings";
import { FiltersSettings } from "./FiltersSettings";
import { VacationSettings } from "./VacationSettings";
import { CalendarSettings } from "./CalendarSettings";
import { ContactsSettings } from "./ContactsSettings";
import { SignInSettings } from "./SignInSettings";
import { AccountsSettings } from "./accounts/AccountsSettings";
import { SecuritySettings } from "./SecuritySettings";
import { PgpSettings } from "./PgpSettings";
import { StatusSettings } from "./StatusSettings";
import { UsersSettings } from "./admin/UsersSettings";
import { AboutSettings } from "./AboutSettings";
import { useAuthStore } from "@/stores/useAuthStore";
import { isNativeApp } from "@/lib/nativeBridge";
import { DemoTabNotice } from "@/components/shared/DemoLocked";
import { AgentsSettings } from "./AgentsSettings";
import { WebhooksSettings } from "./WebhooksSettings";
import { ChatSettings } from "./ChatSettings";
import { useChatSettingsShown } from "@/hooks/useChat";
import { useSignOut } from "@/hooks/useSignOut";
import { AccountSwitcher } from "@/components/accounts/AccountSwitcher";

const TAB_CONTENT: Record<SettingsTabId, () => ReactNode> = {
  appearance: () => <AppearanceSettings />,
  reading: () => <ReadingSettings />,
  composing: () => <ComposingSettings />,
  mobile: () => <MobileSettings />,
  search: () => <SearchSettings />,
  notifications: () => <NotificationSettings />,
  accounts: () => <AccountsSettings />,
  templates: () => <TemplateSettings />,
  tags: () => <TagsSettings />,
  filters: () => <FiltersSettings />,
  vacation: () => <VacationSettings />,
  calendars: () => <CalendarSettings />,
  contacts: () => <ContactsSettings />,
  chat: () => <ChatSettings />,
  signin: () => <SignInSettings />,
  security: () => <SecuritySettings />,
  agents: () => <AgentsSettings />,
  webhooks: () => <WebhooksSettings />,
  pgp: () => <PgpSettings />,
  status: () => <StatusSettings />,
  users: () => <UsersSettings />,
  about: () => <AboutSettings />,
};

/**
 * Tabs the public demo turns off (the server refuses what they are for): the
 * tab is listed, but shows one card saying what it is for instead of its
 * controls, so nothing in it can be used.
 */
const DEMO_OFF_TABS = { signin: "tabSignin", security: "tabSecurity", notifications: "tabNotifications" } as const;

/**
 * Settings: a grouped sidebar with search beside the open tab. On phones the
 * groups are a page of their own (#/settings) and each tab opens as a subpage
 * (#/settings/<tab>) with a back arrow.
 */
export function SettingsPanel() {
  const t = useTranslations("settings.panel");
  const setViewMode = useUiStore((s) => s.setViewMode);
  const effectiveAnimationMode = useUiStore((s) => s.effectiveAnimationMode);
  const storedTab = useUiStore((s) => s.settingsTab);
  const setSettingsTab = useUiStore((s) => s.setSettingsTab);
  const pgp = useServerCapability("pgp");
  const passwordChange = useServerCapability("password_change", false);
  const fetchAccounts = useServerCapability("fetch_accounts", false);
  const identitySmtp = useServerCapability("identity_smtp", false);
  const adminCapable = useServerCapability("admin", false);
  const demo = useServerCapability("demo", false);
  const mcp = useServerCapability("mcp", false);
  const webhooks = useServerCapability("webhooks", false);
  const chat = useChatSettingsShown();
  const td = useTranslations("demo");
  const isAdmin = useAuthStore((s) => s.accounts.find((a) => a.id === s.activeAccountId)?.isAdmin ?? false);
  const has = (r: SettingsRequirement) =>
    r === "pgp"
      ? pgp
      : r === "fetch_accounts"
        ? fetchAccounts
        : r === "identity_smtp"
          ? identitySmtp
          : r === "admin"
            ? adminCapable && isAdmin
            : r === "browser"
              ? !isNativeApp()
              : r === "mcp"
                ? mcp
                : r === "chat"
                  ? chat
                  : r === "webhooks"
                    ? webhooks
                    : passwordChange;

  const tabs = availableGroups(has).flatMap((g) => g.tabs);
  // "" (or a tab this server does not offer): the phone shows the list of tabs,
  // a wide screen the first tab.
  const openTab = tabs.find((t) => t.id === storedTab)?.id ?? null;
  const shownTab: SettingsTabId = openTab ?? DEFAULT_SETTINGS_TAB;

  // A search result: open its tab, then scroll to its row and flash it once
  // the tab has drawn it (it may still be loading).
  const target = useRef<string | null>(null);
  const [jump, setJump] = useState(0);
  const choose = (entry: SettingsEntry) => {
    target.current = entry.id;
    // A row in a collapsed card (Accounts): the card opens first.
    useSettingsTarget.getState().request(entry.id);
    setSettingsTab(entry.tab);
    setJump((n) => n + 1);
  };
  useEffect(() => {
    if (!target.current) return;
    let tries = 0;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const find = () => {
      const id = target.current;
      const el = id ? document.getElementById(id) : null;
      if (el) {
        target.current = null;
        el.scrollIntoView({ block: "center", behavior: effectiveAnimationMode === "off" ? "auto" : "smooth" });
        el.classList.remove("settings-flash");
        void el.offsetWidth; // restart the animation when chosen again
        el.classList.add("settings-flash");
        el.addEventListener("animationend", () => el.classList.remove("settings-flash"), { once: true });
      } else if (++tries < 60) {
        timer = setTimeout(find, 50);
      } else {
        target.current = null;
      }
    };
    timer = setTimeout(find, 0);
    return () => clearTimeout(timer);
  }, [jump, shownTab, effectiveAnimationMode]);

  const contentVariants = createFadeSlideVariants(effectiveAnimationMode, "y");
  const nav = (variant: "sidebar" | "page") => (
    <SettingsNav variant={variant} activeTab={shownTab} has={has} onSelectTab={setSettingsTab} onChoose={choose} />
  );
  // Sign out at the bottom of the list too: "Sign-in" alone does not read as
  // the place to sign out (#30). Not in the demo, whose sign-in is fixed.
  // With several mailboxes, which one these settings are for, and a switch.
  const signOutButton = demo ? null : (
    <div className="space-y-1">
      <AccountSwitcher openUp />
      <SignOutButton />
    </div>
  );

  return (
    <div className="flex min-w-0 flex-1 overflow-hidden">
      <aside className="hidden w-60 shrink-0 flex-col border-r border-border md:flex lg:w-64">
        <h1 className="px-5 pb-3 pt-5 text-lg font-semibold">{t("title")}</h1>
        <div className="min-h-0 flex-1 overflow-y-auto px-3 pb-6">{nav("sidebar")}</div>
        {signOutButton && <div className="border-t border-border p-3">{signOutButton}</div>}
      </aside>

      <main className="flex min-w-0 flex-1 flex-col overflow-hidden">
        {/* Phones: a header with a back arrow, to the list of tabs or out of Settings. */}
        <div className="flex items-center gap-2 border-b border-border px-4 py-2 md:hidden">
          <button
            type="button"
            aria-label={t("back")}
            onClick={() => (openTab ? setSettingsTab("") : setViewMode("mail"))}
            className="flex size-8 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground active:bg-accent/70"
          >
            <ChevronLeft className="size-5" />
          </button>
          <h1 className="text-lg font-semibold">{openTab ? settingsTab(openTab)?.label : t("title")}</h1>
        </div>

        <div data-settings-scroll className="flex-1 overflow-y-auto px-4 pb-24 pt-5 md:px-8 md:pb-16 md:pt-8">
          {!openTab && (
            <div className="md:hidden">
              {nav("page")}
              {signOutButton && <div className="mt-6 border-t border-border pt-4">{signOutButton}</div>}
            </div>
          )}
          <div className={openTab ? undefined : "hidden md:block"}>
            <AnimatePresence mode="wait" initial={false}>
              <AnimatedDiv
                key={shownTab}
                variants={contentVariants}
                initial="initial"
                animate="animate"
                exit="exit"
              >
                {demo && shownTab in DEMO_OFF_TABS ? (
                  <DemoTabNotice
                    title={settingsTab(shownTab)?.label ?? ""}
                    what={td(DEMO_OFF_TABS[shownTab as keyof typeof DEMO_OFF_TABS])}
                  />
                ) : (
                  TAB_CONTENT[shownTab]()
                )}
              </AnimatedDiv>
            </AnimatePresence>
          </div>
        </div>
      </main>
    </div>
  );
}

/** Sign out of every mailbox in this browser, as Settings → Sign-in does. */
function SignOutButton() {
  const accounts = useAuthStore((s) => s.accounts);
  const t = useTranslations("settings.account");
  const { signOut, signingOut } = useSignOut();
  return (
    <button
      type="button"
      onClick={signOut}
      disabled={signingOut}
      data-testid="settings-sign-out"
      className="flex w-full items-center gap-3 rounded-md px-3 py-2 text-sm text-muted-foreground hover:bg-accent hover:text-foreground disabled:opacity-50"
    >
      <LogOut className="size-4" />
      {accounts.length > 1 ? t("signOutAll") : t("signOut")}
    </button>
  );
}

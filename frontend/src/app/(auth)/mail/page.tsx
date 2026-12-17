"use client";

import { useAppUpdate } from "@/hooks/useAppUpdate";
import { useMailtoLaunch } from "@/hooks/useMailtoLaunch";
import { useShareLaunch } from "@/hooks/useShareLaunch";
import { useWebcalLaunch } from "@/hooks/useWebcalLaunch";
import { SubscriptionDialog } from "@/components/calendar/SubscriptionDialog";
import { OAuthConsentDialog } from "@/components/shared/OAuthConsentDialog";
import { MakeTaskDialog } from "@/components/tasks/MakeTaskDialog";
import dynamic from "next/dynamic";
import { useChatShareStore } from "@/stores/useChatShareStore";
import { useNativeCompose } from "@/hooks/useNativeBridge";
import { useMemo } from "react";
import { AnimatePresence, motion } from "framer-motion";
import { ThreePanelLayout } from "@/components/shared/ThreePanelLayout";
import { NavRail } from "@/components/shared/NavRail";
import { BottomTabBar, useBottomTabs } from "@/components/shared/BottomTabBar";
import { ComposeFab } from "@/components/shared/ComposeFab";
import { FolderTree } from "@/components/mail/FolderTree";
import { MessageList } from "@/components/mail/MessageList";
import { BulkJobProgress } from "@/components/mail/BulkJobProgress";
import { FilterSuggestionPrompt } from "@/components/mail/FilterSuggestionPrompt";
import { ReadingPane } from "@/components/mail/ReadingPane";
import {
  CalendarPanel,
  ChatPanel,
  CommandPalette,
  ContactsPanel,
  FilesPanel,
  GlobalSearch,
  NotesPanel,
  SettingsPanel,
  TasksPanel,
  usePreloadLazyPanels,
} from "@/components/shared/LazyPanels";
import { useUiStore } from "@/stores/useUiStore";
import type { UiState } from "@/stores/useUiStore";
import { useKeyboardShortcuts } from "@/hooks/useKeyboardShortcuts";
import { useWebSocket } from "@/hooks/useWebSocket";
import { useNotifications } from "@/hooks/useNotifications";
import { useMobileNav } from "@/hooks/useMobileNav";
import { WsContext } from "@/lib/ws-context";
import { NotificationBanner } from "@/components/shared/NotificationBanner";
import { LiveUpdatesNotice } from "@/components/shared/LiveUpdatesNotice";
import { KeyboardShortcuts } from "@/components/shared/KeyboardShortcuts";
import { PreferencesLoader } from "@/components/PreferencesLoader";
import { ErrorBoundary } from "@/components/shared/ErrorBoundary";
import { EditorSlot } from "@/components/files/EditorSlot";
import { useDocumentTitle } from "@/hooks/useDocumentTitle";
import { useUrlSync } from "@/hooks/useUrlSync";

/** "New mail" or "Send in chat…" for a share: loaded only when there is one. */
const ShareToChat = dynamic(() => import("@/components/chat/ShareToChat").then((m) => m.ShareToChat), { ssr: false });

export default function MailPage() {
  const viewMode = useUiStore((s: UiState) => s.viewMode);
  const shareChoice = useChatShareStore((s) => s.choice !== null);
  const effectiveAnimationMode = useUiStore((s: UiState) => s.effectiveAnimationMode);
  const bottomTabs = useBottomTabs();
  useKeyboardShortcuts();
  useDocumentTitle();
  useAppUpdate();
  useMailtoLaunch();
  useShareLaunch();
  useWebcalLaunch();
  useNativeCompose();
  useUrlSync();
  useMobileNav();
  usePreloadLazyPanels();
  const { showBanner, requestPermission, dismissBanner, handleEvent } = useNotifications();
  const { status: wsStatus, failCount: wsFailCount, liveUpdatesFailing } = useWebSocket(handleEvent);

  const wsContextValue = useMemo(
    () => ({ status: wsStatus, failCount: wsFailCount, liveUpdatesFailing }),
    [wsStatus, wsFailCount, liveUpdatesFailing],
  );

  const shouldAnimateViews = effectiveAnimationMode !== "off";

  let viewContent: React.ReactNode;
  if (viewMode === "contacts") {
    viewContent = (
      <div className="flex h-full min-h-0 w-full overflow-hidden">
        <ContactsPanel />
      </div>
    );
  } else if (viewMode === "calendar") {
    viewContent = (
      <div className="flex h-full min-h-0 w-full overflow-hidden">
        <CalendarPanel />
      </div>
    );
  } else if (viewMode === "tasks") {
    viewContent = (
      <div className="flex h-full min-h-0 w-full overflow-hidden">
        <TasksPanel />
      </div>
    );
  } else if (viewMode === "files") {
    viewContent = (
      <div className="flex h-full min-h-0 w-full overflow-hidden">
        <FilesPanel />
      </div>
    );
  } else if (viewMode === "notes") {
    viewContent = (
      <div className="flex h-full min-h-0 w-full overflow-hidden">
        <NotesPanel />
      </div>
    );
  } else if (viewMode === "chat") {
    viewContent = (
      <div className="flex h-full min-h-0 w-full overflow-hidden">
        <ChatPanel />
      </div>
    );
  } else if (viewMode === "settings") {
    viewContent = (
      <div className="flex h-full min-h-0 w-full overflow-hidden">
        <SettingsPanel />
      </div>
    );
  } else {
    viewContent = (
      <ThreePanelLayout
        sidebar={<FolderTree />}
        messageList={<MessageList />}
        readingPane={<ReadingPane />}
      />
    );
  }

  const tabBarPadding =
    bottomTabs.length > 1 ? "pb-[calc(env(safe-area-inset-bottom)+56px)] lg:pb-0" : "pb-[env(safe-area-inset-bottom)] lg:pb-0";

  const content = shouldAnimateViews ? (
    <AnimatePresence mode="sync" initial={false}>
      <motion.div
        key={viewMode}
        data-testid={`mail-view-transition-${viewMode}`}
        className={`absolute inset-0 ${tabBarPadding}`}
        initial={{ opacity: 0, x: 6 }}
        animate={{ opacity: 1, x: 0, transition: { duration: 0.18, ease: [0.2, 0, 0, 1] as const } }}
        exit={{ opacity: 0, x: -4, transition: { duration: 0.12, ease: [0.2, 0, 0, 1] as const } }}
      >
        {viewContent}
      </motion.div>
    </AnimatePresence>
  ) : (
    <div data-testid={`mail-view-static-${viewMode}`} className={`h-full min-h-0 ${tabBarPadding}`}>
      {viewContent}
    </div>
  );

  return (
    <WsContext.Provider value={wsContextValue}>
      <PreferencesLoader />
      {showBanner && <NotificationBanner onEnable={requestPermission} onDismiss={dismissBanner} />}
      {/* Same place as the notification banner: one at a time. */}
      {liveUpdatesFailing && !showBanner && <LiveUpdatesNotice />}
      {/* Pinned to the viewport: the document itself never scrolls (on phones it
          could, which moved the calendar header out of view). */}
      <div className="fixed inset-0 flex overflow-hidden" style={{ top: "var(--demo-banner-h, 0px)" }}>
        <NavRail />
        <div className="relative min-w-0 flex-1">
          <ErrorBoundary>{content}</ErrorBoundary>
          <EditorSlot />
        </div>
        <BottomTabBar />
        <ComposeFab />
      </div>
      <BulkJobProgress />
      <FilterSuggestionPrompt />
      <KeyboardShortcuts />
      <CommandPalette />
      <GlobalSearch />
      <SubscriptionDialog />
      <OAuthConsentDialog />
      <MakeTaskDialog />
      {shareChoice && <ShareToChat />}
    </WsContext.Provider>
  );
}

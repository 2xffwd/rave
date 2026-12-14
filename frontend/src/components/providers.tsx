"use client";

import { QueryClientProvider, useQueryClient } from "@tanstack/react-query";
import { LazyMotion, domAnimation } from "framer-motion";
import { useEffect, useState } from "react";
import { Toaster } from "sonner";
import { I18nProvider } from "@/components/I18nProvider";
import { ConfirmDialogHost } from "@/components/shared/ConfirmDialog";
import { MotionProvider } from "@/lib/motion/MotionProvider";
import { clearThemeTransitionArtifacts } from "@/lib/motion/theme-spread";
import { makeQueryClient } from "@/lib/query-client";
import { restoreCache, startPersisting } from "@/lib/persistCache";
import { useAuthStore } from "@/stores/useAuthStore";
import { useNativeBridge } from "@/hooks/useNativeBridge";
import { useMediaQuery } from "@/hooks/useMediaQuery";
import { refreshOpenedView } from "@/lib/mailResume";

const THEME_STORAGE_KEY = "rav-theme";

function ThemeInitializer() {
  useEffect(() => {
    clearThemeTransitionArtifacts();
    const stored = localStorage.getItem(THEME_STORAGE_KEY);
    if (stored === "dark") {
      document.documentElement.classList.add("dark");
    } else if (stored === "light") {
      document.documentElement.classList.remove("dark");
    } else {
      const prefersDark = window.matchMedia("(prefers-color-scheme: dark)").matches;
      document.documentElement.classList.toggle("dark", prefersDark);
    }
  }, []);

  return null;
}

/** Registers sw.js and opens the message a notification click asks for. */
function ServiceWorkerRegistrar() {
  const queryClient = useQueryClient();
  useEffect(() => {
    if (!("serviceWorker" in navigator) || !window.isSecureContext) return;
    const base = process.env.NEXT_PUBLIC_BASE_PATH || "";
    navigator.serviceWorker.register(`${base}/sw.js`, { scope: `${base}/` }).catch(() => {});
    const onMessage = (e: MessageEvent) => {
      if (e.data?.type === "rav-open" && typeof e.data.hash === "string" && e.data.hash) {
        refreshOpenedView(queryClient, e.data.hash);
        window.location.hash = e.data.hash;
      }
    };
    navigator.serviceWorker.addEventListener("message", onMessage);
    return () => navigator.serviceWorker.removeEventListener("message", onMessage);
  }, [queryClient]);

  return null;
}

/** The Android app's bridge (only inside the app; see lib/nativeBridge). */
function NativeBridge() {
  useNativeBridge();
  return null;
}

/**
 * Loads the active account's saved query cache before the app renders (at most
 * RESTORE_WAIT_MS), then keeps saving it. See lib/persistCache.ts.
 */
const RESTORE_WAIT_MS = 400;

function CachePersistence({ children }: { children: React.ReactNode }) {
  const queryClient = useQueryClient();
  const accountId = useAuthStore((s) => s.activeAccountId);
  const [restoredFor, setRestoredFor] = useState<string | null>(null);
  // The static HTML was rendered without an account (no localStorage on the
  // server). Hiding the children already during hydration made React's tree
  // differ from that HTML, and the server's "Loading..." spinner stayed in the
  // page behind the app. So the first (hydration) render matches the HTML, and
  // the wait for the cache starts after it.
  const [hydrated, setHydrated] = useState(false);
  useEffect(() => setHydrated(true), []); // eslint-disable-line react-hooks/set-state-in-effect -- render once like the server before gating

  useEffect(() => {
    if (!accountId) return;
    let cancelled = false;
    const done = () => {
      if (!cancelled) setRestoredFor(accountId);
    };
    const timeout = setTimeout(done, RESTORE_WAIT_MS);
    void restoreCache(queryClient, accountId).finally(() => {
      clearTimeout(timeout);
      done();
    });
    const stop = startPersisting(queryClient, accountId);
    return () => {
      cancelled = true;
      clearTimeout(timeout);
      stop();
    };
  }, [accountId, queryClient]);

  if (hydrated && accountId && restoredFor !== accountId) return null;
  return <>{children}</>;
}

export function Providers({ children }: { children: React.ReactNode }) {
  const [queryClient] = useState(() => makeQueryClient());
  return (
    <QueryClientProvider client={queryClient}>
      <I18nProvider>
        <ThemeInitializer />
        <ServiceWorkerRegistrar />
        <NativeBridge />
        <LazyMotion features={domAnimation}>
          <MotionProvider>
            <CachePersistence>{children}</CachePersistence>
          </MotionProvider>
        </LazyMotion>
        <AppToaster />
        <ConfirmDialogHost />
      </I18nProvider>
    </QueryClientProvider>
  );
}

/**
 * Toasts at the bottom centre. Below `lg` the bottom tab bar is there, so
 * they sit above it (as the compose button does) and never cover the tabs:
 * going through mail with the Mail tab and a toast after each Delete must
 * not wait for the toast to go.
 */
function AppToaster() {
  const wide = useMediaQuery("(min-width: 1024px)");
  const aboveTabs = "calc(env(safe-area-inset-bottom) + 72px)";
  return (
    <Toaster
      position="bottom-center"
      offset={wide ? undefined : { bottom: aboveTabs }}
      mobileOffset={{ bottom: aboveTabs }}
      toastOptions={{
        className: "!bg-foreground !text-background !border-border !shadow-lg !rounded-lg !text-sm",
      }}
    />
  );
}

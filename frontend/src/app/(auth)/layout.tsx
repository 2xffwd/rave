"use client";

import { useEffect, useState } from "react";
import { useRouter } from "next/navigation";
import { fetchAccounts } from "@/lib/api";
import { loginUrlKeepingView } from "@/lib/urlState";
import { stashMailtoFromLocation } from "@/lib/mailto";
import { stashShareFromLocation } from "@/lib/shareTarget";
import { stashAuthorizeFromLocation } from "@/lib/oauthAuthorize";
import { useAuthStore } from "@/stores/useAuthStore";
import { ComposeDialog } from "@/components/shared/LazyPanels";
import { ForcedPasswordChange } from "@/components/shared/ForcedPasswordChange";
import { useTranslations } from "@/lib/i18n";
import { DemoBanner } from "@/components/shared/DemoBanner";

export default function AuthLayout({
  children,
}: {
  children: React.ReactNode;
}) {
  const router = useRouter();
  const t = useTranslations("shell");
  const setAccounts = useAuthStore((s) => s.setAccounts);
  const existingAccounts = useAuthStore((s) => s.accounts);
  // With an account remembered from last time, show the app at once (from the
  // saved cache) and check the accounts alongside the first requests, instead
  // of a spinner until /auth/accounts has answered and only then asking for
  // folders. If the check finds no session, it goes to the login page.
  const rememberedAccount = useAuthStore((s) => s.activeAccountId);
  const mustChangePassword = useAuthStore(
    (s) => s.accounts.find((a) => a.id === s.activeAccountId)?.mustChangePassword ?? false,
  );
  const [authenticated, setAuthenticated] = useState(existingAccounts.length > 0);
  const [verified, setVerified] = useState(existingAccounts.length > 0);

  // After hydration (the static HTML has no localStorage): the remembered
  // account lets the app render right away.
  useEffect(() => {
    if (rememberedAccount) setAuthenticated(true); // eslint-disable-line react-hooks/set-state-in-effect -- localStorage is only readable after hydration
  }, [rememberedAccount]);

  // A mailto: link, a share or an app's OAuth request this page was opened
  // with is kept before any redirect to the login page (the mail page opens
  // it once signed in). An OAuth request only on the mail page, where the
  // server sends it (lib/oauthAuthorize).
  useEffect(() => {
    stashMailtoFromLocation();
    stashShareFromLocation();
    stashAuthorizeFromLocation();
  }, []);

  useEffect(() => {
    if (verified) return;

    let cancelled = false;
    fetchAccounts()
      .then((data) => {
        if (!cancelled) {
          if (data.accounts.length > 0) {
            setAccounts(data.accounts);
            setAuthenticated(true);
            setVerified(true);
          } else {
            router.replace(loginUrlKeepingView());
          }
        }
      })
      .catch(() => {
        if (!cancelled) router.replace(loginUrlKeepingView());
      });
    return () => {
      cancelled = true;
    };
  }, [router, setAccounts, verified]);

  if (!authenticated) {
    return (
      <div className="flex h-screen items-center justify-center bg-background">
        <div className="flex flex-col items-center gap-3">
          <div className="size-8 animate-spin rounded-full border-4 border-muted border-t-primary" />
          <p className="text-sm text-muted-foreground">{t("loading")}</p>
        </div>
      </div>
    );
  }

  // An administrator's one-time password: nothing else until it is changed.
  if (mustChangePassword) return <ForcedPasswordChange />;

  return (
    <>
      <DemoBanner />
      {children}
      <ComposeDialog />
    </>
  );
}

"use client";

import { useServerCapability } from "@/hooks/usePgp";
import { useChatSettingsShown } from "@/hooks/useChat";
import { isNativeApp } from "@/lib/nativeBridge";
import type { SettingsRequirement } from "@/lib/settingsRegistry";
import { useAuthStore } from "@/stores/useAuthStore";

/** Whether this server and account have what a settings tab or setting needs (see SettingsRequirement). */
export function useSettingsRequirements(): (r: SettingsRequirement) => boolean {
  const pgp = useServerCapability("pgp");
  const passwordChange = useServerCapability("password_change", false);
  const fetchAccounts = useServerCapability("fetch_accounts", false);
  const identitySmtp = useServerCapability("identity_smtp", false);
  const adminCapable = useServerCapability("admin", false);
  const mcp = useServerCapability("mcp", false);
  const webhooks = useServerCapability("webhooks", false);
  const filesWebdav = useServerCapability("files_webdav", false);
  const notebook = useServerCapability("notebook", false);
  const chat = useChatSettingsShown();
  const isAdmin = useAuthStore((s) => s.accounts.find((a) => a.id === s.activeAccountId)?.isAdmin ?? false);
  return (r: SettingsRequirement) =>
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
                    : r === "files_webdav"
                      ? filesWebdav
                      : r === "notebook"
                        ? notebook
                        : passwordChange;
}

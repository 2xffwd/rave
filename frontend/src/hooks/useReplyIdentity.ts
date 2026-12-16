"use client";

import { useCallback } from "react";
import { useFetchAccounts } from "@/hooks/useFetchAccounts";
import { useIdentities } from "@/hooks/useIdentities";
import { useServerCapability } from "@/hooks/usePgp";
import { replyIdentityId, type ReplySource } from "@/lib/replyIdentity";
import { useUiStore } from "@/stores/useUiStore";

/**
 * The identity to reply from for a message (see `replyIdentityId`), with the
 * folder and the account's mail being read; null: the default.
 */
export function useReplyIdentity(): (message: ReplySource) => number | null {
  const { data: identities } = useIdentities();
  const fetchEnabled = useServerCapability("fetch_accounts", false);
  const { data: fetchData } = useFetchAccounts({ enabled: fetchEnabled, poll: false });
  const accounts = fetchEnabled ? fetchData?.accounts : undefined;
  const folder = useUiStore((s) => s.activeFolder);
  const source = useUiStore((s) => s.activeSource);
  return useCallback(
    (message: ReplySource) => replyIdentityId(message, identities, accounts ?? [], { folder, source }),
    [identities, accounts, folder, source],
  );
}

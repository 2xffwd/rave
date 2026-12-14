"use client";

import { useMemo } from "react";
import { useAuthStore } from "@/stores/useAuthStore";
import { useFetchAccounts } from "@/hooks/useFetchAccounts";
import { useIdentities } from "@/hooks/useIdentities";
import { useServerCapability } from "@/hooks/usePgp";

/**
 * Your own addresses, lower case: the signed-in account, every identity and
 * the connected (fetched) accounts. Replies leave them out of the recipients.
 */
export function useMyAddresses(): Set<string> {
  const { data: identities } = useIdentities();
  const accountEmail = useAuthStore((s) => s.activeAccount()?.email);
  const fetchEnabled = useServerCapability("fetch_accounts", false);
  const { data: fetchData } = useFetchAccounts({ enabled: fetchEnabled, poll: false });
  const accounts = fetchEnabled ? fetchData?.accounts : undefined;
  return useMemo(() => {
    const set = new Set<string>();
    const add = (a: string | null | undefined) => {
      const v = a?.trim().toLowerCase();
      if (v && v.includes("@")) set.add(v);
    };
    add(accountEmail);
    for (const i of identities ?? []) add(i.email);
    for (const a of accounts ?? []) add(a.username);
    return set;
  }, [identities, accountEmail, accounts]);
}

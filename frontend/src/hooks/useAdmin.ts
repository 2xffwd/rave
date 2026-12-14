"use client";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { apiGet, apiPost, apiPut, downloadViaLink } from "@/lib/api";
import type { AdminLogEntry, AdminUsers, ExportTicket, OneTimePassword } from "@/types/admin";
import { createReauthStore, reauthAt, withReauth } from "@/hooks/useReauth";

/**
 * The admin routes want the password entered again every ten minutes
 * (401 REAUTH_REQUIRED). `adminCall` then asks for it through the dialog in
 * the Users tab (ReauthDialog) and retries once; calls failing together
 * share one dialog.
 */
export const useReauthStore = createReauthStore();

export async function adminCall<T>(fn: () => Promise<T>): Promise<T> {
  return withReauth(useReauthStore, fn);
}

export const reauthenticate = reauthAt("/admin/reauth");

const USERS = ["admin", "users"];
const LOG = ["admin", "log"];

export function useAdminUsers() {
  return useQuery({
    queryKey: USERS,
    queryFn: () => adminCall(() => apiGet<AdminUsers>("/admin/users")),
    retry: false,
  });
}

export function useAdminLog(limit = 50) {
  return useQuery({
    queryKey: [...LOG, limit],
    queryFn: () => adminCall(() => apiGet<{ entries: AdminLogEntry[] }>(`/admin/log?limit=${limit}`)).then((r) => r.entries),
    retry: false,
  });
}

/** After a change the list and the log are read again. */
function useAdminMutation<A, T>(fn: (arg: A) => Promise<T>) {
  const queryClient = useQueryClient();
  return useMutation({
    mutationFn: (arg: A) => adminCall(() => fn(arg)),
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: ["admin"] });
    },
  });
}

const userPath = (login: string, action: string) => `/admin/users/${encodeURIComponent(login)}/${action}`;

export const useAddUser = () => useAdminMutation((login: string) => apiPost<OneTimePassword>("/admin/users", { login }));
export const useResetPassword = () =>
  useAdminMutation((login: string) => apiPost<OneTimePassword>(userPath(login, "reset-password"), {}));
/** Remove a user's two-step verification (they lost their authenticator). */
export const useResetTwoStep = () =>
  useAdminMutation((login: string) =>
    apiPost<{ status: string; totp: boolean; secondFactorPasskeys: number; passkeys: number }>(userPath(login, "reset-two-step"), {}),
  );
export const useSetUserDisabled = () =>
  useAdminMutation(({ login, disabled }: { login: string; disabled: boolean }) =>
    apiPost<{ status: string }>(userPath(login, disabled ? "disable" : "enable"), {}),
  );

/**
 * Export: the server prepares it (re-authentication asked for here, as for
 * any admin call) and returns a one-time ticket; the download itself is a
 * plain link, so the archive goes to disk as it is made.
 */
export const useExportUser = () =>
  useAdminMutation(async (login: string) => {
    const ticket = await apiPost<ExportTicket>(userPath(login, "export"), {});
    downloadViaLink(`/admin/exports/${encodeURIComponent(ticket.token)}`, ticket.fileName);
    return ticket;
  });
/** A user's own Files quota in MB (0: no limit), or null for the server's. */
export const useSetFilesQuota = () =>
  useAdminMutation(({ login, quotaMb }: { login: string; quotaMb: number | null }) =>
    apiPut<{ quotaMb: number | null }>(userPath(login, "files-quota"), { quotaMb }),
  );
/** Delete (mail kept for the grace period); `confirm` is the login typed again. */
export const useDeleteUser = () =>
  useAdminMutation((login: string) =>
    apiPost<{ status: string; deletionPendingAt: number; purgeAt: number }>(userPath(login, "delete"), { confirm: login }),
  );
export const useRestoreUser = () => useAdminMutation((login: string) => apiPost<{ status: string }>(userPath(login, "restore"), {}));
/** Delete now: a deleted user's mail and login removed at once. */
export const usePurgeUser = () =>
  useAdminMutation((login: string) => apiPost<{ status: string }>(userPath(login, "purge"), { confirm: login }));

/** My account → Mailbox: whether an administrator exported this mailbox (until dismissed). */
export function useExportNotice() {
  const queryClient = useQueryClient();
  const query = useQuery({
    queryKey: ["account", "export-notice"],
    queryFn: () => apiGet<{ exportedAt: number | null }>("/account/export-notice"),
    retry: false,
    staleTime: 5 * 60_000,
  });
  const dismiss = useMutation({
    mutationFn: () => apiPost<{ status: string }>("/account/export-notice/dismiss", {}),
    onSuccess: () => queryClient.setQueryData(["account", "export-notice"], { exportedAt: null }),
  });
  return { exportedAt: query.data?.exportedAt ?? null, dismiss: () => dismiss.mutate(), dismissing: dismiss.isPending };
}

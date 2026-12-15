"use client";

import { useState } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Loader2 } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/Dialog";
import { CHAT_BRIDGES_KEY, useRemoveBridgeAccount } from "@/hooks/useChat";
import { useClearHistory, type HistoryRoom } from "@/hooks/useChatHistory";
import { apiGet } from "@/lib/api";
import { useTranslations } from "@/lib/i18n";
import type { BridgeLogin, ChatBridgesResponse } from "@/types/chat";

/** `only`: the user's one login on this network; a portal without a receiver (a group) is shown as its instead of an unknown account. */
export type DisconnectTarget = { bridge: string; network: string; login: BridgeLogin; only?: boolean };
type Room = HistoryRoom & { matched: boolean };

export function DisconnectDialog({ target, onClose }: { target: DisconnectTarget; onClose: () => void }) {
  const { bridge, network, login, only } = target;
  const t = useTranslations("chat");
  const tc = useTranslations("common");
  const settings = useTranslations("settings.chat");
  const logout = useRemoveBridgeAccount(bridge);
  const qc = useQueryClient();
  const clear = useClearHistory();
  const [busy, setBusy] = useState(false);
  const [removed, setRemoved] = useState(0);
  const [failed, setFailed] = useState<Room[] | null>(null);
  const [cleanup, setCleanup] = useState(false);
  const [selection, setSelection] = useState<number[] | null>(null);
  const [progress, setProgress] = useState<{ done: number; total: number } | null>(null);
  const preview = useQuery({
    queryKey: ["chat", "disconnect", bridge, login.id],
    queryFn: () => apiGet<{ rooms: Room[] }>(`/chat/bridges/${encodeURIComponent(bridge)}/logins/${encodeURIComponent(login.id)}/history`),
    enabled: !busy && !failed,
    staleTime: Infinity,
    gcTime: 0,
    retry: false,
  });
  const rooms = failed ?? preview.data?.rooms ?? [];
  const selected = rooms.filter((r) => failed || (cleanup && (selection?.includes(r.history_id) ?? (r.matched && !r.shared))));
  const count = t("selectionCount", { count: selected.length });

  // A logout whose answer was lost (the bridge took longer than Rave waits)
  // may still have happened: the login no longer in the bridge's list counts
  // as logged out, so the cleanup goes on instead of a logout that cannot work.
  const loginGone = async () => {
    const data = await qc
      .fetchQuery({ queryKey: CHAT_BRIDGES_KEY, queryFn: () => apiGet<ChatBridgesResponse>("/chat/bridges"), staleTime: 0 })
      .catch(() => null);
    const current = data?.bridges.find((b) => b.id === bridge);
    return !!current && !current.error && !(current.logins ?? []).some((l) => l.id === login.id);
  };

  const submit = async () => {
    setBusy(true);
    try {
      if (!failed) {
        try {
          await logout.mutateAsync(login.id);
        } catch (error) {
          if (!(await loginGone())) {
            toast.error(settings("removeFailed", { error: (error as Error).message }));
            return;
          }
        }
        toast.success(settings("removed"));
      }
      if (selected.length) {
        setProgress({ done: 0, total: selected.length });
        const remaining = await clear(selected.map((r) => r.history_id), (done, total) => setProgress({ done, total }));
        const total = removed + selected.length - remaining.length;
        if (remaining.length) {
          setRemoved(total);
          setFailed(selected.filter((r) => remaining.includes(r.history_id)));
          return;
        }
        toast.success(t("historyRemovedToast", { count: total }));
      }
      onClose();
    } finally {
      setBusy(false);
      setProgress(null);
    }
  };

  return (
    <Dialog
      title={<span className="break-words">{network} · {login.name || login.id}</span>}
      description={failed
        ? `${settings("removed")} · ${t("historyRemovedCount", { count: removed })} · ${t("historyFailed", { count: failed.length })}`
        : settings("confirmRemove", { name: login.name || login.id, network })}
      dismissable={!busy}
      onClose={onClose}
      testId="disconnect-dialog"
      footer={
        <>
          <span role="status" className="mr-auto text-xs text-muted-foreground">
            {progress && t("historyProgress", progress)}
          </span>
          <Button variant="outline" disabled={busy} onClick={onClose}>{failed ? tc("close") : t("cancel")}</Button>
          <Button variant="destructive" disabled={busy || (cleanup && !selected.length)} onClick={() => void submit()}>
            {busy && <Loader2 className="size-4 animate-spin" />}
            {failed ? t("historyRetry") : cleanup ? t("disconnectClear") : t("disconnectKeep")}
          </Button>
        </>
      }
    >
      <div className="space-y-3 text-sm">
        {!failed && (
          <fieldset className="space-y-1" disabled={busy}>
            <legend className="mb-1 font-medium">{t("disconnectHistoryLabel")}</legend>
            <label className="flex cursor-pointer items-center gap-3 py-1">
              <input type="radio" name="history" className="size-4 shrink-0 cursor-pointer accent-primary"
                checked={!cleanup} onChange={() => setCleanup(false)} />
              {t("disconnectKeep")}
            </label>
            <label className="flex cursor-pointer items-center gap-3 py-1">
              <input type="radio" name="history" className="size-4 shrink-0 cursor-pointer accent-primary"
                checked={cleanup} disabled={!rooms.length} onChange={() => setCleanup(true)} />
              {t("disconnectClear")}
            </label>
          </fieldset>
        )}
        {!failed && preview.isError ? (
          <Button variant="outline" size="sm" disabled={busy} onClick={() => void preview.refetch()}>{t("loadFailed")} · {t("historyRetry")}</Button>
        ) : !failed && preview.isPending ? (
          <div role="status" aria-label={tc("loading")}><Loader2 className="size-4 animate-spin text-muted-foreground" /></div>
        ) : (
          <>
            {!failed && <p className="text-muted-foreground">{rooms.length ? t("historyTotal", { count: rooms.length }) : t("emptyHistory")}</p>}
            {rooms.length > 0 && (
              <ul className="divide-y divide-border rounded-md border border-border">
                {rooms.map((room) => (
                  <li key={room.history_id}>
                    <label className="flex cursor-pointer items-center gap-3 px-3 py-2.5">
                      <input type="checkbox" className="size-4 shrink-0 cursor-pointer accent-primary"
                        disabled={busy || !cleanup || !!failed} checked={selected.includes(room)}
                        onChange={(e) => setSelection(e.target.checked ? [...selected.map((r) => r.history_id), room.history_id]
                          : selected.filter((r) => r !== room).map((r) => r.history_id))} />
                      <span className="min-w-0 flex-1 break-words">{room.name}</span>
                      {!room.matched && <span className="shrink-0 text-xs text-muted-foreground">{only ? login.name || login.id : t("unknownLogin")}</span>}
                      {room.shared && <span className="shrink-0 text-xs text-muted-foreground">{t("sharedHistory")}</span>}
                    </label>
                  </li>
                ))}
              </ul>
            )}
          </>
        )}
        {cleanup && !failed && <p>{t("confirmHistory", { selection: count })}</p>}
      </div>
    </Dialog>
  );
}

"use client";

import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Loader2 } from "lucide-react";
import { apiGet } from "@/lib/api";
import { useTranslations } from "@/lib/i18n";
import { useRemoveHistory, type HistoryRoom } from "@/hooks/useChatHistory";
import { Button } from "@/components/ui/button";
import { SettingsSection } from "./SettingsUi";

export function ChatHistory() {
  const t = useTranslations("chat");
  const [open, setOpen] = useState(false);
  const [selected, setSelected] = useState<number[]>([]);
  const [busy, setBusy] = useState(false);
  const remove = useRemoveHistory();
  const history = useQuery({
    queryKey: ["chat", "history"],
    queryFn: () => apiGet<{ rooms: HistoryRoom[] }>("/chat/history"),
    enabled: open,
  });
  const rooms = history.data?.rooms ?? [];
  const ids = rooms.filter((r) => selected.includes(r.history_id)).map((r) => r.history_id);
  const submit = async () => {
    setBusy(true);
    try {
      setSelected(await remove(ids));
    } finally {
      setBusy(false);
    }
  };
  return (
    <SettingsSection>
      <button className="w-full p-3 text-left text-sm font-medium hover:bg-muted" disabled={busy} aria-expanded={open}
        onClick={() => { setOpen(!open); setSelected([]); }}>
        {t("manageHistory")}
      </button>
      {open && (
        <div className="space-y-3 p-3 text-sm">
          {history.isPending ? <Loader2 className="size-4 animate-spin" /> : history.isError ? (
            <button onClick={() => void history.refetch()}>{t("loadFailed")} · {t("historyRetry")}</button>
          ) : !rooms.length ? <p>{t("emptyHistory")}</p> : (
            <>
              <div className="max-h-[50vh] overflow-y-auto">
                {rooms.map((room, i) => {
                  const prev = rooms[i - 1];
                  const id = room.history_id;
                  return (
                    <div key={id}>
                      {(room.network !== prev?.network || room.receiver !== prev?.receiver) && (
                        <h4 className="break-words bg-muted px-2 py-1 font-medium">{room.network} · {room.receiver || t("unknownLogin")}</h4>
                      )}
                      <label className="flex cursor-pointer items-center gap-3 px-2 py-3">
                        <input type="checkbox" className="size-4 shrink-0" disabled={busy} checked={selected.includes(id)}
                          onChange={() => setSelected((prev) => prev.includes(id) ? prev.filter((v) => v !== id) : [...prev, id])} />
                        <span className="min-w-0 break-words">{room.name}</span>
                        {room.shared && <span className="ml-auto text-xs text-muted-foreground">{t("sharedHistory")}</span>}
                      </label>
                    </div>
                  );
                })}
              </div>
              <div className="flex flex-wrap items-center justify-end gap-3">
                <span aria-live="polite">{t("selectionCount", { count: ids.length })}</span>
                <Button variant="outline" size="sm" disabled={busy} onClick={() => { setOpen(false); setSelected([]); }}>{t("cancel")}</Button>
                <Button variant="destructive" size="sm" disabled={!ids.length || busy} onClick={() => void submit()}>{t("removeLocal")}</Button>
              </div>
            </>
          )}
        </div>
      )}
    </SettingsSection>
  );
}

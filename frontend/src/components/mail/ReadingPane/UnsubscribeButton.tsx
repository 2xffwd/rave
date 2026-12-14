"use client";

import { useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Loader2, MailX } from "lucide-react";
import { toast } from "sonner";
import { apiPost } from "@/lib/api";
import { resolveFolderId } from "@/lib/folders";
import { cn } from "@/lib/utils";
import { useTranslations } from "@/lib/i18n";
import { AlertDialog } from "@/components/ui/AlertDialog";
import type { MessageDetail } from "@/types/message";

type UnsubscribeMethod = "one_click" | "mailto" | "link";

/** Junk and deleted mail: unsubscribing would confirm the address to a spammer. */
const JUNK_OR_TRASH = /(^|[/.])(trash|spam|junk|bin|deleted items|deleted messages|papperskorg|skräppost)$/i;

/**
 * How this message's list can be left, or null when no button is shown.
 * The server already leaves `unsubscribe` out for Junk/Trash; the folder name
 * is checked here as well.
 */
export function unsubscribeMethod(message: Pick<MessageDetail, "unsubscribe" | "folder_name">): UnsubscribeMethod | null {
  const info = message.unsubscribe;
  if (!info || JUNK_OR_TRASH.test(message.folder_name)) return null;
  if (info.one_click) return "one_click";
  if (info.mailto) return "mailto";
  if (info.http) return "link";
  return null;
}

function openLink(url: string) {
  window.open(url, "_blank", "noopener,noreferrer");
}

function mailtoAddress(uri: string): string {
  try {
    return decodeURIComponent(uri.slice(7).split("?")[0].split(",")[0]);
  } catch {
    return uri.slice(7).split("?")[0];
  }
}

/**
 * "Unsubscribe" in the reading header for mail with a `List-Unsubscribe` header.
 * - One-click (RFC 8058): the server POSTs to the list.
 * - mailto: the server sends the unsubscribe mail from the default identity.
 * - Otherwise the list's web page opens in a new tab.
 */
export function UnsubscribeButton({ message, className }: { message: MessageDetail; className?: string }) {
  const queryClient = useQueryClient();
  const [open, setOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [done, setDone] = useState<string | null>(null);
  const t = useTranslations("reader.unsubscribe");
  const method = unsubscribeMethod(message);
  if (!method) return null;

  const key = `${message.folder_name}:${message.uid}`;
  const isDone = done === key;
  const sender = message.from_name || message.from_address || t("thisList");
  const http = message.unsubscribe?.http ?? null;
  const description =
    method === "one_click"
      ? t("oneClick")
      : method === "mailto"
        ? t("mailto", { address: mailtoAddress(message.unsubscribe?.mailto ?? "") })
        : t("link");

  const confirm = async () => {
    setOpen(false);
    if (method === "link") {
      if (http) openLink(http);
      return;
    }
    setBusy(true);
    try {
      const res = await apiPost<{ method: "one_click" | "mailto"; to: string | null }>(
        `/messages/${encodeURIComponent(resolveFolderId(queryClient, message.folder_name))}/${message.uid}/unsubscribe`,
        {},
      );
      setDone(key);
      toast.success(
        res.method === "mailto" ? t("sentTo", { to: res.to ?? t("theList") }) : t("unsubscribedFrom", { sender }),
      );
    } catch (e) {
      toast.error(t("failed", { error: (e as Error).message }), {
        action: http ? { label: t("openPage"), onClick: () => openLink(http) } : undefined,
      });
    } finally {
      setBusy(false);
    }
  };

  return (
    <>
      <button
        type="button"
        onClick={() => setOpen(true)}
        disabled={busy || isDone}
        aria-label={isDone ? t("unsubscribed") : t("unsubscribe")}
        title={isDone ? t("unsubscribed") : t("tooltip")}
        className={cn(
          "inline-flex shrink-0 items-center justify-center gap-1 rounded-md px-2 py-0.5 max-md:size-7 max-md:px-0 text-xs text-muted-foreground transition-colors hover:bg-accent hover:text-foreground active:bg-accent/70 disabled:opacity-60 disabled:hover:bg-transparent",
          className,
        )}
      >
        {busy ? <Loader2 className="size-3.5 animate-spin" /> : <MailX className="size-3.5" />}
        <span className="hidden md:inline">{isDone ? t("unsubscribed") : t("unsubscribe")}</span>
      </button>
      <AlertDialog
        open={open}
        onCancel={() => setOpen(false)}
        title={t("confirmTitle", { sender })}
        description={description}
        confirmLabel={t("unsubscribe")}
        initialFocus="cancel"
        onConfirm={() => void confirm()}
      />
    </>
  );
}

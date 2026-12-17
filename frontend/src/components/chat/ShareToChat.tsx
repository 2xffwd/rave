"use client";

import { useState } from "react";
import { Dialog } from "@/components/ui/Dialog";
import { Mail, MessageCircle, NotebookPen, Search } from "lucide-react";
import { toast } from "sonner";
import { useChatRooms } from "@/hooks/useChat";
import { errorMessage } from "@/lib/apiErrors";
import { saveShareAsNote, showNote } from "@/lib/notesCapture";
import { filterRooms, roomTitle } from "@/lib/chat";
import { checkChatFile } from "@/lib/chatMedia";
import { formatFileSize } from "@/lib/i18n/format";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { useChatShareStore } from "@/stores/useChatShareStore";
import { useUiStore } from "@/stores/useUiStore";
import type { ChatRoom } from "@/types/chat";
import { NetworkBadge, RoomAvatar } from "./RoomList";

/**
 * Something was shared to Rave and chat or Notes is on: a new mail, a chat
 * (the most recent first, with a search), or a note in the Notes Inbox. The
 * chosen chat opens with the text and files in its composer, to be checked
 * and sent; a note is saved at once (a toast opens it).
 */
export function ShareToChat() {
  const t = useTranslations("chat");
  const tn = useTranslations("notes.capture");
  const choice = useChatShareStore((s) => s.choice);
  const dismiss = useChatShareStore((s) => s.dismiss);
  const sendTo = useChatShareStore((s) => s.sendTo);
  const [step, setStep] = useState<"choose" | "rooms">("choose");
  const [query, setQuery] = useState("");
  const rooms = useChatRooms(!!choice && step === "rooms");

  if (!choice) return null;

  const close = () => {
    setStep("choose");
    setQuery("");
    dismiss();
  };

  const toMail = () => {
    const go = choice.toMail;
    close();
    go();
  };

  const toNotes = () => {
    if (!choice.note) return;
    const share = { ...choice.note, files: choice.files };
    close();
    saveShareAsNote(share).then(
      (note) => toast.success(tn("shareSaved"), { action: { label: tn("open"), onClick: () => showNote(note.id) } }),
      (err) => toast.error(errorMessage(err)),
    );
  };

  const pick = (room: ChatRoom) => {
    // Files the chat's network does not take are named now, not after it opens.
    const files = choice.files.filter((f) => {
      const refusal = checkChatFile(room.features, f);
      if (refusal) {
        toast.error(
          refusal.reason === "tooLarge" ? t("fileTooLarge", { name: f.name, max: formatFileSize(refusal.max) }) : t("fileNotAllowed", { name: f.name }),
        );
      }
      return !refusal;
    });
    useChatShareStore.setState({ choice: { ...choice, files } });
    sendTo(room.id);
    setStep("choose");
    setQuery("");
    const ui = useUiStore.getState();
    ui.setViewMode("chat");
    ui.setChatRoom(room.id);
  };

  const list = filterRooms(rooms.data?.rooms ?? [], null, query).slice(0, 50);

  return (
    <Dialog
      title={step === "rooms" ? t("shareChooseChat") : t("shareTitle")}
      description={
        step === "rooms"
          ? choice.text
            ? choice.text.slice(0, 120)
            : choice.files.map((f) => f.name).join(", ")
          : choice.note
            ? choice.chat
              ? tn("shareDescriptionAll")
              : tn("shareDescriptionNotes")
            : t("shareDescription")
      }
      onClose={close}
      testId="share-to-chat"
      bodyClassName="flex flex-col"
    >
      {step === "choose" ? (
        <div className={cn("grid gap-2", choice.chat && choice.note ? "grid-cols-3" : "grid-cols-2")}>
          <button
            type="button"
            onClick={toMail}
            data-testid="share-new-mail"
            className="flex flex-col items-center gap-2 rounded-lg border border-border p-4 text-sm font-medium hover:bg-accent"
          >
            <Mail className="size-6" aria-hidden />
            {t("shareNewMail")}
          </button>
          {choice.chat && (
            <button
              type="button"
              onClick={() => setStep("rooms")}
              data-testid="share-in-chat"
              className="flex flex-col items-center gap-2 rounded-lg border border-border p-4 text-sm font-medium hover:bg-accent"
            >
              <MessageCircle className="size-6" aria-hidden />
              {t("shareInChat")}
            </button>
          )}
          {choice.note && (
            <button
              type="button"
              onClick={toNotes}
              data-testid="share-to-notes"
              className="flex flex-col items-center gap-2 rounded-lg border border-border p-4 text-center text-sm font-medium hover:bg-accent"
            >
              <NotebookPen className="size-6" aria-hidden />
              {tn("shareToNotes")}
            </button>
          )}
        </div>
      ) : (
        <>
          <div className="relative mb-2">
            <Search className="absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" aria-hidden />
            <input
              autoFocus
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder={t("shareSearch")}
              aria-label={t("shareSearch")}
              className="w-full rounded-md border border-border bg-background py-1.5 pl-8 pr-2 text-sm outline-none focus:ring-2 focus:ring-primary/50"
            />
          </div>
          <div className="min-h-0 flex-1 overflow-y-auto" role="listbox" aria-label={t("shareChooseChat")}>
            {list.length === 0 && !rooms.isLoading && <p className="p-3 text-sm text-muted-foreground">{t("shareNoRooms")}</p>}
            {list.map((room) => (
              <button
                key={room.id}
                type="button"
                role="option"
                aria-selected={false}
                onClick={() => pick(room)}
                className="flex w-full items-center gap-2.5 rounded-md px-2 py-1.5 text-left hover:bg-accent"
              >
                <RoomAvatar room={room} className="size-8" />
                <span className="min-w-0 flex-1 truncate text-sm">{roomTitle(room)}</span>
                <NetworkBadge network={room.network} server={room.homeserver} />
              </button>
            ))}
          </div>
        </>
      )}
    </Dialog>
  );
}

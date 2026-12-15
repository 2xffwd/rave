"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { MessageCircle } from "lucide-react";
import { chatIsOn, findChatRoom, useChatRooms, useChatState } from "@/hooks/useChat";
import { useIsMobile } from "@/hooks/useIsMobile";
import { useWindowPlace } from "@/hooks/useDocumentTitle";
import { roomTitle } from "@/lib/chat";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { useUiStore } from "@/stores/useUiStore";
import { ResizeHandle } from "@/components/shared/ResizeHandle";
import { BoardInviteHint } from "./BoardInviteHint";
import { BridgeNotice } from "./BridgeNotice";
import { Invites } from "./Invites";
import { RoomList } from "./RoomList";
import { ChatTabMenu } from "./ChatTabMenu";
import { NewChatButton, NewChatDialogs } from "./NewChatDialogs";
import { RoomView } from "./RoomView";

/** The chat list's width limits, and the least left for the open chat. */
const MIN_LIST_WIDTH = 240;
const MAX_LIST_WIDTH = 640;
const MIN_ROOM_WIDTH = 360;

/**
 * The chat view: the chats beside the open one. On a phone one at a time,
 * like mail: list → chat, with a back arrow (#/chat → #/chat/<room>).
 */
export function ChatPanel() {
  const t = useTranslations("chat");
  const isMobile = useIsMobile();
  const roomId = useUiStore((s) => s.chatRoomId);
  const setRoom = useUiStore((s) => s.setChatRoom);
  const setViewMode = useUiStore((s) => s.setViewMode);
  const searchQuery = useUiStore((s) => s.chatSearchQuery);
  const setSearchQuery = useUiStore((s) => s.setChatSearchQuery);
  const state = useChatState();
  const connected = chatIsOn(state.data);
  // A #/chat link on a server without chat, or with chat turned off: mail instead.
  const unavailable = !state.isPending && !connected;
  useEffect(() => {
    if (unavailable) setViewMode("mail");
  }, [unavailable, setViewMode]);
  const { data, isLoading, isError } = useChatRooms(connected);
  // The list's width (wider layouts): dragged or moved with the arrow keys, as mail's list.
  const listWidth = useUiStore((s) => s.chatListWidth);
  const setListWidth = useUiStore((s) => s.setChatListWidth);
  const panel = useRef<HTMLDivElement>(null);
  const [panelWidth, setPanelWidth] = useState<number | null>(null);
  useEffect(() => {
    const el = panel.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver((entries) => setPanelWidth(entries[0]?.contentRect.width ?? null));
    observer.observe(el);
    return () => observer.disconnect();
  }, []);
  const maxListWidth = Math.max(MIN_LIST_WIDTH, Math.min(MAX_LIST_WIDTH, (panelWidth ?? Infinity) - MIN_ROOM_WIDTH));
  const shownWidth = Math.max(MIN_LIST_WIDTH, Math.min(listWidth, maxListWidth));
  const getListWidth = useCallback(() => shownWidth, [shownWidth]);
  const resizeList = useCallback(
    (w: number) => setListWidth(Math.round(Math.max(MIN_LIST_WIDTH, Math.min(maxListWidth, w)))),
    [maxListWidth, setListWidth],
  );
  const rooms = data?.rooms ?? [];
  // A bridge's management room opens too (Settings → Chat → Open bridge chat), though not listed.
  const room = findChatRoom(data, roomId);
  // The window title names the open chat.
  useWindowPlace("chat", room ? roomTitle(room) : null);

  if (!connected) return null;

  const showList = !isMobile || !room;
  const showRoom = !isMobile || !!room;

  return (
    <div ref={panel} className="flex h-full min-w-0 flex-1" data-testid="chat-panel">
      {showList && (
        <div
          className={cn("flex min-h-0 flex-col border-r border-border", isMobile ? "w-full" : "shrink-0")}
          style={isMobile ? undefined : { width: shownWidth }}
          data-testid="chat-list-pane"
        >
          <BridgeNotice state={state.data} />
          <BoardInviteHint />
          <Invites invites={data?.invite_list ?? []} />
          <RoomList
            rooms={rooms}
            loading={isLoading}
            error={isError}
            activeId={roomId}
            onOpen={setRoom}
            messageSearch
            query={searchQuery}
            onQueryChange={setSearchQuery}
            menu={(showSaved) => <ChatTabMenu invites={data?.invite_list?.length ?? 0} onSaved={showSaved} />}
            actions={
              <div className="ml-auto hidden lg:flex">
                <NewChatButton />
              </div>
            }
          />
        </div>
      )}
      {!isMobile && <ResizeHandle getSize={getListWidth} setSize={resizeList} />}
      {showRoom &&
        (room ? (
          <RoomView key={room.id} room={room} onBack={isMobile ? () => setRoom(null) : undefined} />
        ) : (
          <div className="flex min-w-0 flex-1 flex-col items-center justify-center gap-2 text-muted-foreground">
            <MessageCircle className="size-8" aria-hidden />
            <p className="text-sm">{t("selectRoom")}</p>
          </div>
        ))}
      <NewChatDialogs />
    </div>
  );
}

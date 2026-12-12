"use client";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { apiGet, apiPost } from "@/lib/api";
import { useUiStore } from "@/stores/useUiStore";
import type { ChatAccount, ChatRoomsResponse } from "@/types/chat";
import type { TaskList } from "@/types/task";
import { CHAT_ROOMS_KEY } from "./useChat";
import { announceBoardJoined } from "./useBoards";

/** What a room address leads to (POST /chat/address). */
export interface AddressPreview {
  room: string;
  alias: string | null;
  name: string | null;
  topic: string | null;
  avatar: string | null;
  /** null: not known (no summary of the room to be had). */
  members: number | null;
  /** "public", "invite", "knock", "restricted", … (null: unknown). */
  join_rule: string | null;
  /** The user's membership: "joined", "invited", "left", … (null: none). */
  state: string | null;
  is_space: boolean;
  /** A shared task board: opened under Tasks, not in the chat. */
  is_board: boolean;
  /** What the dialog offers (backend routes/chat_new.rs `AddressAction`). */
  action: AddressAction;
  account: ChatAccount;
}

export type AddressAction = "open" | "accept" | "join" | "closed" | "open_board" | "accept_board" | "join_board" | "closed_board";

/** A person to start a chat with: on Matrix (`id` = `mxid`) or a network (`id` = the network's user ID). */
export interface ChatPerson {
  id: string;
  mxid: string | null;
  name: string | null;
  /** An mxc:// URI. */
  avatar: string | null;
  identifiers?: string[];
  dm_room?: string | null;
}

/** What a network offers for starting chats (GET /chat/bridges/{id}/capabilities). */
export interface BridgeChatCaps {
  search: boolean;
  contacts: boolean;
  lookup: { phone: boolean; email: boolean; username: boolean };
  dm: boolean;
  group: { type: string; min: number; max: number | null; name: boolean; name_required: boolean } | null;
}

/** Where a new chat goes: Matrix through one of the user's accounts, or a network login of a bridge. */
export type NewChatTarget = { kind: "matrix"; account: ChatAccount } | { kind: "bridge"; bridge: string; loginId: string | null };

export interface NewChatResult {
  room: string;
  created: boolean;
  joined: boolean;
  failed?: number;
}

/** The avatar path the chat list uses, for a person's mxc:// picture. */
export function personAvatar(mxc: string | null | undefined, account: ChatAccount = "main"): string | null {
  if (!mxc || !mxc.startsWith("mxc://")) return null;
  return `/chat/avatar?account=${account}&mxc=${encodeURIComponent(mxc)}`;
}

const LIST_WAIT_TRIES = 8;
const LIST_WAIT_MS = 1000;

/** Open `room` once the chat list has it (a new or just joined chat may take a moment). */
export function useOpenWhenListed() {
  const qc = useQueryClient();
  const setRoom = useUiStore((s) => s.setChatRoom);
  return async (room: string) => {
    const listed = () => !!qc.getQueryData<ChatRoomsResponse>(CHAT_ROOMS_KEY)?.rooms.some((x) => x.id === room);
    for (let i = 0; i < LIST_WAIT_TRIES && !listed(); i++) {
      if (i > 0) await new Promise((done) => setTimeout(done, LIST_WAIT_MS));
      await qc.refetchQueries({ queryKey: CHAT_ROOMS_KEY }).catch(() => undefined);
    }
    setRoom(room);
  };
}

export function useAddressPreview() {
  return useMutation({
    mutationFn: ({ address, account }: { address: string; account?: ChatAccount }) =>
      apiPost<AddressPreview>("/chat/address", account ? { address, account } : { address }),
  });
}

export function useJoinAddress() {
  const open = useOpenWhenListed();
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async ({ address, account }: { address: string; account?: ChatAccount }) => {
      const r = await apiPost<{ room: string; joined: boolean; board?: boolean; list?: TaskList; board_joined?: boolean }>(
        "/chat/address/join",
        account ? { address, account } : { address },
      );
      if (r.board && r.list) {
        // A shared task board is not in the chat: its list under Tasks.
        await qc.invalidateQueries({ queryKey: ["task-lists"] });
        void qc.invalidateQueries({ queryKey: ["task-board-invites"] });
        const ui = useUiStore.getState();
        ui.setTaskSelection(r.list.id, null);
        ui.setViewMode("tasks");
        // Joined just now (not a board the user was on): it is under Tasks from now on.
        if (r.board_joined) announceBoardJoined(r.list);
        return r.room;
      }
      await open(r.room);
      return r.room;
    },
  });
}

export function useBridgeChatCaps(bridge: string | null) {
  return useQuery({
    queryKey: ["chat", "bridge-caps", bridge],
    queryFn: () => apiGet<BridgeChatCaps>(`/chat/bridges/${encodeURIComponent(bridge ?? "")}/capabilities`),
    enabled: !!bridge,
    staleTime: 5 * 60_000,
  });
}

/** People for a new chat on `target` matching `query` (a debounced value). */
export function useChatPeople(target: NewChatTarget | null, query: string) {
  const key = target?.kind === "bridge" ? `${target.bridge}/${target.loginId ?? ""}` : (target?.account ?? "");
  return useQuery({
    queryKey: ["chat", "people", target?.kind ?? null, key, query],
    queryFn: async (): Promise<ChatPerson[]> => {
      if (!target) return [];
      if (target.kind === "matrix") {
        const r = await apiPost<{ people: ChatPerson[] }>("/chat/people", { account: target.account, query });
        return r.people;
      }
      const body: Record<string, unknown> = { query };
      if (target.loginId) body.login_id = target.loginId;
      const r = await apiPost<{ people: ChatPerson[] }>(`/chat/bridges/${encodeURIComponent(target.bridge)}/people`, body);
      return r.people;
    },
    // Matrix needs something typed; a network's contacts show at once.
    enabled: !!target && (target.kind === "bridge" || query.length > 0),
    staleTime: 30_000,
  });
}

/** Start the chat with `people` (one: the one-to-one chat; more: a group, named `name`), then open it. */
export function useCreateChat() {
  const open = useOpenWhenListed();
  return useMutation({
    mutationFn: async ({ target, people, name }: { target: NewChatTarget; people: ChatPerson[]; name?: string }) => {
      const named = name?.trim() ? { name: name.trim() } : {};
      const r =
        target.kind === "matrix"
          ? await apiPost<NewChatResult>("/chat/new", { account: target.account, people: people.map((p) => p.mxid ?? p.id), ...named })
          : await apiPost<NewChatResult>(`/chat/bridges/${encodeURIComponent(target.bridge)}/chats`, {
              ...(target.loginId ? { login_id: target.loginId } : {}),
              people: people.map((p) => (p.mxid ? { id: p.id, mxid: p.mxid } : { id: p.id })),
              ...named,
            });
      await open(r.room);
      return r;
    },
  });
}

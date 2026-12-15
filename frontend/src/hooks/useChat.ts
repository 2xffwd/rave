"use client";

import { useUiStore } from "@/stores/useUiStore";
import { useEffect } from "react";
import { keepPreviousData, replaceEqualDeep, useMutation, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import { apiDelete, apiGet, apiPost, apiPostFormData } from "@/lib/api";
import { chatFileForm, fileExtras } from "@/lib/chatMedia";
import { ApiRequestError } from "@/lib/apiErrors";
import { foldName, sortRooms } from "@/lib/chat";
import { autoMention, mentionTokens } from "@/lib/autoMention";
import type { Mention } from "@/lib/chatFormat";
import { applyTyping, useChatTypingStore } from "@/lib/chatTyping";
import type {
  ChatProfile,
  BridgeLogin,
  BridgeLoginStatus,
  BridgeStep,
  ChatAccount,
  ChatBridge,
  ChatBridgesResponse,
  ChatCryptoState,
  ChatDeviceLogin,
  ChatDiscovery,
  ChatMember,
  ChatVerification,
  ChatRoom,
  ChatRoomsResponse,
  ChatState,
  ChatMessage,
  ChatTimeline,
  ChatWsEvent,
} from "@/types/chat";

export const CHAT_STATE_KEY = ["chat", "state"] as const;
export const CHAT_ROOMS_KEY = ["chat", "rooms"] as const;
export const CHAT_BRIDGES_KEY = ["chat", "bridges"] as const;
export const chatTimelineKey = (room: string) => ["chat", "timeline", room] as const;
export const bridgeLoginKey = (bridge: string) => ["chat", "bridge-login", bridge] as const;
export const CHAT_DEVICE_LOGIN_KEY = ["chat", "device-login"] as const;
export const chatCryptoKey = (account: ChatAccount) => ["chat", "crypto", account] as const;
export const chatVerifyKey = (account: ChatAccount) => ["chat", "verify", account] as const;

/** Messages asked for when a room opens, and how many more each "older" step adds. */
export const TIMELINE_PAGE = 50;

/**
 * Whether this server has chat, and whether it is on for the user. A server
 * built without chat answers 404, and one that offers the user no chat (no
 * internal homeserver, MATRIX_EXTERNAL off, no own account connected)
 * `mode: null`: then nothing about chat is shown anywhere.
 */
export function useChatState() {
  return useQuery({
    queryKey: CHAT_STATE_KEY,
    queryFn: async (): Promise<ChatState | null> => {
      try {
        return await apiGet<ChatState>("/chat/state");
      } catch (e) {
        if (e instanceof ApiRequestError && e.status === 404) return null;
        throw e;
      }
    },
    retry: false,
    staleTime: 5 * 60_000,
  });
}

/** Chat is set up on this server (it may still be off for the user). */
export function useChatAvailable(): boolean {
  const { data } = useChatState();
  return !!data?.mode;
}

/** Settings → Chat is shown: chat is set up, or the server's own chat was turned off while the user had it on. */
export function useChatSettingsShown(): boolean {
  const { data } = useChatState();
  return !!data?.mode || !!data?.server_chat_off;
}

/** Chat is on for the user: the internal account, their own Matrix account, or both. */
export function chatIsOn(state: ChatState | null | undefined): boolean {
  return !!state?.mode && (state.connected || !!state.external);
}

/** Chat is set up and on: the chat view is offered. */
export function useChatConnected(): boolean {
  const { data } = useChatState();
  return chatIsOn(data);
}

/** What a homeserver offers, for the Connect dialog. */
export function useDiscoverMatrix() {
  return useMutation({
    mutationFn: (server: string) => apiPost<ChatDiscovery>("/chat/connect/discover", { server }),
  });
}

/** An account was connected: state and rooms anew (not the sign-in's own query, which would poll itself again). */
function connected(qc: QueryClient) {
  qc.removeQueries({ queryKey: CHAT_ROOMS_KEY });
  qc.removeQueries({ queryKey: ["chat", "crypto"] });
  qc.removeQueries({ queryKey: ["chat", "verify"] });
  return qc.invalidateQueries({ queryKey: CHAT_STATE_KEY });
}

/** Password sign-in to the user's own Matrix account (the password is not kept). */
export function useConnectMatrixPassword() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (b: { homeserver: string; user: string; password: string }) =>
      apiPost<{ user_id: string }>("/chat/connect/password", b),
    onSuccess: () => connected(qc),
  });
}

/** Browser sign-in: the homeserver's page to open (it sends the browser back to Rave). */
/** The homeserver's sign-in page to send the browser to: only an http(s) address (never `javascript:` or the like). */
export async function startMatrixOAuth(server: string) {
  const r = await apiPost<{ url: string }>("/chat/connect/oauth/start", { server });
  if (!/^https?:\/\//i.test(r.url ?? "")) throw new Error("The homeserver gave an unusable sign-in address");
  return r;
}

export function useStartDeviceCode() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (server: string) => apiPost<ChatDeviceLogin>("/chat/connect/device-code", { server }),
    onSuccess: (login) => qc.setQueryData(CHAT_DEVICE_LOGIN_KEY, login),
  });
}

/** A sign-in with a code, while `active`: polled every 2 s until it ends. */
export function useDeviceCodeStatus(active: boolean) {
  const qc = useQueryClient();
  return useQuery({
    queryKey: CHAT_DEVICE_LOGIN_KEY,
    queryFn: async () => {
      const login = await apiGet<ChatDeviceLogin>("/chat/connect/device-code");
      if (login.status === "connected") await connected(qc);
      return login;
    },
    enabled: active,
    retry: false,
    refetchOnWindowFocus: false,
    refetchInterval: (q) => (active && (!q.state.data || q.state.data.status === "pending") ? 2000 : false),
  });
}

export function cancelDeviceCode() {
  return apiDelete<unknown>("/chat/connect/device-code");
}

export function useDisconnectExternal() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: () => apiDelete<unknown>("/chat/connect/external"),
    onSuccess: () => {
      qc.removeQueries({ queryKey: CHAT_ROOMS_KEY });
      qc.removeQueries({ queryKey: ["chat", "timeline"] });
      qc.removeQueries({ queryKey: ["chat", "crypto"] });
      qc.removeQueries({ queryKey: ["chat", "verify"] });
      return qc.invalidateQueries({ queryKey: CHAT_STATE_KEY });
    },
  });
}

/** Encryption state of one of the user's accounts (this device verified, backup). */
export function useChatCrypto(account: ChatAccount, enabled = true) {
  return useQuery({
    queryKey: chatCryptoKey(account),
    queryFn: () => apiGet<ChatCryptoState>(`/chat/crypto/state?account=${account}`),
    enabled,
    staleTime: 30_000,
  });
}

/** Unlock secure backup with the recovery key (Rave does not keep the key). */
export function useRecoverChat(account: ChatAccount) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (recoveryKey: string) =>
      apiPost<{ status: string }>("/chat/crypto/recover", { recovery_key: recoveryKey, account }),
    onSuccess: () => {
      qc.invalidateQueries({ queryKey: chatCryptoKey(account) });
      qc.invalidateQueries({ queryKey: ["chat", "timeline"] });
    },
  });
}

/** The verification flow of this device; polled every `interval` ms while enabled. */
export function useChatVerification(account: ChatAccount, enabled: boolean, interval: number) {
  return useQuery({
    queryKey: chatVerifyKey(account),
    queryFn: () => apiGet<ChatVerification>(`/chat/crypto/verify?account=${account}`),
    enabled,
    retry: false,
    refetchInterval: enabled ? interval : false,
  });
}

export type VerifyAction = "start" | "accept" | "confirm" | "mismatch" | "cancel";

export function useVerifyAction(account: ChatAccount) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (action: VerifyAction) => apiPost<ChatVerification>("/chat/crypto/verify", { action, account }),
    onSuccess: (v) => {
      qc.setQueryData(chatVerifyKey(account), v);
      if (v.phase === "done") qc.invalidateQueries({ queryKey: chatCryptoKey(account) });
    },
  });
}

/** Accept (join) or decline (leave) an invite. */
export function useAnswerInvite() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ room, accept }: { room: string; accept: boolean }) =>
      apiPost<unknown>(`/chat/rooms/${encodeURIComponent(room)}/${accept ? "join" : "leave"}`, {}),
    onSuccess: () => qc.invalidateQueries({ queryKey: CHAT_ROOMS_KEY }),
  });
}

export function useConnectChat() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: () => apiPost<{ user_id: string }>("/chat/connect/internal", {}),
    onSuccess: () => qc.invalidateQueries({ queryKey: ["chat"] }),
  });
}

export function useDisconnectChat() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: () => apiDelete<unknown>("/chat/connect"),
    onSuccess: () => {
      qc.removeQueries({ queryKey: CHAT_ROOMS_KEY });
      qc.removeQueries({ queryKey: ["chat", "timeline"] });
      return qc.invalidateQueries({ queryKey: CHAT_STATE_KEY });
    },
  });
}

export const fetchRooms = () => apiGet<ChatRoomsResponse>("/chat/rooms").then((r) => ({ ...r, rooms: sortRooms(r.rooms) }));

export function useChatRooms(enabled = true) {
  return useQuery({
    queryKey: CHAT_ROOMS_KEY,
    queryFn: fetchRooms,
    enabled,
  });
}

/** How often, and how far apart (ms), the chat list is asked again for a chat just opened. */
const DIRECT_WAIT_TRIES = 8;
const DIRECT_WAIT_MS = 1000;

/**
 * Open the one-to-one chat with someone mentioned in `room`: the server finds
 * it or starts it (`POST /chat/direct`), and it is selected once the chat list
 * has it (a chat a bridge just made may take a moment). Fails with the
 * server's error (`CHAT_DIRECT_OWN`: the user themselves).
 */
export function useOpenDirectChat() {
  const qc = useQueryClient();
  const setRoom = useUiStore((s) => s.setChatRoom);
  return useMutation({
    /** `create: false`: only an existing chat; `null` when there is none (ask before starting one). */
    mutationFn: async ({ userId, room, create = true }: { userId: string; room: string; create?: boolean }) => {
      const r = await apiPost<{ room: string | null; created: boolean; joined: boolean }>("/chat/direct", { user_id: userId, room, create });
      if (r.room === null) return null;
      const listed = () => !!qc.getQueryData<ChatRoomsResponse>(CHAT_ROOMS_KEY)?.rooms.some((x) => x.id === r.room);
      for (let i = 0; i < DIRECT_WAIT_TRIES && !listed(); i++) {
        if (i > 0) await new Promise((done) => setTimeout(done, DIRECT_WAIT_MS));
        await qc.fetchQuery({ queryKey: CHAT_ROOMS_KEY, queryFn: fetchRooms, staleTime: 0 }).catch(() => undefined);
      }
      return r.room;
    },
    onSuccess: (room) => {
      if (room) setRoom(room);
    },
  });
}

/** While a room shows its cached page, ask again this often in case the fresh one's event is missed. */
export const STALE_TIMELINE_RETRY_MS = 10_000;

/**
 * The fresh page in place of the cached one shown: the messages shown above
 * the fresh page's first one stay while the two overlap (the window shows
 * more of the room, and nothing above the reader moves); without overlap
 * (many new messages) the fresh page replaces it.
 */
export function mergeFresh(shown: ChatTimeline | undefined, fresh: ChatTimeline): ChatTimeline {
  if (!shown?.stale || fresh.stale || !fresh.messages.length) return fresh;
  const first = fresh.messages[0].event_id;
  const at = first ? shown.messages.findIndex((m) => m.event_id === first) : -1;
  if (at <= 0) return fresh;
  const freshIds = new Set(fresh.messages.map((m) => m.event_id).filter(Boolean));
  const older = shown.messages.slice(0, at).filter((m) => !m.event_id || !freshIds.has(m.event_id));
  return { ...fresh, messages: [...older, ...fresh.messages], prev_available: shown.prev_available };
}

/** The room's last `back` messages (more of them = further back). */
export function useChatTimeline(room: string | null, back: number) {
  return useQuery({
    queryKey: [...chatTimelineKey(room ?? ""), back],
    queryFn: () => apiGet<ChatTimeline>(`/chat/rooms/${encodeURIComponent(room ?? "")}/timeline?back=${back}`),
    enabled: !!room,
    placeholderData: keepPreviousData,
    // A cached page is followed by the fresh one, merged in without moving what is read.
    structuralSharing: (old, next) => {
      const merged = mergeFresh(old as ChatTimeline | undefined, next as ChatTimeline);
      return replaceEqualDeep(old, merged);
    },
    refetchInterval: (q) => (q.state.data?.stale ? STALE_TIMELINE_RETRY_MS : false),
  });
}

/**
 * A room's fresh page after its cached one was shown (ChatTimelineFresh): the
 * messages it gives by ID come from the copy shown. A window that shows
 * another copy (or none of the IDs) loads the timeline again instead.
 */
export function applyFreshTimeline(qc: QueryClient, d: Extract<ChatWsEvent, { type: "ChatTimelineFresh" }>["data"]): void {
  const key = [...chatTimelineKey(d.room), d.back];
  const shown = qc.getQueryData<ChatTimeline>(key);
  if (shown && !shown.stale) return;
  if (!shown || shown.as_of !== d.base) {
    qc.invalidateQueries({ queryKey: chatTimelineKey(d.room) });
    return;
  }
  const byId = new Map(shown.messages.filter((m) => m.event_id).map((m) => [m.event_id as string, m]));
  const messages: ChatMessage[] = [];
  for (const m of d.messages) {
    const full = typeof m === "string" ? byId.get(m) : m;
    if (!full) {
      qc.invalidateQueries({ queryKey: chatTimelineKey(d.room) });
      return;
    }
    messages.push(full);
  }
  qc.setQueryData<ChatTimeline>(key, (old) =>
    mergeFresh(old, { messages, utd: d.utd, prev_available: d.prev_available, stale: false, as_of: null }),
  );
}

/** A text message as the composer sends it (a bare string: Markdown, as older callers did). */
export interface ChatSendText {
  body: string;
  formatted?: string | null;
  plain?: boolean;
  mentions?: string[];
  reply_to?: string | null;
  thread?: string | null;
  also_in_room?: boolean;
}

export function useSendChatMessage(room: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (msg: string | ChatSendText) =>
      apiPost<{ status: string }>(`/chat/rooms/${encodeURIComponent(room)}/messages`, typeof msg === "string" ? { body: msg } : { ...msg }),
    onSuccess: () => qc.invalidateQueries({ queryKey: chatTimelineKey(room) }),
  });
}

/** Where a file goes in the room, and whether it is a recorded voice message. */
export interface ChatFileOptions {
  replyTo?: string | null;
  thread?: string | null;
  voice?: { waveform: number[]; duration?: number } | null;
}

/**
 * Send a file to a room (with the picture size, a thumbnail and a clip's
 * length the browser works out); resolves once it is uploaded and sent.
 */
export function useSendChatFile(room: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async ({ file, options }: { file: File; options?: ChatFileOptions }) =>
      apiPostFormData<{ status: string }>(
        `/chat/rooms/${encodeURIComponent(room)}/attachments`,
        chatFileForm(file, await fileExtras(file), options),
      ),
    onSuccess: () => qc.invalidateQueries({ queryKey: chatTimelineKey(room) }),
  });
}

const chatMembersKey = (room: string) => ["chat", "members", room] as const;

const fetchChatMembers = (room: string) =>
  apiGet<{ members: ChatMember[]; truncated?: boolean }>(`/chat/rooms/${encodeURIComponent(room)}/members`).then((r) => ({
    members: r.members,
    truncated: r.truncated === true,
  }));

const fetchChatMemberSearch = (room: string, q: string) =>
  apiGet<{ members: ChatMember[] }>(`/chat/rooms/${encodeURIComponent(room)}/members?q=${encodeURIComponent(q)}`).then((r) => r.members);

/** The room's members who can be mentioned (loaded when the picker first opens, or an @ is typed). */
export function useChatMembers(room: string, enabled: boolean) {
  return useQuery({
    queryKey: chatMembersKey(room),
    queryFn: () => fetchChatMembers(room),
    enabled,
    staleTime: 5 * 60_000,
  });
}

/** Members matching `q`, asked of the server: for rooms with more members than it lists at once. */
export function useChatMemberSearch(room: string, q: string, enabled: boolean) {
  return useQuery({
    queryKey: [...chatMembersKey(room), q],
    queryFn: () => fetchChatMemberSearch(room, q),
    enabled: enabled && q !== "",
    staleTime: 60_000,
    placeholderData: keepPreviousData,
  });
}

/**
 * Typed `@Name`s as real mentions (lib/autoMention), for the composer's send:
 * the room's members (and, in rooms with more than the server lists at once,
 * its search for each typed word) and the user's own IDs and names (the chat
 * account and their messages in the loaded timeline). The members come from
 * the cache when they are there; a failed lookup sends the text as typed.
 */
export function useResolveMentions(room: string) {
  const qc = useQueryClient();
  return async (text: string, picked: Mention[]): Promise<{ text: string; mentions: Mention[] }> => {
    const tokens = mentionTokens(text, picked);
    if (tokens.length === 0) return { text, mentions: picked };
    try {
      const list = await qc.ensureQueryData({ queryKey: chatMembersKey(room), queryFn: () => fetchChatMembers(room), staleTime: 5 * 60_000 });
      let members = list.members;
      if (list.truncated) {
        const words = [...new Set(tokens.map((tk) => foldName(tk.word.split(":")[0])))];
        const found = await Promise.all(
          words.map((q) => qc.ensureQueryData({ queryKey: [...chatMembersKey(room), q], queryFn: () => fetchChatMemberSearch(room, q), staleTime: 60_000 })),
        );
        members = [...found.flat(), ...members];
      }
      const ids = new Set<string>();
      const names = new Set<string>();
      const me = qc.getQueryData<ChatState | null>(CHAT_STATE_KEY)?.user_id;
      if (me) ids.add(me);
      for (const [, data] of qc.getQueriesData<ChatTimeline>({ queryKey: chatTimelineKey(room) })) {
        for (const m of data?.messages ?? []) {
          if (!m.own) continue;
          ids.add(m.sender);
          if (m.sender_name) names.add(m.sender_name);
        }
      }
      return autoMention(text, picked, members, { ids: [...ids], names: [...names] }, { truncated: list.truncated });
    } catch {
      return { text, mentions: picked };
    }
  };
}

/** One person in a room, for the profile panel (GET /chat/rooms/{room}/members/{user}). */
export function useChatProfile(room: string, userId: string | null) {
  return useQuery({
    queryKey: ["chat", "profile", room, userId ?? ""],
    queryFn: () => apiGet<ChatProfile>(`/chat/rooms/${encodeURIComponent(room)}/members/${encodeURIComponent(userId ?? "")}`),
    enabled: !!userId,
    staleTime: 5 * 60_000,
    retry: false,
  });
}

/** How often a room open in front is announced again (the server forgets it after 90 s). */
export const VIEWING_REPEAT_MS = 60_000;

/**
 * While this room is shown in a visible, focused window, tell the server so
 * (and again every minute): no push for its messages meanwhile. Hidden,
 * blurred or closed: no longer.
 */
export function useChatViewing(room: string) {
  useEffect(() => {
    let open = false;
    const post = (o: boolean) => {
      open = o;
      apiPost<unknown>("/chat/viewing", { room, open: o }).catch(() => {});
    };
    const inFront = () => document.visibilityState === "visible" && document.hasFocus();
    const update = () => {
      const front = inFront();
      if (front || open) post(front);
    };
    update();
    const timer = setInterval(() => {
      if (inFront()) post(true);
    }, VIEWING_REPEAT_MS);
    window.addEventListener("focus", update);
    window.addEventListener("blur", update);
    document.addEventListener("visibilitychange", update);
    return () => {
      clearInterval(timer);
      window.removeEventListener("focus", update);
      window.removeEventListener("blur", update);
      document.removeEventListener("visibilitychange", update);
      if (open) post(false);
    };
  }, [room]);
}

export function useMarkChatRead() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ room, eventId }: { room: string; eventId: string }) =>
      apiPost<unknown>(`/chat/rooms/${encodeURIComponent(room)}/read`, { event_id: eventId }),
    onMutate: ({ room }) => {
      qc.setQueryData<ChatRoomsResponse>(CHAT_ROOMS_KEY, (old) =>
        old ? { ...old, rooms: old.rooms.map((r) => (r.id === room ? { ...r, unread: 0, notifications: 0, marked_unread: false } : r)) } : old,
      );
    },
  });
}

const BRIDGES_SETTLE_POLL_MS = 3000;

/** Whether some network login is still connecting or reading its history. */
export function bridgesSettling(data: ChatBridgesResponse | undefined): boolean {
  return (data?.bridges ?? []).some((b) =>
    (b.logins ?? []).some((l) => {
      return ["CONNECTING", "BACKFILLING"].includes(loginState(l.state));
    }),
  );
}

export function useChatBridges(enabled = true) {
  return useQuery({
    queryKey: CHAT_BRIDGES_KEY,
    queryFn: () => apiGet<ChatBridgesResponse>("/chat/bridges"),
    enabled,
    // A login still connecting (just signed in, or reading history) is asked
    // about again until it settles, so "Connecting…" does not stay until a reload.
    refetchInterval: (query) => (bridgesSettling(query.state.data) ? BRIDGES_SETTLE_POLL_MS : false),
  });
}

/**
 * The answer to a start or an input: the step itself (carrying `login_id`,
 * as the bridge sends it) or `{login_id, step}`.
 */
function toStatus(r: unknown, loginId?: string): BridgeLoginStatus {
  const o = (r ?? {}) as Record<string, unknown>;
  if (o.step || o.finished) return o as unknown as BridgeLoginStatus;
  return { login_id: (o.login_id as string) ?? loginId ?? "", step: o as unknown as BridgeStep };
}

export function useStartBridgeLogin(bridge: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (flow: string) => apiPost<unknown>(`/chat/bridges/${encodeURIComponent(bridge)}/login`, { flow }),
    onSuccess: (r) => qc.setQueryData(bridgeLoginKey(bridge), toStatus(r)),
  });
}

export function useBridgeLoginInput(bridge: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ loginId, values }: { loginId: string; values: Record<string, string> }) =>
      apiPost<unknown>(
        `/chat/bridges/${encodeURIComponent(bridge)}/login/${encodeURIComponent(loginId)}/input`,
        values,
      ).then((r) => toStatus(r, loginId)),
    onSuccess: (status) => qc.setQueryData(bridgeLoginKey(bridge), status),
  });
}

export function cancelBridgeLogin(bridge: string, loginId: string) {
  return apiDelete<unknown>(`/chat/bridges/${encodeURIComponent(bridge)}/login/${encodeURIComponent(loginId)}`);
}

export function useRemoveBridgeAccount(bridge: string) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (loginId: string) =>
      apiDelete<unknown>(`/chat/bridges/${encodeURIComponent(bridge)}/logins/${encodeURIComponent(loginId)}`),
    onSuccess: () => qc.invalidateQueries({ queryKey: CHAT_BRIDGES_KEY }),
  });
}

/** A step (or the end) the user no longer waits on. */
export function loginIsOver(s: BridgeLoginStatus | undefined): boolean {
  return !!s && (!!s.finished || s.step?.type === "complete" || s.step?.type === "error");
}

/**
 * The login in progress with a bridge, while `active`: the WebSocket puts
 * each new step here (ChatBridgeLogin); polling every 2 s is the fallback
 * for a page without live updates.
 */
export function useBridgeLoginStatus(bridge: string, active: boolean) {
  return useQuery({
    queryKey: bridgeLoginKey(bridge),
    queryFn: () => apiGet<BridgeLoginStatus>(`/chat/bridges/${encodeURIComponent(bridge)}/login`),
    enabled: active,
    retry: false,
    refetchOnWindowFocus: false,
    refetchInterval: (q) => (active && !loginIsOver(q.state.data) ? 2000 : false),
  });
}

function upsertRoom(qc: QueryClient, room: ChatRoom) {
  qc.setQueryData<ChatRoomsResponse>(CHAT_ROOMS_KEY, (old) => {
    if (!old) return old;
    const rest = old.rooms.filter((r) => r.id !== room.id);
    const bridgeRest = (old.bridge_rooms ?? []).filter((r) => r.id !== room.id);
    // A bridge's management room is kept apart from the chats.
    if (room.bridge_room) return { ...old, rooms: rest, bridge_rooms: [room, ...bridgeRest] };
    return { ...old, rooms: sortRooms([room, ...rest]), ...(old.bridge_rooms ? { bridge_rooms: bridgeRest } : {}) };
  });
}

/** A room of the chat list or a bridge's management room, by id. */
export function findChatRoom(data: ChatRoomsResponse | undefined, id: string | null): ChatRoom | null {
  if (!data || !id) return null;
  return data.rooms.find((r) => r.id === id) ?? data.bridge_rooms?.find((r) => r.id === id) ?? null;
}

/** Bridge states that mean the account must be signed in again. */
const SIGNED_OUT_STATES = ["BAD_CREDENTIALS", "LOGGED_OUT"];

/** The bridge state of a login, upper case (the server's string, or the bridge's raw {state_event}). */
export function loginState(state: unknown): string {
  const raw = typeof state === "string" ? state : ((state as { state_event?: unknown } | null)?.state_event ?? "");
  return String(raw).toUpperCase();
}

/** Whether a login must be signed in again (bad credentials, logged out). */
export function loginSignedOut(state: unknown): boolean {
  return SIGNED_OUT_STATES.includes(loginState(state));
}

/** The network accounts that must be signed in again: `{bridge, login}` for each. */
export function signedOutLogins(data: ChatBridgesResponse | undefined): { bridge: ChatBridge; login: BridgeLogin }[] {
  return (data?.bridges ?? []).flatMap((bridge) =>
    (bridge.logins ?? []).filter((l) => loginSignedOut(l.state)).map((login) => ({ bridge, login })),
  );
}

/** Whether a realtime event is a chat one (handled by applyChatEvent). */
export function isChatEvent(e: { type: string }): e is ChatWsEvent {
  return e.type === "ChatMessage" || e.type === "ChatRoomUpdate" || e.type === "ChatRoomGone" || e.type === "ChatBridgeLogin" || e.type === "ChatTimelineChange" || e.type === "ChatTimelineFresh" || e.type === "ChatTyping";
}

/** Apply a chat event from the WebSocket to the caches. */
export function applyChatEvent(qc: QueryClient, e: ChatWsEvent): void {
  switch (e.type) {
    case "ChatRoomUpdate":
      if (e.data?.room?.id) upsertRoom(qc, e.data.room);
      break;
    case "ChatRoomGone": {
      const gone = e.data?.room;
      if (!gone) break;
      qc.setQueryData<ChatRoomsResponse>(CHAT_ROOMS_KEY, (old) =>
        old ? { ...old, rooms: old.rooms.filter((r) => r.id !== gone) } : old,
      );
      qc.removeQueries({ queryKey: chatTimelineKey(gone) });
      // Open: the chat list instead of a room that is no more.
      if (useUiStore.getState().chatRoomId === gone) useUiStore.getState().setChatRoom(null);
      break;
    }
    case "ChatTyping":
      if (e.data?.room) applyTyping(e.data.room, e.data.users);
      break;
    case "ChatMessage": {
      const d = e.data;
      qc.invalidateQueries({ queryKey: chatTimelineKey(d.room) });
      // Their message came: no longer typing.
      useChatTypingStore.getState().sent(d.room, d.sender);
      // A bridge's notice ("State update …"): a login's state changed, the chat list did not.
      if (d.bridge_room) {
        qc.invalidateQueries({ queryKey: CHAT_BRIDGES_KEY });
        break;
      }
      // An edit changes an earlier message: the list's last message stays
      // (ChatRoomUpdate brings it if it was the last one).
      if (d.kind === "edit") break;
      const rooms = qc.getQueryData<ChatRoomsResponse>(CHAT_ROOMS_KEY);
      const known = rooms?.rooms.find((r) => r.id === d.room);
      if (known) {
        const media = d.kind === "media";
        upsertRoom(qc, {
          ...known,
          ts: Math.max(known.ts ?? 0, d.ts),
          last: {
            sender: d.sender,
            sender_name: d.sender_name ?? null,
            kind: d.kind ?? "message",
            msgtype: d.msgtype ?? null,
            filename: d.filename ?? null,
            // A media message's body is its caption, or its file name when it has none.
            body: media && d.filename && d.body === d.filename ? null : d.body,
            formatted: media ? null : (d.formatted ?? null),
            own: !!d.own,
          },
        });
      } else {
        qc.invalidateQueries({ queryKey: CHAT_ROOMS_KEY });
      }
      break;
    }
    case "ChatTimelineChange":
      // A reaction, deletion or receipt: the room's messages load again (the list's last message stays).
      if (e.data?.room) qc.invalidateQueries({ queryKey: chatTimelineKey(e.data.room) });
      break;
    case "ChatTimelineFresh":
      if (e.data?.room) applyFreshTimeline(qc, e.data);
      break;
    case "ChatBridgeLogin": {
      const d = e.data;
      qc.setQueryData<BridgeLoginStatus>(bridgeLoginKey(d.bridge), { login_id: d.login_id, step: d.step });
      if (d.step?.type === "complete") {
        qc.invalidateQueries({ queryKey: CHAT_BRIDGES_KEY });
        qc.invalidateQueries({ queryKey: CHAT_ROOMS_KEY });
      }
      break;
    }
  }
}

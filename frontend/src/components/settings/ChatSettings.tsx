"use client";

import { useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { MessageSquare, Plus } from "lucide-react";
import { toast } from "sonner";
import { Button } from "@/components/ui/button";
import { DemoLocked, LOCKED_CLASS, useDemo } from "@/components/shared/DemoLocked";
import { Switch } from "@/components/ui/switch";
import {
  chatIsOn,
  CHAT_ROOMS_KEY,
  CHAT_STATE_KEY,
  fetchRooms,
  findChatRoom,
  loginSignedOut,
  loginState,
  useChatBridges,
  useChatRooms,
  useChatState,
  useConnectChat,
  useDisconnectChat,
} from "@/hooks/useChat";
import { useDisplayPreferences } from "@/hooks/useDisplayPreferences";
import { useNotificationPreferences, useUpdateNotificationPreferences } from "@/hooks/useNotificationPreferences";
import { networkName, roomTitle, type ChatLayoutPref, type ChatMediaRetention } from "@/lib/chat";
import { useTranslations } from "@/lib/i18n";
import type { ChatBridge } from "@/types/chat";
import { NetworkIcon } from "@/components/chat/NetworkIcon";
import { STACK_NETWORKS } from "@/components/settings/bridgeNetworks";
import { RoomAvatar } from "@/components/chat/RoomList";
import { useSnoozedUntilLabel } from "@/components/chat/RoomNotifyMenu";
import { useSetRoomNotify } from "@/hooks/useChatNotify";
import { roomNotify } from "@/lib/chatBadge";
import { isSnoozed, mutedRooms } from "@/lib/chatNotify";
import { BridgeLoginDialog, NetworkWarning } from "./BridgeLoginDialog";
import { ChatKeepDeletedSetting } from "./ChatKeepDeleted";
import { DisconnectDialog, type DisconnectTarget } from "./DisconnectDialog";
import { ChatHistory } from "./ChatHistory";
import { ChatSearchIndexSetting } from "./ChatSearchIndex";
import { announceChatConnect, MatrixAccountSection } from "./MatrixAccount";
import { SegmentedControl, SettingsLoading, SettingsPage, SettingsRow, SettingsSection } from "./SettingsUi";
import { useSavePrefs } from "./useSavePrefs";
import { confirmDialog } from "@/components/shared/ConfirmDialog";
import { cn } from "@/lib/utils";
import { useUiStore } from "@/stores/useUiStore";

/** How a login's bridge state reads, and how it is coloured: fine, passing, or the user must act. */
function useLoginStateLabel() {
  const t = useTranslations("settings.chat");
  return (state: unknown): { label: string; tone: "ok" | "wait" | "error" } => {
    switch (loginState(state)) {
      case "CONNECTED":
        return { label: t("stateConnected"), tone: "ok" };
      case "CONNECTING":
      case "BACKFILLING":
        return { label: t("stateConnecting"), tone: "wait" };
      case "TRANSIENT_DISCONNECT":
        return { label: t("stateReconnecting"), tone: "wait" };
      case "BAD_CREDENTIALS":
      case "LOGGED_OUT":
        return { label: t("stateSignedOut"), tone: "error" };
      case "UNKNOWN":
      case "":
        return { label: t("stateUnknown"), tone: "wait" };
      default:
        return { label: t("stateProblem"), tone: "error" };
    }
  };
}

function BridgeCard({ bridge, onAdd, onRemove }: { bridge: ChatBridge; onAdd: () => void; onRemove: (target: DisconnectTarget) => void }) {
  const t = useTranslations("settings.chat");
  const stateLabel = useLoginStateLabel();
  const networkId = String(typeof bridge.network === "string" ? bridge.network : bridge.id).toLowerCase();
  const name = networkName(networkId);
  const logins = bridge.logins ?? [];
  const bridgeRoom = bridge.management_room;
  const qc = useQueryClient();

  // The bridge bot's room (its notices and commands), for those who want it.
  const openBridgeChat = async (room: string) => {
    const get = (staleTime: number) => qc.fetchQuery({ queryKey: CHAT_ROOMS_KEY, queryFn: fetchRooms, staleTime }).catch(() => undefined);
    if (!findChatRoom(await get(30_000), room) && !findChatRoom(await get(0), room)) {
      toast(t("bridgeChatMissing"));
      return;
    }
    const ui = useUiStore.getState();
    ui.setChatRoom(room);
    ui.setViewMode("chat");
  };

  return (
    <div className="space-y-3 p-4" data-testid="chat-bridge" data-bridge={bridge.id}>
      <div className="flex flex-wrap items-center gap-3">
        <NetworkIcon network={networkId} className="size-7" />
        <div className="min-w-0 flex-1 text-sm font-medium">{name}</div>
        {!bridge.error && (
          <Button variant="outline" size="sm" onClick={onAdd} aria-label={t("addAccountNamed", { network: name })}>
            <Plus className="size-4" />
            {bridge.active_login ? t("continueLogin") : t("addAccount")}
          </Button>
        )}
      </div>
      {bridge.error && <p className="text-xs text-destructive">{t("bridgeError", { network: name })}</p>}
      <NetworkWarning network={networkId} />
      {logins.length > 0 ? (
        <ul className="divide-y divide-border rounded-md border border-border">
          {logins.map((login) => {
            const state = stateLabel(login.state);
            const signedOut = loginSignedOut(login.state);
            return (
              <li key={login.id} className="flex flex-wrap items-center gap-x-3 gap-y-2 px-3 py-2" data-testid="chat-bridge-login" data-state={loginState(login.state)}>
                <div className="min-w-0 flex-1">
                  <div className="truncate text-sm">{login.name}</div>
                  <div
                    className={cn("text-xs", state.tone === "error" ? "font-medium text-destructive" : "text-muted-foreground")}
                    data-testid="chat-bridge-login-state"
                  >
                    {state.label}
                  </div>
                  {state.tone !== "ok" && login.state_message && (
                    <div className="line-clamp-2 text-xs text-muted-foreground" title={login.state_message}>
                      {login.state_message}
                    </div>
                  )}
                </div>
                {signedOut && !bridge.error && (
                  <Button size="sm" onClick={onAdd} aria-label={t("signInAgainNamed", { name: login.name, network: name })}>
                    {t("signInAgain")}
                  </Button>
                )}
                {bridgeRoom && (
                  <Button
                    variant="ghost"
                    size="icon-sm"
                    className="text-muted-foreground"
                    onClick={() => void openBridgeChat(bridgeRoom)}
                    title={t("openBridgeChat")}
                    aria-label={t("openBridgeChatNamed", { network: name })}
                    data-testid="chat-bridge-open-room"
                  >
                    <MessageSquare className="size-4" />
                  </Button>
                )}
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => onRemove({ bridge: bridge.id, network: name, login, only: logins.length === 1 })}
                  aria-label={t("removeNamed", { name: login.name })}
                >
                  {t("remove")}
                </Button>
              </li>
            );
          })}
        </ul>
      ) : (
        !bridge.error && <p className="text-xs text-muted-foreground">{t("noAccounts")}</p>
      )}
    </div>
  );
}

function Networks() {
  const t = useTranslations("settings.chat");
  const bridges = useChatBridges();
  const [adding, setAdding] = useState<string | null>(null);
  const [removing, setRemoving] = useState<DisconnectTarget | null>(null);
  const opener = useRef<HTMLElement | null>(null);
  const addingBridge = bridges.data?.bridges.find((b) => b.id === adding) ?? null;
  // Focus goes back to Remove (the dialog does that); once the account is
  // gone, its Remove button is too, and focus goes to the network's card.
  const closeRemoving = (bridge: string) => {
    setRemoving(null);
    setTimeout(() => {
      if (opener.current?.isConnected) return;
      document.querySelector<HTMLElement>(`[data-testid="chat-bridge"][data-bridge="${bridge}"] button:not([disabled])`)?.focus();
    }, 0);
  };

  return (
    <SettingsSection id="setting-chat-networks" title={t("networksTitle")} description={t("networksDescription")}>
      {bridges.isLoading && (
        <div className="p-4">
          <SettingsLoading label={t("loadingNetworks")} />
        </div>
      )}
      {bridges.isError && <p className="p-4 text-sm text-destructive">{t("loadFailed")}</p>}
      {bridges.data?.bridges.map((b) => <BridgeCard key={b.id} bridge={b} onRemove={(target) => {
        opener.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
        setRemoving(target);
      }} onAdd={() => setAdding(b.id)} />)}
      {bridges.data && (
        <MoreNetworks
          have={bridges.data.bridges.flatMap((b) => [b.id.toLowerCase(), String(typeof b.network === "string" ? b.network : b.id).toLowerCase()])}
        />
      )}
      {removing && <DisconnectDialog target={removing} onClose={() => closeRemoving(removing.bridge)} />}
      {addingBridge && <BridgeLoginDialog bridge={addingBridge} onClose={() => setAdding(null)} />}
    </SettingsSection>
  );
}

/**
 * The networks Rave supports, shown where the connect list is not (chat off,
 * a server without bridges, the demo), so everyone can see what Rave reaches.
 */
function SupportedNetworks({ reason }: { reason: "off" | "none" | "demo" }) {
  const t = useTranslations("settings.chat");
  const note = reason === "demo" ? t("supportedDemo") : reason === "off" ? t("supportedOff") : t("supportedNone");
  return (
    <SettingsSection id="setting-chat-networks" title={t("networksTitle")} description={`${t("supported")} ${note}`}>
      <ul className="flex flex-wrap gap-x-5 gap-y-3 p-4" data-testid="chat-supported-networks">
        {[...STACK_NETWORKS, "matrix"].map((n) => (
          <li key={n} className="flex items-center gap-2 text-sm" data-network={n}>
            <NetworkIcon network={n} className="size-5 shrink-0" />
            {networkName(n)}
          </li>
        ))}
      </ul>
    </SettingsSection>
  );
}

/**
 * The networks Rave can bridge that this server has not set up, so users see
 * they exist: each with what the server's admin does to add it.
 */
function MoreNetworks({ have }: { have: string[] }) {
  const t = useTranslations("settings.chat");
  const missing = STACK_NETWORKS.filter((n) => !have.includes(n));
  if (missing.length === 0) return null;
  return (
    <details className="group p-4" data-testid="chat-more-networks">
      <summary className="cursor-pointer text-sm font-medium">{t("moreNetworks", { count: missing.length })}</summary>
      <p className="mt-2 text-xs text-muted-foreground">{t("moreNetworksDescription")}</p>
      <ul className="mt-2 space-y-2">
        {missing.map((n) => (
          <li key={n} className="flex items-start gap-3" data-testid="chat-more-network" data-network={n}>
            <NetworkIcon network={n} className="size-6 shrink-0" />
            <div className="min-w-0 text-sm">
              <div className="font-medium">{networkName(n)}</div>
              <div className="text-xs text-muted-foreground">
                {t("moreNetworksHow", { id: n })}
                {n === "telegram" && <> {t("moreNetworksTelegram")}</>}
              </div>
            </div>
          </li>
        ))}
      </ul>
    </details>
  );
}

/**
 * How messages are laid out: per network (bubbles for phone networks, compact
 * for Slack and Matrix), or always one way; whether the others see the user
 * typing; and how long opened media stay in the server's cache.
 */
function LayoutSetting() {
  const t = useTranslations("settings.chat");
  const { data: prefs } = useDisplayPreferences();
  const save = useSavePrefs();
  return (
    <SettingsSection>
      <SettingsRow id="setting-chat-layout" label={t("layout")} description={t("layoutDescription")}>
        <SegmentedControl<ChatLayoutPref>
          ariaLabel={t("layout")}
          value={prefs?.chat_layout ?? "auto"}
          options={[
            { value: "auto", label: t("layoutAuto") },
            { value: "bubbles", label: t("layoutBubbles") },
            { value: "compact", label: t("layoutCompact") },
          ]}
          onChange={(chat_layout) => save({ chat_layout })}
        />
      </SettingsRow>
      <SettingsRow id="setting-chat-typing" label={t("sendTyping")} description={t("sendTypingDescription")}>
        <Switch
          aria-label={t("sendTyping")}
          checked={prefs?.chat_send_typing !== false}
          onChange={(chat_send_typing) => save({ chat_send_typing })}
        />
      </SettingsRow>
      <SettingsRow id="setting-chat-media-retention" label={t("mediaRetention")} description={t("mediaRetentionDescription")}>
        <SegmentedControl<ChatMediaRetention>
          ariaLabel={t("mediaRetention")}
          value={prefs?.chat_media_retention ?? "90"}
          options={[
            { value: "30", label: t("retention30") },
            { value: "90", label: t("retention90") },
            { value: "365", label: t("retention365") },
            { value: "forever", label: t("retentionForever") },
          ]}
          onChange={(chat_media_retention) => save({ chat_media_retention })}
        />
      </SettingsRow>
    </SettingsSection>
  );
}

/**
 * Push notifications for new chat messages: on or off, and per network (the
 * bridges' networks, and Matrix for rooms not bridged). Never for the user's
 * own messages, rooms muted in Matrix or the room open in front.
 */
function NotifySetting({ bridgesAvailable }: { bridgesAvailable: boolean }) {
  const t = useTranslations("settings.chat");
  const { data: prefs } = useNotificationPreferences();
  const update = useUpdateNotificationPreferences();
  const bridges = useChatBridges(bridgesAvailable);
  if (!prefs) return null;
  const on = prefs.chat_enabled ?? true;
  const muted = prefs.chat_muted_networks ?? [];
  const mutedLogins = prefs.chat_muted_logins ?? [];
  const bridged = [...new Set((bridges.data?.bridges ?? []).map((b) => String(b.network ?? b.id).toLowerCase()))];
  const networks = bridged.length > 0 ? [...bridged, "matrix"] : [];
  // Each network's logins (two Slack workspaces, two WhatsApp numbers), each with its own switch.
  const loginsOf = (network: string) =>
    (bridges.data?.bridges ?? [])
      .filter((b) => String(b.network ?? b.id).toLowerCase() === network)
      .flatMap((b) => b.logins ?? [])
      .map((l) => ({ ...l, key: (l.mute_key ?? `${network}:${l.id}`).toLowerCase() }));
  const save = (data: { chat_enabled?: boolean; chat_muted_networks?: string[]; chat_muted_logins?: string[] }) =>
    update.mutate(data, { onError: (err) => toast.error(t("notifySaveFailed", { error: err.message })) });
  const setNetwork = (network: string, notify: boolean) =>
    save({ chat_muted_networks: notify ? muted.filter((n) => n !== network) : [...muted, network] });
  const setLogin = (key: string, notify: boolean) =>
    save({ chat_muted_logins: notify ? mutedLogins.filter((k) => k !== key) : [...mutedLogins, key] });

  return (
    <SettingsSection id="setting-chat-notifications" title={t("notifyTitle")} description={t("notifyDescription")}>
      <SettingsRow label={t("notify")} description={t("notifyRowDescription")}>
        <Switch aria-label={t("notify")} checked={on} onChange={(v) => save({ chat_enabled: v })} disabled={update.isPending} />
      </SettingsRow>
      {networks.map((n) => {
        const label = n === "matrix" ? t("notifyOtherRooms") : networkName(n);
        const networkOn = !muted.includes(n);
        return (
          <div key={n}>
            <SettingsRow label={label} className="py-3 pl-8">
              <Switch
                aria-label={t("notifyNetwork", { network: label })}
                checked={networkOn}
                onChange={(v) => setNetwork(n, v)}
                disabled={!on || update.isPending}
              />
            </SettingsRow>
            {loginsOf(n).map((l) => (
              <SettingsRow key={l.key} label={<span className="font-normal">{l.name}</span>} className="py-2 pl-14">
                <Switch
                  aria-label={t("notifyLogin", { name: l.name, network: label })}
                  checked={!mutedLogins.includes(l.key)}
                  onChange={(v) => setLogin(l.key, v)}
                  disabled={!on || !networkOn || update.isPending}
                />
              </SettingsRow>
            ))}
          </div>
        );
      })}
    </SettingsSection>
  );
}

/**
 * The chats muted one by one (a chat's menu): set to mentions only or off by
 * the user, or muted for a while; each with how, and a button to unmute it
 * (a muted-for-a-while chat goes back to what it was, the others to every
 * message).
 */
function MutedChats() {
  const t = useTranslations("settings.chat");
  const tc = useTranslations("chat");
  const rooms = useChatRooms();
  const set = useSetRoomNotify();
  const untilLabel = useSnoozedUntilLabel();
  const list = mutedRooms(rooms.data?.rooms ?? []);
  return (
    <SettingsSection id="setting-chat-muted" title={t("mutedTitle")} description={t("mutedDescription")}>
      {list.length === 0 ? (
        <p className="p-4 text-sm text-muted-foreground" data-testid="chat-muted-empty">
          {t("mutedNone")}
        </p>
      ) : (
        <ul className="divide-y divide-border" data-testid="chat-muted-list">
          {list.map((r) => {
            const snoozed = isSnoozed(r);
            const how = snoozed && r.snoozed_until ? untilLabel(r.snoozed_until) : roomNotify(r) === "mentions" ? tc("notifyMentions") : tc("notifyOff");
            return (
              <li key={r.id} className="flex items-center gap-3 px-4 py-2" data-testid="chat-muted-room">
                <RoomAvatar room={r} className="size-8" />
                <div className="min-w-0 flex-1">
                  <div className="truncate text-sm">{roomTitle(r)}</div>
                  <div className="text-xs text-muted-foreground">{how}</div>
                </div>
                <Button
                  variant="outline"
                  size="sm"
                  disabled={set.isPending && set.variables?.room === r.id}
                  aria-label={t("unmuteNamed", { name: roomTitle(r) })}
                  onClick={() =>
                    set.mutate(
                      { room: r.id, change: snoozed ? { unsnooze: true } : { level: "all" } },
                      { onError: (err) => toast.error(tc("notifyFailed", { error: err.message })) },
                    )
                  }
                >
                  {t("unmute")}
                </Button>
              </li>
            );
          })}
        </ul>
      )}
    </SettingsSection>
  );
}

/**
 * Settings → Chat: turn chat on (Rave keeps the chats on this server) or off,
 * how messages are laid out, and connect accounts on other networks
 * (WhatsApp, Signal, ...) through the server's bridges.
 */
/** Chat is new: says so plainly, and where to report what goes wrong. */
function BetaNotice() {
  const t = useTranslations("settings.chat");
  return (
    <div className="flex items-start gap-3 rounded-lg border border-amber-500/40 bg-amber-500/10 p-3 text-sm" data-testid="chat-beta-notice">
      <span className="shrink-0 rounded-full bg-amber-500 px-2 py-0.5 text-xs font-semibold uppercase tracking-wide text-black">
        {t("betaBadge")}
      </span>
      <p className="min-w-0 text-foreground/90">
        {t("betaText")}{" "}
        <a href="https://github.com/henrikekblad/rave/issues" target="_blank" rel="noopener noreferrer" className="text-primary underline underline-offset-2">
          {t("betaReport")}
        </a>
      </p>
    </div>
  );
}

export function ChatSettings() {
  const t = useTranslations("settings.chat");
  const { data: state } = useChatState();
  const connect = useConnectChat();
  const disconnect = useDisconnectChat();
  // The demo's chat is shared: it cannot be turned off.
  const demo = useDemo();
  const qc = useQueryClient();
  // Back from a Matrix homeserver's sign-in page.
  useEffect(() => {
    if (announceChatConnect()) void qc.invalidateQueries({ queryKey: CHAT_STATE_KEY });
  }, [qc]);

  if (!state?.mode) return null;

  const turnOn = () =>
    connect.mutate(undefined, {
      onSuccess: () => toast.success(t("turnedOn")),
      onError: (err) => toast.error(t("turnOnFailed", { error: err.message })),
    });
  const turnOff = async () => {
    if (!(await confirmDialog({ message: t("confirmTurnOff"), confirmLabel: t("turnOff"), destructive: true }))) return;
    disconnect.mutate(undefined, {
      onSuccess: () => toast.success(t("turnedOff")),
      onError: (err) => toast.error(t("turnOffFailed", { error: err.message })),
    });
  };

  return (
    <SettingsPage title={t("title")} description={t("description")}>
      <BetaNotice />
      {state.mode === "internal" && (
        <SettingsSection id="setting-chat">
          <SettingsRow
            label={state.connected ? t("onAs", { userId: state.user_id ?? "" }) : t("turnOnLabel")}
            description={t("storedHere")}
          >
            {state.connected && demo ? (
              <DemoLocked reason="lockedChat">
                {(locked) => (
                  <Button variant="outline" size="sm" className={LOCKED_CLASS} {...locked}>
                    {t("turnOff")}
                  </Button>
                )}
              </DemoLocked>
            ) : state.connected ? (
              <Button variant="outline" size="sm" onClick={() => void turnOff()} disabled={disconnect.isPending}>
                {t("turnOff")}
              </Button>
            ) : (
              <Button size="sm" onClick={turnOn} disabled={connect.isPending}>
                {t("turnOn")}
              </Button>
            )}
          </SettingsRow>
        </SettingsSection>
      )}
      {state.connected && state.bridges_available && !demo ? (
        <Networks />
      ) : (
        <SupportedNetworks reason={demo ? "demo" : state.mode === "internal" && !state.connected ? "off" : "none"} />
      )}
      {(state.external_available !== false || state.external) && <MatrixAccountSection account={state.external ?? null} />}
      {chatIsOn(state) && <LayoutSetting />}
      {chatIsOn(state) && <NotifySetting bridgesAvailable={state.connected && state.bridges_available} />}
      {!demo && <ChatHistory />}
      {chatIsOn(state) && <ChatSearchIndexSetting />}
      {chatIsOn(state) && <ChatKeepDeletedSetting />}
      {chatIsOn(state) && <MutedChats />}
    </SettingsPage>
  );
}

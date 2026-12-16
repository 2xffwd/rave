"use client";

import { useId, useMemo, useState } from "react";
import { Bookmark, BookmarkCheck, BookmarkPlus, Loader2, MoreVertical, Search, X } from "lucide-react";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import { useChatBridges, useChatState } from "@/hooks/useChat";
import { useSaveSearch, useDeleteSavedSearch, useSavedSearches, type SavedSearch } from "@/hooks/useSavedSearches";
import { chatSearchReady } from "@/lib/chatSearch";
import { networkName, roomNetworks, roomTitle, type ChatFilter } from "@/lib/chat";
import {
  applyChatFilter,
  chatSearchText,
  combinedFilter,
  filterNetwork,
  filterRoom,
  networkLogins,
  parseChatFilter,
  type LoginNames,
} from "@/lib/chatFilter";
import { formatListDate } from "@/lib/i18n/format";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { UnreadBadge } from "@/components/mail/UnreadBadge";
import type { ChatRoom } from "@/types/chat";
import { ChatAvatar } from "./ChatAvatar";
import { ChatSearchIndexing, ChatSearchResults } from "./ChatSearchResults";
import { NetworkIcon } from "./NetworkIcon";
import { RowTyping, useRowTyping } from "./TypingIndicator";
import { useShownLabel } from "./useShownLabel";
import { NotifyMark, useRoomNotifyMenu } from "./RoomNotifyMenu";
import { notifyMark } from "@/lib/chatNotify";
import { SavedList } from "./SavedList";
import { useChatFilterHelp } from "./ChatFilterHelp";
import { SavedFilterChip, SavedFilterEditor } from "./SavedFilters";

/** The room's network; for the user's own Matrix account also its homeserver. */
export function NetworkBadge({ network, server, className }: { network: string | null; server?: string | null; className?: string }) {
  const name = networkName(network);
  return (
    <span
      data-testid="network-badge"
      title={server ? `${name} · ${server}` : undefined}
      className={cn(
        "inline-flex max-w-[45%] shrink-0 items-center gap-0.5 overflow-hidden rounded bg-muted px-1 py-px text-[10px] font-medium leading-tight text-muted-foreground",
        className,
      )}
    >
      <NetworkIcon network={network} className="size-2.5 shrink-0" />
      <span className="overflow-hidden text-ellipsis whitespace-nowrap">{server ? `${name} · ${server}` : name}</span>
    </span>
  );
}

/** The room's picture (or, in a chat with one person, theirs), else its letter. */
export function RoomAvatar({ room, className }: { room: ChatRoom; className?: string }) {
  return <ChatAvatar avatar={room.avatar} name={roomTitle(room)} seed={room.id} className={className} testId="chat-room-avatar" />;
}

function FilterButton({ active, onClick, children, testId }: { active: boolean; onClick: () => void; children: React.ReactNode; testId?: string }) {
  return (
    <button
      type="button"
      aria-pressed={active}
      onClick={onClick}
      data-testid={testId}
      className={cn(
        "shrink-0 whitespace-nowrap rounded-full px-2.5 py-1 text-xs font-medium transition-colors",
        active ? "bg-primary text-primary-foreground" : "bg-muted text-muted-foreground hover:bg-accent hover:text-foreground",
      )}
    >
      {children}
    </button>
  );
}

function RoomRow({ room, active, onOpen }: { room: ChatRoom; active: boolean; onOpen: () => void }) {
  const t = useTranslations("chat");
  const labelOf = useShownLabel();
  const last = room.last;
  const unread = Math.max(room.unread, room.notifications);
  const marked = unread === 0 && !!room.marked_unread;
  // Off or muted for a while: its own count stays, greyed (not on the Chat icon).
  const quiet = notifyMark(room) === "off";
  const notifyMenu = useRoomNotifyMenu(room);
  const label = last ? labelOf(last) : null;
  const text = !last
    ? ""
    : label === null
      ? (last.body ?? "")
      : last.kind === "media" && last.body
        ? t("withCaption", { label, text: last.body })
        : label;
  const preview = !last
    ? ""
    : last.own
      ? t("ownPreview", { text })
      : room.is_group
        ? t("senderPreview", { name: last.sender_name || last.sender, text })
        : text;
  // Someone typing: "typing…" instead of the last message.
  const typing = useRowTyping(room.id);
  return (
    <li className="group relative">
      <button
        type="button"
        onClick={() => {
          if (notifyMenu.consumeLongPress()) return;
          onOpen();
        }}
        aria-current={active ? "true" : undefined}
        data-testid="chat-room-row"
        {...notifyMenu.triggerProps}
        className={cn(
          "flex w-full select-none items-center gap-3 px-3 py-2.5 text-left transition-colors hover:bg-accent/60",
          active && "bg-accent",
        )}
      >
        <RoomAvatar room={room} />
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-1.5">
            <span className={cn("min-w-0 truncate text-sm", (unread > 0 && !quiet) || marked ? "font-semibold" : "font-medium")}>{roomTitle(room)}</span>
            <NotifyMark room={room} />
            <NetworkBadge network={room.network} server={room.homeserver} />
            <span className="ml-auto shrink-0 text-xs text-muted-foreground">{room.ts ? formatListDate(new Date(room.ts)) : ""}</span>
          </div>
          <div className="flex items-center gap-2">
            <span className={cn("min-w-0 flex-1 truncate text-xs", unread > 0 && !quiet ? "text-foreground" : "text-muted-foreground")}>
              {typing ? <RowTyping text={typing} /> : preview}
            </span>
            {unread > 0 && <UnreadBadge count={unread} muted={quiet} className="shrink-0" />}
            {marked && (
              <span className="size-2.5 shrink-0 rounded-full bg-primary" role="img" aria-label={t("markedUnreadLabel")} data-testid="chat-marked-unread" />
            )}
          </div>
        </div>
      </button>
      <button
        type="button"
        aria-label={t("notifyMenu", { name: roomTitle(room) })}
        aria-haspopup="menu"
        data-testid="chat-room-menu"
        onClick={(e) => notifyMenu.openAt(e.currentTarget)}
        className="absolute right-1 top-1/2 hidden -translate-y-1/2 rounded bg-background p-1 text-muted-foreground shadow-sm hover:bg-accent hover:text-foreground group-hover:block"
      >
        <MoreVertical className="size-4" aria-hidden />
      </button>
      {notifyMenu.menu}
    </li>
  );
}

/**
 * The chats: fixed filters (People, Groups, then one per network the chats
 * come from, and under a network with several logins one per login; one at a
 * time, a second click shows all again), the saved filters, a field for names
 * and filter operators (see lib/chatFilter.ts, "?" lists them), and the rooms,
 * newest first. With `messageSearch` the field also searches the messages (two
 * letters or more, or a search operator): the chats that match, then the
 * messages that do.
 */
export function RoomList({
  rooms,
  loading,
  error,
  activeId,
  onOpen,
  messageSearch = false,
  query: shownQuery,
  onQueryChange,
  menu,
  actions,
}: {
  rooms: ChatRoom[];
  loading: boolean;
  error: boolean;
  activeId: string | null;
  onOpen: (id: string) => void;
  /** The field also searches messages (needs the chat search API). */
  messageSearch?: boolean;
  /** What is typed in the field, when kept outside (else here). */
  query?: string;
  onQueryChange?: (query: string) => void;
  /** Before the title: the tab's ☰ (ChatTabMenu), given a way to show the saved messages. */
  menu?: (showSaved: () => void) => React.ReactNode;
  /** After the title, at the right (the "+" for new chats). */
  actions?: React.ReactNode;
}) {
  const t = useTranslations("chat");
  const [filter, setFilter] = useState<ChatFilter | null>(null);
  // The saved messages instead of the chats.
  const [saved, setSaved] = useState(false);
  const [ownQuery, setOwnQuery] = useState("");
  const [editing, setEditing] = useState<SavedSearch | null>(null);
  const query = shownQuery ?? ownQuery;
  const setQuery = onQueryChange ?? setOwnQuery;
  const debounced = useDebouncedValue(query.trim(), 300);
  const parsed = useMemo(() => parseChatFilter(debounced), [debounced]);
  const searchText = chatSearchText(parsed);
  const searching = messageSearch && !saved && (chatSearchReady(parsed.words) || parsed.searchOps.length > 0);

  // The logins of networks with several (two WhatsApp numbers): chips of their own and names for account:.
  const chat = useChatState();
  const bridges = useChatBridges(!!chat.data?.connected && !!chat.data?.bridges_available);
  const loginNames = useMemo<LoginNames>(() => {
    const m: LoginNames = new Map();
    for (const b of bridges.data?.bridges ?? []) {
      const network = String(b.network ?? b.id).toLowerCase();
      for (const l of b.logins ?? []) m.set((l.mute_key ?? `${network}:${l.id}`).toLowerCase(), l.name || l.id);
    }
    return m;
  }, [bridges.data]);
  const savedFilters = useSavedSearches("chat");
  const saveFilter = useSaveSearch("chat");
  const removeFilter = useDeleteSavedSearch("chat");

  const networks = useMemo(() => roomNetworks(rooms), [rooms]);
  const shown = useMemo(() => applyChatFilter(rooms, filter, query, loginNames), [rooms, filter, query, loginNames]);
  const activeNetwork = filter?.startsWith("net:") ? filter.slice(4) : filter?.startsWith("login:") ? filter.slice(6).split(":")[0] : null;
  const logins = activeNetwork ? networkLogins(bridges.data?.bridges, activeNetwork) : [];
  const current = combinedFilter(filter, query);
  const savedMatch = current ? savedFilters.data?.find((f) => f.query === current) : undefined;
  const toggle = (f: ChatFilter) => {
    setSaved(false);
    setFilter((cur) => (cur === f ? null : f));
  };
  const runSaved = (f: SavedSearch) => {
    setSaved(false);
    setFilter(null);
    setQuery(savedMatch?.id === f.id ? "" : f.query);
  };
  const insert = (example: string) => {
    setSaved(false);
    setQuery(query.trim() ? `${query.trim()} ${example}` : example);
  };
  const help = useChatFilterHelp({ onInsert: insert, searchable: messageSearch, id: useId() });
  const searchNetwork = filter?.startsWith("net:") ? filter.slice(4) : (activeNetwork ?? filterNetwork(parsed));

  return (
    <div className="flex min-h-0 flex-1 flex-col">
      <div className="space-y-2 border-b border-border p-3">
        <div className="flex items-center">
          {menu?.(() => {
            setFilter(null);
            setSaved(true);
          })}
          <h1 className="text-lg font-semibold">{t("title")}</h1>
          {actions}
        </div>
        <div role="group" aria-label={t("filters")} className="flex flex-wrap gap-1.5 max-md:flex-nowrap max-md:overflow-x-auto max-md:[scrollbar-width:none]">
          <FilterButton active={filter === "people"} onClick={() => toggle("people")}>
            {t("people")}
          </FilterButton>
          <FilterButton active={filter === "groups"} onClick={() => toggle("groups")}>
            {t("groups")}
          </FilterButton>
          {networks.map((n) => (
            <FilterButton key={n} active={filter === `net:${n}` || (filter?.startsWith(`login:${n}:`) ?? false)} onClick={() => toggle(`net:${n}`)}>
              <span className="inline-flex items-center gap-1">
                <NetworkIcon network={n} className="size-3.5" />
                {networkName(n)}
              </span>
            </FilterButton>
          ))}
          <FilterButton
            active={saved}
            onClick={() => {
              setFilter(null);
              setSaved((s) => !s);
            }}
          >
            <span className="inline-flex items-center gap-1" data-testid="chat-filter-saved">
              <Bookmark className="size-3.5" />
              {t("savedFilter")}
            </span>
          </FilterButton>
          {(savedFilters.data ?? []).map((f) => (
            <SavedFilterChip key={f.id} filter={f} active={!saved && savedMatch?.id === f.id} onRun={() => runSaved(f)} onEdit={() => setEditing(f)} />
          ))}
        </div>
        {logins.length > 0 && (
          <div role="group" aria-label={t("filterAccounts", { network: networkName(activeNetwork) })} className="flex flex-wrap gap-1.5 pl-2 max-md:flex-nowrap max-md:overflow-x-auto max-md:[scrollbar-width:none]" data-testid="chat-login-filters">
            {logins.map((l) => (
              <FilterButton
                key={l.key}
                testId="chat-login-filter"
                active={filter === `login:${l.key}`}
                onClick={() => {
                  setSaved(false);
                  setFilter((cur) => (cur === `login:${l.key}` ? `net:${activeNetwork}` : `login:${l.key}`));
                }}
              >
                {l.name}
              </FilterButton>
            ))}
          </div>
        )}
        {editing && (
          <SavedFilterEditor
            key={editing.id}
            filter={editing}
            onClose={() => setEditing(null)}
            onChanged={(q) => {
              // The filter shown follows its change; a deleted one stays typed in.
              if (q !== null && savedMatch?.id === editing.id) {
                setFilter(null);
                setQuery(q);
              }
            }}
          />
        )}
        <div className="relative">
          <Search className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" aria-hidden />
          <input
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Escape" && query) {
                e.preventDefault();
                e.stopPropagation();
                setQuery("");
              }
            }}
            placeholder={messageSearch ? t("searchPlaceholder") : t("filterPlaceholder")}
            aria-label={messageSearch ? t("searchPlaceholder") : t("filterPlaceholder")}
            className={`w-full text-ellipsis rounded-md border border-border bg-background py-1.5 pl-8 ${query ? "pr-20" : "pr-9"} text-sm focus:outline-none focus:ring-2 focus:ring-primary/50 [&::-webkit-search-cancel-button]:hidden`}
          />
          <div className="absolute right-1 top-1/2 flex -translate-y-1/2 items-center gap-0.5">
            {current && (
              <button
                type="button"
                onClick={() => (savedMatch ? removeFilter.mutate(savedMatch.id) : saveFilter.mutate({ query: current }))}
                aria-label={savedMatch ? t("removeSavedFilter") : t("saveFilter")}
                title={savedMatch ? t("savedFilterAs", { name: savedMatch.name }) : t("saveFilter")}
                data-testid="chat-save-filter"
                className="rounded p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
              >
                {savedMatch ? <BookmarkCheck className="size-3.5 text-primary" /> : <BookmarkPlus className="size-3.5" />}
              </button>
            )}
            {query && (
              <button
                type="button"
                onClick={() => setQuery("")}
                aria-label={t("clearSearch")}
                title={t("clearSearch")}
                className="rounded p-1 text-muted-foreground hover:bg-accent hover:text-foreground"
              >
                <X className="size-3.5" />
              </button>
            )}
            {help.helpButton}
          </div>
          {help.panel}
        </div>
        {messageSearch && <ChatSearchIndexing />}
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto">
        {saved ? (
          <SavedList />
        ) : searching ? (
          <>
            {/* Chats by name only when a name is typed: with operators alone (has:image) every chat would match. */}
            {parsed.words.trim() !== "" && shown.length > 0 && (
              <section aria-label={t("searchChats")}>
                <div className="px-3 pb-1 pt-3 text-xs font-semibold uppercase tracking-wide text-muted-foreground">{t("searchChats")}</div>
                <ul className="divide-y divide-border" data-testid="chat-room-list">
                  {shown.map((r) => (
                    <RoomRow key={r.id} room={r} active={r.id === activeId} onOpen={() => onOpen(r.id)} />
                  ))}
                </ul>
              </section>
            )}
            <ChatSearchResults query={searchText} network={searchNetwork ?? undefined} room={filterRoom(parsed, rooms)} />
          </>
        ) : loading ? (
          <div className="flex justify-center p-6">
            <Loader2 className="size-5 animate-spin text-muted-foreground" />
          </div>
        ) : error ? (
          <p className="p-6 text-center text-sm text-destructive">{t("loadFailed")}</p>
        ) : shown.length === 0 ? (
          <p className="p-6 text-center text-sm text-muted-foreground">{rooms.length === 0 ? t("noRooms") : t("noMatches")}</p>
        ) : (
          <ul className="divide-y divide-border" data-testid="chat-room-list" data-network-filter={filter ?? ""}>
            {shown.map((r) => (
              <RoomRow key={r.id} room={r} active={r.id === activeId} onOpen={() => onOpen(r.id)} />
            ))}
          </ul>
        )}
      </div>
    </div>
  );
}

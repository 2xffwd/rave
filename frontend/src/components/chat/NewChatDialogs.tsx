"use client";

import { useMemo, useState, type FormEvent } from "react";
import { Dialog, DropdownMenu } from "radix-ui";
import { Check, Hash, Loader2, Plus, Search, UserPlus, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { boardErrorMessage } from "@/hooks/useBoards";
import { useChatBridges, useChatState } from "@/hooks/useChat";
import {
  personAvatar,
  useAddressPreview,
  useBridgeChatCaps,
  useChatPeople,
  useCreateChat,
  useJoinAddress,
  type AddressPreview,
  type ChatPerson,
  type NewChatTarget,
} from "@/hooks/useChatNew";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import { ApiRequestError } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { useChatNewStore } from "@/stores/useChatNewStore";
import type { ChatAccount } from "@/types/chat";
import { ChatAvatar } from "./ChatAvatar";

type T = ReturnType<typeof useTranslations>;

/** The server's refusal as a sentence for these dialogs (the generic message otherwise). */
export function newChatError(t: T, err: unknown): string {
  const code = err instanceof ApiRequestError ? err.code : undefined;
  switch (code) {
    case "CHAT_ADDRESS_INVALID":
      return t("joinInvalid");
    case "CHAT_ADDRESS_PERSON":
      return t("joinPerson");
    case "CHAT_ADDRESS_NOT_FOUND":
      return t("joinNotFound");
    case "CHAT_ADDRESS_REMOTE":
      return t("joinRemote");
    case "CHAT_JOIN_FORBIDDEN":
      return t("joinForbidden");
    case "CHAT_NEW_OWN":
      return t("newChatOwn");
    case "CHAT_DM_UNSUPPORTED":
      return t("newChatDmUnsupported");
    case "CHAT_GROUP_UNSUPPORTED":
      return t("newChatGroupUnsupported");
    case "CHAT_GROUP_NAME_REQUIRED":
      return t("newChatGroupNameRequired");
    case "CHAT_GROUP_SIZE":
      return t("newChatGroupSize");
    case "CHAT_NO_LOGIN":
      return t("newChatNoLogin");
    case "BOARD_LIMIT":
    case "BOARD_FAILED":
      return boardErrorMessage(err);
    default:
      return err instanceof Error ? err.message : String(err);
  }
}

/** The ☰'s and the list header's way in: both chat dialogs, open while the store says so. */
export function NewChatDialogs() {
  const dialog = useChatNewStore((s) => s.dialog);
  const close = useChatNewStore((s) => s.close);
  if (dialog === "new") return <NewChatDialog onClose={close} />;
  if (dialog === "join") return <JoinAddressDialog onClose={close} />;
  return null;
}

/** The "+" beside the chat list's title (wider layouts, where the tab has no ☰): New chat, Join by address. */
export function NewChatButton() {
  const t = useTranslations("chat");
  const open = useChatNewStore((s) => s.open);
  return (
    <DropdownMenu.Root>
      <DropdownMenu.Trigger asChild>
        <button
          type="button"
          aria-label={t("newChatMenu")}
          title={t("newChatMenu")}
          data-testid="chat-new-button"
          className="ml-auto rounded p-1.5 text-muted-foreground hover:bg-accent hover:text-foreground"
        >
          <Plus className="size-4" />
        </button>
      </DropdownMenu.Trigger>
      <DropdownMenu.Portal>
        <DropdownMenu.Content align="end" className="z-50 min-w-48 rounded-md border border-border bg-popover p-1 shadow-md">
          <DropdownMenu.Item
            onSelect={() => open("new")}
            className="flex cursor-pointer items-center gap-2 rounded px-2 py-1.5 text-sm outline-none data-[highlighted]:bg-accent"
          >
            <UserPlus className="size-4" />
            {t("newChat")}
          </DropdownMenu.Item>
          <DropdownMenu.Item
            onSelect={() => open("join")}
            className="flex cursor-pointer items-center gap-2 rounded px-2 py-1.5 text-sm outline-none data-[highlighted]:bg-accent"
          >
            <Hash className="size-4" />
            {t("joinByAddress")}
          </DropdownMenu.Item>
        </DropdownMenu.Content>
      </DropdownMenu.Portal>
    </DropdownMenu.Root>
  );
}

function Shell({ title, description, testId, onClose, children }: { title: string; description: string; testId: string; onClose: () => void; children: React.ReactNode }) {
  const t = useTranslations("chat");
  return (
    <Dialog.Root open onOpenChange={(o) => !o && onClose()}>
      <Dialog.Portal>
        <Dialog.Overlay className="fixed inset-0 z-50 bg-black/50" />
        <Dialog.Content
          data-testid={testId}
          className="fixed left-1/2 top-1/2 z-50 flex max-h-[85vh] w-[calc(100%-2rem)] max-w-md -translate-x-1/2 -translate-y-1/2 flex-col rounded-xl border border-border bg-background p-5 shadow-2xl"
        >
          <div className="flex items-start gap-2">
            <Dialog.Title className="flex-1 text-lg font-semibold">{title}</Dialog.Title>
            <Dialog.Close asChild>
              <button type="button" aria-label={t("close")} className="rounded p-1 text-muted-foreground hover:bg-accent">
                <X className="size-4" />
              </button>
            </Dialog.Close>
          </div>
          <Dialog.Description className="mb-3 text-sm text-muted-foreground">{description}</Dialog.Description>
          {children}
        </Dialog.Content>
      </Dialog.Portal>
    </Dialog.Root>
  );
}

const fieldClass = "w-full rounded-md border border-border bg-background px-2.5 py-1.5 text-sm outline-none focus:ring-2 focus:ring-primary/50";

/** The user's accounts to join with, when there is a choice: the server's own and their own Matrix account. */
function useAccounts(): { main: string | null; external: string | null } {
  const state = useChatState();
  return { main: state.data?.user_id ?? null, external: state.data?.external?.user_id ?? null };
}

export function JoinAddressDialog({ onClose }: { onClose: () => void }) {
  const t = useTranslations("chat");
  const accounts = useAccounts();
  const [address, setAddress] = useState("");
  const [account, setAccount] = useState<ChatAccount | "auto">("auto");
  const preview = useAddressPreview();
  const join = useJoinAddress();
  const shown: AddressPreview | undefined = preview.data;
  const asked = account === "auto" ? undefined : account;

  const lookUp = (e?: FormEvent) => {
    e?.preventDefault();
    if (!address.trim()) return;
    join.reset();
    preview.mutate({ address: address.trim(), account: asked });
  };
  const doJoin = () => {
    if (!shown) return;
    join.mutate({ address: address.trim(), account: shown.account }, { onSuccess: onClose });
  };
  const action = shown?.action;
  const closedRoom = action === "closed" || action === "closed_board";
  const board = !!shown?.is_board;
  const note =
    action === "closed"
      ? t("joinForbidden")
      : action === "closed_board"
        ? t("joinBoardForbidden")
        : action === "open_board"
          ? t("joinBoardOpen")
          : action === "accept_board"
            ? t("joinBoardInvited")
            : action === "join_board"
              ? t("joinBoardJoin")
              : null;
  const confirm =
    action === "open"
      ? t("joinOpen")
      : action === "accept"
        ? t("joinAccept")
        : action === "open_board"
          ? t("joinBoardOpenButton")
          : action === "accept_board" || action === "join_board" || action === "closed_board"
            ? t("joinBoardAcceptButton")
            : t("joinConfirm");
  const error = preview.error ?? join.error;
  // Joining a board refused: the owner invites.
  const errorText = error && board && error instanceof ApiRequestError && error.code === "CHAT_JOIN_FORBIDDEN" ? t("joinBoardForbidden") : error ? newChatError(t, error) : null;

  return (
    <Shell title={t("joinTitle")} description={t("joinDescription")} testId="chat-join-dialog" onClose={onClose}>
      <form onSubmit={lookUp} className="space-y-2">
        <input
          autoFocus
          value={address}
          onChange={(e) => {
            setAddress(e.target.value);
            if (preview.data || preview.error) preview.reset();
          }}
          placeholder={t("joinPlaceholder")}
          aria-label={t("joinPlaceholder")}
          data-testid="chat-join-address"
          className={fieldClass}
        />
        {accounts.external && (
          <select
            value={account}
            onChange={(e) => {
              setAccount(e.target.value as ChatAccount | "auto");
              preview.reset();
            }}
            aria-label={t("joinAccount")}
            className={fieldClass}
          >
            <option value="auto">{t("joinAccountAuto")}</option>
            <option value="main">{t("joinAccountMain", { id: accounts.main ?? "" })}</option>
            <option value="external">{t("joinAccountExternal", { id: accounts.external })}</option>
          </select>
        )}
        {!shown && (
          <div className="flex justify-end">
            <Button type="submit" size="sm" disabled={!address.trim() || preview.isPending} data-testid="chat-join-lookup">
              {preview.isPending && <Loader2 className="size-4 animate-spin" />}
              {t("joinLookUp")}
            </Button>
          </div>
        )}
      </form>
      {shown && (
        <div className="mt-3 space-y-3" data-testid="chat-join-preview">
          <div className="flex items-center gap-3">
            <ChatAvatar avatar={personAvatar(shown.avatar, shown.account)} name={shown.name ?? shown.alias ?? shown.room} seed={shown.room} className="size-10 text-sm" />
            <div className="min-w-0 flex-1">
              <div className="truncate font-medium">{shown.name ?? shown.alias ?? shown.room}</div>
              <div className="truncate text-xs text-muted-foreground">
                {[shown.alias !== (shown.name ?? shown.alias) ? shown.alias : null, shown.members != null ? t("joinMembers", { count: shown.members }) : null]
                  .filter(Boolean)
                  .join(" · ")}
              </div>
            </div>
          </div>
          {shown.topic && <p className="line-clamp-4 whitespace-pre-line text-sm text-muted-foreground">{shown.topic}</p>}
          {shown.is_space && <p className="text-sm text-muted-foreground">{t("joinSpace")}</p>}
          {note && (
            <p className="text-sm text-muted-foreground" data-testid="chat-join-note">
              {note}
            </p>
          )}
          <div className="flex justify-end gap-2">
            <Button type="button" variant="ghost" size="sm" onClick={onClose}>
              {t("cancel")}
            </Button>
            <Button type="button" size="sm" onClick={doJoin} disabled={join.isPending || closedRoom} data-testid="chat-join-confirm">
              {join.isPending && <Loader2 className="size-4 animate-spin" />}
              {confirm}
            </Button>
          </div>
        </div>
      )}
      {errorText && (
        <p role="alert" className="mt-2 text-sm text-destructive" data-testid="chat-join-error">
          {errorText}
        </p>
      )}
    </Shell>
  );
}

interface TargetChoice {
  key: string;
  label: string;
  target: NewChatTarget;
}

/** Where a new chat can go: Matrix on each of the user's accounts, and each signed-in login of each bridge. */
function useTargets(): TargetChoice[] {
  const t = useTranslations("chat");
  const state = useChatState();
  const bridges = useChatBridges(!!state.data?.bridges_available);
  return useMemo(() => {
    const out: TargetChoice[] = [];
    if (state.data?.user_id) out.push({ key: "matrix:main", label: t("newChatMatrix", { id: state.data.user_id }), target: { kind: "matrix", account: "main" } });
    const ext = state.data?.external?.user_id;
    if (ext) out.push({ key: "matrix:external", label: t("newChatMatrix", { id: ext }), target: { kind: "matrix", account: "external" } });
    for (const b of bridges.data?.bridges ?? []) {
      for (const l of b.logins ?? []) {
        out.push({ key: `bridge:${b.id}:${l.id}`, label: `${b.name} · ${l.name || l.id}`, target: { kind: "bridge", bridge: b.id, loginId: l.id } });
      }
    }
    return out;
  }, [state.data, bridges.data, t]);
}

export function NewChatDialog({ onClose }: { onClose: () => void }) {
  const t = useTranslations("chat");
  const targets = useTargets();
  const [key, setKey] = useState<string | null>(null);
  const choice = targets.find((c) => c.key === key) ?? targets[0] ?? null;
  const target = choice?.target ?? null;
  const bridge = target?.kind === "bridge" ? target.bridge : null;
  const caps = useBridgeChatCaps(bridge);
  const [query, setQuery] = useState("");
  const searched = useDebouncedValue(query.trim(), 300);
  const people = useChatPeople(target, searched);
  const [picked, setPicked] = useState<ChatPerson[]>([]);
  const [name, setName] = useState("");
  const create = useCreateChat();

  // Another network: start over.
  const chooseTarget = (next: string) => {
    setKey(next);
    setPicked([]);
    setName("");
    create.reset();
  };

  const accountForAvatars: ChatAccount = target?.kind === "matrix" ? target.account : "main";
  const groupCaps = target?.kind === "bridge" ? (caps.data?.group ?? null) : { type: "matrix", min: 1, max: 50, name: true, name_required: false };
  const canGroup = !!groupCaps;
  const isGroup = picked.length > 1;
  const maxPeople = canGroup ? (groupCaps?.max ?? 50) : 1;
  const nameRequired = isGroup && !!groupCaps?.name_required;
  const cannotSearch = target?.kind === "bridge" && caps.data && !caps.data.search && !caps.data.contacts && !caps.data.lookup.phone && !caps.data.lookup.email && !caps.data.lookup.username;

  const toggle = (p: ChatPerson) => {
    create.reset();
    setPicked((cur) => (cur.some((x) => x.id === p.id) ? cur.filter((x) => x.id !== p.id) : cur.length >= maxPeople ? (maxPeople === 1 ? [p] : cur) : [...cur, p]));
  };
  const start = () => {
    if (!target || picked.length === 0) return;
    create.mutate({ target, people: picked, name: isGroup ? name : undefined }, { onSuccess: onClose });
  };

  if (targets.length === 0) {
    return (
      <Shell title={t("newChatTitle")} description={t("newChatDescription")} testId="chat-new-dialog" onClose={onClose}>
        <p className="text-sm text-muted-foreground">{t("newChatNoTargets")}</p>
      </Shell>
    );
  }

  const results = people.data ?? [];
  return (
    <Shell title={t("newChatTitle")} description={t("newChatDescription")} testId="chat-new-dialog" onClose={onClose}>
      <div className="space-y-2">
        {targets.length > 1 && (
          <select value={choice?.key ?? ""} onChange={(e) => chooseTarget(e.target.value)} aria-label={t("newChatNetwork")} data-testid="chat-new-target" className={fieldClass}>
            {targets.map((c) => (
              <option key={c.key} value={c.key}>
                {c.label}
              </option>
            ))}
          </select>
        )}
        {picked.length > 0 && (
          <div className="flex flex-wrap gap-1" data-testid="chat-new-picked">
            {picked.map((p) => (
              <button
                key={p.id}
                type="button"
                onClick={() => toggle(p)}
                className="inline-flex items-center gap-1 rounded-full bg-accent px-2 py-0.5 text-xs"
                aria-label={t("newChatRemove", { name: p.name ?? p.mxid ?? p.id })}
              >
                {p.name ?? p.mxid ?? p.id}
                <X className="size-3" />
              </button>
            ))}
          </div>
        )}
        <div className="relative">
          <Search className="absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" aria-hidden />
          <input
            autoFocus
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={target?.kind === "matrix" ? t("newChatSearchMatrix") : t("newChatSearch")}
            aria-label={t("newChatSearch")}
            data-testid="chat-new-search"
            className={cn(fieldClass, "pl-8")}
          />
        </div>
      </div>
      <div className="mt-2 min-h-24 flex-1 overflow-y-auto" role="listbox" aria-multiselectable={canGroup} aria-label={t("newChatPeople")} data-testid="chat-new-results">
        {cannotSearch ? (
          <p className="p-3 text-sm text-muted-foreground">{t("newChatCannotSearch")}</p>
        ) : people.isFetching && results.length === 0 ? (
          <div className="flex justify-center p-4">
            <Loader2 className="size-5 animate-spin text-muted-foreground" />
          </div>
        ) : people.error ? (
          <p className="p-3 text-sm text-destructive">{newChatError(t, people.error)}</p>
        ) : results.length === 0 ? (
          searched || target?.kind === "bridge" ? <p className="p-3 text-sm text-muted-foreground">{t("newChatNoResults")}</p> : null
        ) : (
          results.map((p) => {
            const on = picked.some((x) => x.id === p.id);
            const label = p.name ?? p.mxid ?? p.id;
            return (
              <button
                key={p.id}
                type="button"
                role="option"
                aria-selected={on}
                onClick={() => toggle(p)}
                className={cn("flex w-full items-center gap-2.5 rounded-md px-2 py-1.5 text-left hover:bg-accent", on && "bg-accent/60")}
              >
                <ChatAvatar avatar={personAvatar(p.avatar, accountForAvatars)} name={label} seed={p.mxid ?? p.id} className="size-8 text-xs" thumb={48} />
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-sm">{label}</span>
                  {(p.mxid && p.name) || p.identifiers?.length ? (
                    <span className="block truncate text-xs text-muted-foreground">
                      {target?.kind === "matrix" ? p.mxid : (p.identifiers ?? []).map((i) => i.replace(/^tel:/, "")).join(", ")}
                    </span>
                  ) : null}
                </span>
                {on && <Check className="size-4 text-primary" />}
              </button>
            );
          })
        )}
      </div>
      {target?.kind === "bridge" && caps.data && !canGroup && picked.length === 1 && <p className="mt-1 text-xs text-muted-foreground">{t("newChatGroupUnsupported")}</p>}
      {isGroup && (
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder={nameRequired ? t("newChatGroupNameNeeded") : t("newChatGroupName")}
          aria-label={t("newChatGroupName")}
          data-testid="chat-new-name"
          maxLength={255}
          className={cn(fieldClass, "mt-2")}
        />
      )}
      {create.error && (
        <p role="alert" className="mt-2 text-sm text-destructive" data-testid="chat-new-error">
          {newChatError(t, create.error)}
        </p>
      )}
      <div className="mt-3 flex justify-end gap-2">
        <Button type="button" variant="ghost" size="sm" onClick={onClose}>
          {t("cancel")}
        </Button>
        <Button
          type="button"
          size="sm"
          onClick={start}
          disabled={picked.length === 0 || create.isPending || (nameRequired && !name.trim())}
          data-testid="chat-new-start"
        >
          {create.isPending && <Loader2 className="size-4 animate-spin" />}
          {isGroup ? t("newChatStartGroup", { count: picked.length }) : t("newChatStart")}
        </Button>
      </div>
    </Shell>
  );
}

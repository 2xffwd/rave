"use client";

import { useEffect, useState, type FormEvent, type ReactNode } from "react";
import { Check, Clock, Loader2, LogOut, Share2, UserPlus, Users, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Switch } from "@/components/ui/switch";
import { ApiRequestError } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { useUiStore } from "@/stores/useUiStore";
import { useChatState, chatIsOn } from "@/hooks/useChat";
import { useChatPeople, type ChatPerson } from "@/hooks/useChatNew";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import {
  boardErrorMessage,
  useAnswerInvite,
  useBoardInvites,
  useBoardMembers,
  useChangeMembers,
  useCreateBoard,
  useLeaveBoard,
  useSetBoardNotices,
  useShareList,
  shareLossOf,
} from "@/hooks/useBoards";
import type { ChatAccount } from "@/types/chat";
import type { BoardMemberRole, TaskList } from "@/types/task";
import { BoardNotifyLevelPicker } from "./CardComments";

const ROLES: BoardMemberRole[] = ["owner", "manager", "member", "viewer"];

const fieldClass =
  "h-9 rounded-md border border-input bg-background px-2 text-sm text-foreground outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 dark:bg-input/30";

/** The chat accounts a board can be on: the main one (when connected) and the user's own Matrix account. */
export function useBoardAccounts(): { account: ChatAccount; label: string; internal: boolean }[] {
  const { data } = useChatState();
  if (!chatIsOn(data) || !data) return [];
  const out: { account: ChatAccount; label: string; internal: boolean }[] = [];
  if (data.connected) out.push({ account: "main", label: data.user_id ?? data.server_name ?? "", internal: data.mode === "internal" });
  if (data.external?.user_id) out.push({ account: "external", label: data.external.user_id, internal: false });
  return out;
}

/** People and a mark for a shared board in the lists. */
export function SharedMark({ list }: { list: TaskList }) {
  const t = useTranslations("tasks.shared");
  if (!list.shared) return null;
  const title = t("sharedWith", { count: list.shared.members });
  return (
    <span role="img" aria-label={title} title={title} className="inline-flex shrink-0 items-center text-muted-foreground" data-testid="task-list-shared">
      <Users className="size-3.5" aria-hidden />
    </span>
  );
}

/** Changes of a shared board's card the chat server has not confirmed yet. */
export function PendingMark() {
  const t = useTranslations("tasks.shared");
  return (
    <span role="img" aria-label={t("pending")} title={t("pending")} className="inline-flex text-muted-foreground" data-testid="card-pending">
      <Clock className="size-3" aria-hidden />
    </span>
  );
}

/** What a shared board's cards are visible to. */
function PrivacyNote({ internal }: { internal: boolean }) {
  const t = useTranslations("tasks.shared");
  return (
    <p className="text-xs text-muted-foreground" data-testid="board-privacy">
      {internal ? t("privacyInternal") : t("privacy")}
    </p>
  );
}

function Modal({ title, onClose, children, testId }: { title: string; onClose: () => void; children: ReactNode; testId: string }) {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [onClose]);
  return (
    <div className="fixed inset-0 z-50 flex items-end justify-center sm:items-center">
      <div className="fixed inset-0 bg-black/50" onClick={onClose} />
      <div
        role="dialog"
        aria-modal="true"
        aria-label={title}
        className="relative z-10 flex max-h-[90dvh] w-full max-w-lg flex-col gap-3 overflow-y-auto rounded-t-lg border border-border bg-card p-5 shadow-lg sm:rounded-lg"
        data-testid={testId}
      >
        <h2 className="text-base font-semibold">{title}</h2>
        {children}
      </div>
    </div>
  );
}

/** Search people on a chat account and pick them (Matrix IDs typed in full are taken as they are). */
function PeoplePicker({ account, picked, onPick }: { account: ChatAccount; picked: string[]; onPick: (id: string) => void }) {
  const t = useTranslations("tasks.shared");
  const [query, setQuery] = useState("");
  const q = useDebouncedValue(query.trim(), 300);
  const { data: people = [], isFetching } = useChatPeople({ kind: "matrix", account }, q);
  const typed = /^@[^:\s]+:\S+$/.test(query.trim()) ? query.trim() : null;
  const options: ChatPerson[] = [
    ...(typed && !people.some((p) => (p.mxid ?? p.id) === typed) ? [{ id: typed, mxid: typed, name: null, avatar: null }] : []),
    ...people,
  ].filter((p) => !picked.includes(p.mxid ?? p.id));
  return (
    <div className="space-y-1">
      <Input aria-label={t("findPeople")} placeholder={t("findPeople")} value={query} maxLength={255} onChange={(e) => setQuery(e.target.value)} />
      {isFetching && <Loader2 className="size-4 animate-spin text-muted-foreground" />}
      {q && options.length > 0 && (
        <ul className="max-h-40 overflow-y-auto rounded-md border border-border" data-testid="board-people-options">
          {options.slice(0, 20).map((p) => (
            <li key={p.mxid ?? p.id}>
              <button
                type="button"
                className="flex w-full flex-col px-2 py-1.5 text-left text-sm hover:bg-accent/50"
                onClick={() => {
                  onPick(p.mxid ?? p.id);
                  setQuery("");
                }}
              >
                <span>{p.name ?? p.mxid ?? p.id}</span>
                {p.name && <span className="text-xs text-muted-foreground">{p.mxid ?? p.id}</span>}
              </button>
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}

/** A new shared board: name, chat account, people to invite; the columns of the open list if asked. */
export function NewBoardDialog({ from, onClose, onCreated }: { from?: TaskList; onClose: () => void; onCreated: (id: number) => void }) {
  const t = useTranslations("tasks.shared");
  const tc = useTranslations("common");
  const accounts = useBoardAccounts();
  const create = useCreateBoard();
  const [name, setName] = useState("");
  const [account, setAccount] = useState<ChatAccount>(accounts[0]?.account ?? "main");
  const [people, setPeople] = useState<string[]>([]);
  const [columns, setColumns] = useState(false);
  const chosen = accounts.find((a) => a.account === account) ?? accounts[0];
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!name.trim() || !chosen) return;
    create.mutate(
      { name: name.trim(), account: chosen.account, people, ...(columns && from ? { columns_from: from.id } : {}) },
      { onSuccess: (r) => onCreated(r.list.id) },
    );
  };
  return (
    <Modal title={t("newBoard")} onClose={onClose} testId="new-board-dialog">
      {accounts.length === 0 ? (
        <p className="text-sm text-muted-foreground">{t("needsChat")}</p>
      ) : (
        <form onSubmit={submit} className="flex flex-col gap-3">
          <Input autoFocus aria-label={t("boardName")} placeholder={t("boardName")} value={name} maxLength={200} onChange={(e) => setName(e.target.value)} />
          {accounts.length > 1 && (
            <label className="flex flex-col gap-1 text-sm">
              <span className="text-xs text-muted-foreground">{t("account")}</span>
              <select
                className={fieldClass}
                value={account}
                onChange={(e) => {
                  setAccount(e.target.value as ChatAccount);
                  setPeople([]);
                }}
              >
                {accounts.map((a) => (
                  <option key={a.account} value={a.account}>
                    {a.label}
                  </option>
                ))}
              </select>
            </label>
          )}
          {chosen && <PeoplePicker key={chosen.account} account={chosen.account} picked={people} onPick={(id) => setPeople((p) => [...p, id])} />}
          {people.length > 0 && (
            <ul className="flex flex-wrap gap-1" aria-label={t("invited")}>
              {people.map((p) => (
                <li key={p} className="inline-flex items-center gap-1 rounded bg-muted px-1.5 py-0.5 text-xs">
                  {p}
                  <button type="button" aria-label={t("unpick", { person: p })} onClick={() => setPeople((xs) => xs.filter((x) => x !== p))}>
                    <X className="size-3" />
                  </button>
                </li>
              ))}
            </ul>
          )}
          {from && from.view === "board" && (
            <label className="flex items-center gap-2 text-sm">
              <input type="checkbox" checked={columns} onChange={(e) => setColumns(e.target.checked)} />
              {t("columnsFrom", { list: from.name })}
            </label>
          )}
          <PrivacyNote internal={!!chosen?.internal} />
          <div className="flex justify-end gap-2">
            <Button type="button" variant="outline" onClick={onClose}>
              {tc("cancel")}
            </Button>
            <Button type="submit" disabled={!name.trim() || create.isPending}>
              {create.isPending && <Loader2 className="size-4 animate-spin" />}
              {t("create")}
            </Button>
          </div>
        </form>
      )}
    </Modal>
  );
}

/** Whether the open list can be shared as a board: one the user can change, not shared yet, with chat on. */
export function canShareList(list: TaskList, accounts: number): boolean {
  return accounts > 0 && list.kind !== "matrix" && list.can_write;
}

/** Share… in an open list's header. */
export function ShareListButton({ list, onShared }: { list: TaskList; onShared: (id: number) => void }) {
  const t = useTranslations("tasks.shared");
  const accounts = useBoardAccounts();
  const [open, setOpen] = useState(false);
  if (!canShareList(list, accounts.length)) return null;
  return (
    <>
      <Button variant="ghost" size="icon" aria-label={t("share")} title={t("share")} onClick={() => setOpen(true)} data-testid="share-list">
        <Share2 className="size-4" />
      </Button>
      {open && (
        <ShareListDialog
          list={list}
          onClose={() => setOpen(false)}
          onShared={(id) => {
            setOpen(false);
            onShared(id);
          }}
        />
      )}
    </>
  );
}

/**
 * Share an existing list as a board: the chat account, people, the board's
 * name, whether done tasks go along. A list of Rave's own becomes the board;
 * a CalDAV or Google list is copied and stays as it is.
 */
export function ShareListDialog({ list, onClose, onShared }: { list: TaskList; onClose: () => void; onShared: (id: number) => void }) {
  const t = useTranslations("tasks.shared");
  const tc = useTranslations("common");
  const accounts = useBoardAccounts();
  const share = useShareList(list.id);
  const [name, setName] = useState(list.name);
  const [account, setAccount] = useState<ChatAccount>(accounts[0]?.account ?? "main");
  const [people, setPeople] = useState<string[]>([]);
  const [done, setDone] = useState(false);
  const chosen = accounts.find((a) => a.account === account) ?? accounts[0];
  const copied = list.kind !== "local";
  const go = (acceptLoss: boolean) => {
    if (!name.trim() || !chosen) return;
    share.mutate({ name: name.trim(), account: chosen.account, people, include_done: done, accept_loss: acceptLoss }, { onSuccess: (r) => onShared(r.list.id) });
  };
  const submit = (e: FormEvent) => {
    e.preventDefault();
    go(false);
  };
  // The server named what the tasks would lose as cards: asked before going on.
  const loss = shareLossOf(share.error);
  return (
    <Modal title={t("shareTitle", { list: list.name })} onClose={onClose} testId="share-list-dialog">
      <form onSubmit={submit} className="flex flex-col gap-3">
        <p className="text-sm text-muted-foreground">{copied ? t("shareCopy", { account: list.account ?? "" }) : t("shareMove")}</p>
        <Input autoFocus aria-label={t("boardName")} placeholder={t("boardName")} value={name} maxLength={200} onChange={(e) => setName(e.target.value)} />
        {accounts.length > 1 && (
          <label className="flex flex-col gap-1 text-sm">
            <span className="text-xs text-muted-foreground">{t("account")}</span>
            <select
              className={fieldClass}
              value={account}
              onChange={(e) => {
                setAccount(e.target.value as ChatAccount);
                setPeople([]);
              }}
            >
              {accounts.map((a) => (
                <option key={a.account} value={a.account}>
                  {a.label}
                </option>
              ))}
            </select>
          </label>
        )}
        {chosen && <PeoplePicker key={chosen.account} account={chosen.account} picked={people} onPick={(id) => setPeople((p) => [...p, id])} />}
        {people.length > 0 && (
          <ul className="flex flex-wrap gap-1" aria-label={t("invited")}>
            {people.map((p) => (
              <li key={p} className="inline-flex items-center gap-1 rounded bg-muted px-1.5 py-0.5 text-xs">
                {p}
                <button type="button" aria-label={t("unpick", { person: p })} onClick={() => setPeople((xs) => xs.filter((x) => x !== p))}>
                  <X className="size-3" />
                </button>
              </li>
            ))}
          </ul>
        )}
        <label className="flex items-center gap-2 text-sm">
          <input type="checkbox" checked={done} onChange={(e) => setDone(e.target.checked)} data-testid="share-include-done" />
          {t("includeDone")}
        </label>
        {!copied && !done && <p className="text-xs text-muted-foreground">{t("doneStay", { list: list.name })}</p>}
        <PrivacyNote internal={!!chosen?.internal} />
        {share.error && !loss && (
          <p className="text-sm text-destructive" role="alert" data-testid="share-error">
            {boardErrorMessage(share.error)}
          </p>
        )}
        {loss ? (
          <div role="alertdialog" aria-label={t("lossTitle")} className="space-y-2 rounded-md border border-border bg-muted/60 p-3 text-sm" data-testid="share-loss">
            <p>{t("lossTitle")}</p>
            <ul className="list-disc space-y-0.5 pl-5">
              {loss.subtasks > 0 && <li>{t("lossSubtasks", { count: loss.subtasks })}</li>}
              {loss.repeating > 0 && <li>{t("lossRepeating", { count: loss.repeating })}</li>}
              {loss.due > 0 && <li>{t("lossDue", { count: loss.due })}</li>}
            </ul>
            <p className="text-xs text-muted-foreground">{t("lossRest")}</p>
            <div className="flex justify-end gap-2">
              <Button type="button" variant="outline" size="sm" onClick={onClose}>
                {tc("cancel")}
              </Button>
              <Button type="button" variant="destructive" size="sm" disabled={share.isPending} onClick={() => go(true)} data-testid="share-anyway">
                {share.isPending && <Loader2 className="size-4 animate-spin" />}
                {t("lossConfirm")}
              </Button>
            </div>
          </div>
        ) : (
          <div className="flex justify-end gap-2">
            <Button type="button" variant="outline" onClick={onClose}>
              {tc("cancel")}
            </Button>
            <Button type="submit" disabled={!name.trim() || !chosen || share.isPending}>
              {share.isPending && <Loader2 className="size-4 animate-spin" />}
              {t("shareConfirm")}
            </Button>
          </div>
        )}
      </form>
    </Modal>
  );
}

/** How far sharing a list as this board has come ("Sharing… 12 of 23"). */
export function ShareProgress({ list }: { list: TaskList }) {
  const t = useTranslations("tasks.shared");
  const p = list.shared?.sharing;
  if (!p) return null;
  return (
    <span className="flex shrink-0 items-center gap-1 text-xs text-muted-foreground" role="status" data-testid="share-progress">
      <Loader2 className="size-3 animate-spin" aria-hidden />
      {t("shareProgress", { sent: p.sent, total: p.total })}
    </span>
  );
}

/** Invitations to shared boards, above the lists: join or decline. */
export function BoardInvites({ onJoined }: { onJoined: (id: number) => void }) {
  const t = useTranslations("tasks.shared");
  const on = useBoardAccounts().length > 0;
  const { data } = useBoardInvites(on);
  const answer = useAnswerInvite();
  const invites = data?.invites ?? [];
  // An invite asked for from the chat list's hint: shown and marked a while.
  const focus = useUiStore((s) => s.boardInviteFocus);
  const lit = focus && invites.some((i) => i.room === focus) ? focus : null;
  useEffect(() => {
    if (!focus || !data) return;
    const el = Array.from(document.querySelectorAll<HTMLElement>("[data-invite-room]")).find((e) => e.dataset.inviteRoom === focus);
    el?.scrollIntoView?.({ block: "nearest" });
    const id = setTimeout(() => useUiStore.getState().setBoardInviteFocus(null), 4000);
    return () => clearTimeout(id);
  }, [focus, data]);
  // Not marked again on coming back.
  useEffect(() => () => useUiStore.getState().setBoardInviteFocus(null), []);
  if (invites.length === 0) return null;
  return (
    <div className="border-b border-border px-3 py-2" data-testid="board-invites">
      <p className="pb-1 text-[11px] font-medium uppercase tracking-wide text-muted-foreground">{t("invites")}</p>
      <ul className="space-y-1.5">
        {invites.map((i) => (
          <li
            key={i.room}
            data-invite-room={i.room}
            data-focused={lit === i.room || undefined}
            className={cn("flex items-center gap-1 rounded text-sm transition-shadow", lit === i.room && "ring-2 ring-primary ring-offset-1 ring-offset-background")}
          >
            <span className="min-w-0 flex-1">
              <span className="block truncate">{i.name ?? t("untitledBoard")}</span>
              {i.inviter && <span className="block truncate text-xs text-muted-foreground">{t("invitedBy", { person: i.inviter_name ?? i.inviter })}</span>}
            </span>
            <Button
              variant="ghost"
              size="icon"
              aria-label={t("join", { board: i.name ?? t("untitledBoard") })}
              disabled={answer.isPending}
              onClick={() => answer.mutate({ room: i.room, join: true }, { onSuccess: (r) => r.list && onJoined(r.list.id) })}
            >
              <Check className="size-4" />
            </Button>
            <Button
              variant="ghost"
              size="icon"
              aria-label={t("decline", { board: i.name ?? t("untitledBoard") })}
              disabled={answer.isPending}
              onClick={() => answer.mutate({ room: i.room, join: false })}
            >
              <X className="size-4" />
            </Button>
          </li>
        ))}
      </ul>
    </div>
  );
}

/** Leave a board; the last owner of a board others are on chooses what happens to it. */
function LeaveBoard({ list, onLeft }: { list: TaskList; onLeft: () => void }) {
  const t = useTranslations("tasks.shared");
  const tc = useTranslations("common");
  const leave = useLeaveBoard(list.id);
  const [asking, setAsking] = useState(false);
  const [lastOwner, setLastOwner] = useState(false);
  const go = (mode?: "leave" | "close") =>
    leave.mutate(mode, {
      onSuccess: onLeft,
      onError: (err) => {
        if (err instanceof ApiRequestError && err.code === "BOARD_LAST_OWNER") setLastOwner(true);
      },
    });
  if (lastOwner) {
    return (
      <div role="alertdialog" aria-label={t("lastOwner")} className="space-y-2 rounded-md border border-border bg-muted/60 p-3 text-sm" data-testid="board-last-owner">
        <p>{t("lastOwner")}</p>
        <div className="flex flex-wrap justify-end gap-2">
          <Button variant="outline" size="sm" onClick={() => setLastOwner(false)}>
            {tc("cancel")}
          </Button>
          <Button variant="outline" size="sm" disabled={leave.isPending} onClick={() => go("leave")}>
            {t("leaveWithoutOwner")}
          </Button>
          <Button variant="destructive" size="sm" disabled={leave.isPending} onClick={() => go("close")}>
            {t("closeBoard")}
          </Button>
        </div>
      </div>
    );
  }
  if (asking) {
    return (
      <div role="alertdialog" aria-label={t("leaveConfirm")} className="space-y-2 rounded-md border border-border bg-muted/60 p-3 text-sm" data-testid="board-leave-confirm">
        <p>{t("leaveConfirm")}</p>
        <div className="flex justify-end gap-2">
          <Button variant="outline" size="sm" onClick={() => setAsking(false)}>
            {tc("cancel")}
          </Button>
          <Button variant="destructive" size="sm" disabled={leave.isPending} onClick={() => go()}>
            {leave.isPending && <Loader2 className="size-4 animate-spin" />}
            {t("leave")}
          </Button>
        </div>
      </div>
    );
  }
  return (
    <Button variant="outline" size="sm" className="self-start" onClick={() => setAsking(true)}>
      <LogOut className="size-4" />
      {t("leave")}
    </Button>
  );
}

/** A shared board's people (invite, roles, remove), its change notices, and leaving it. */
export function BoardSharingDialog({ list, onClose, onLeft }: { list: TaskList; onClose: () => void; onLeft: () => void }) {
  const t = useTranslations("tasks.shared");
  const tr = useTranslations("tasks.shared.roles");
  const tc = useTranslations("common");
  const { data, isLoading } = useBoardMembers(list.id);
  const change = useChangeMembers(list.id);
  const notices = useSetBoardNotices(list.id);
  const [inviting, setInviting] = useState(false);
  const shared = list.shared;
  const account = shared?.account ?? "main";
  const internal = useBoardAccounts().find((a) => a.account === account)?.internal ?? false;
  if (!shared) return null;
  return (
    <Modal title={t("sharing", { board: list.name })} onClose={onClose} testId="board-sharing-dialog">
      <p className="text-xs text-muted-foreground">{t("youAre", { role: tr(shared.role), account: shared.user_id })}</p>
      {isLoading ? (
        <Loader2 className="size-5 animate-spin text-muted-foreground" />
      ) : (
        <ul className="divide-y divide-border rounded-md border border-border" data-testid="board-members">
          {(data?.members ?? []).map((m) => (
            <li key={m.user_id} className="flex items-center gap-2 px-2 py-1.5 text-sm">
              <span className="min-w-0 flex-1">
                <span className="block truncate">
                  {m.name ?? m.user_id}
                  {m.me && <span className="text-muted-foreground"> {t("me")}</span>}
                </span>
                <span className="block truncate text-xs text-muted-foreground">{m.membership === "invite" ? t("invitedState", { id: m.user_id }) : m.user_id}</span>
              </span>
              {data?.can_set_roles && !m.me && m.membership === "join" ? (
                <select
                  aria-label={t("roleOf", { person: m.name ?? m.user_id })}
                  className={fieldClass}
                  value={m.role}
                  disabled={change.isPending}
                  onChange={(e) => change.mutate({ user: m.user_id, role: e.target.value as BoardMemberRole })}
                >
                  {ROLES.map((r) => (
                    <option key={r} value={r}>
                      {tr(r)}
                    </option>
                  ))}
                </select>
              ) : (
                <span className="text-xs text-muted-foreground">{tr(m.role)}</span>
              )}
              {data?.can_remove && !m.me && (
                <Button variant="ghost" size="icon" aria-label={t("remove", { person: m.name ?? m.user_id })} disabled={change.isPending} onClick={() => change.mutate({ remove: m.user_id })}>
                  <X className="size-4" />
                </Button>
              )}
            </li>
          ))}
        </ul>
      )}
      {data?.can_invite &&
        (inviting ? (
          <PeoplePicker account={account} picked={(data?.members ?? []).map((m) => m.user_id)} onPick={(id) => change.mutate({ invite: id }, { onSuccess: () => setInviting(false) })} />
        ) : (
          <Button variant="outline" size="sm" className="self-start" onClick={() => setInviting(true)}>
            <UserPlus className="size-4" />
            {t("invite")}
          </Button>
        ))}
      <div className="flex items-center justify-between gap-3">
        <span className="text-sm">
          <span id="board-notices-label" className="block">
            {t("notices")}
          </span>
          <span className="block text-xs text-muted-foreground">{t("noticesHint")}</span>
        </span>
        <Switch checked={shared.notices} disabled={!shared.can_manage || notices.isPending} onChange={(on) => notices.mutate(on)} aria-labelledby="board-notices-label" />
      </div>
      <BoardNotifyLevelPicker listId={list.id} />
      <PrivacyNote internal={internal} />
      <LeaveBoard list={list} onLeft={onLeft} />
      <div className={cn("flex justify-end")}>
        <Button variant="outline" onClick={onClose}>
          {tc("close")}
        </Button>
      </div>
    </Modal>
  );
}

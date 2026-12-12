"use client";

import { Fragment, useEffect, useMemo, useRef, useState } from "react";
import { Archive, ArrowRight, Bot, ChevronLeft, History, Loader2, MessageSquare, Pencil, Plus, Trash2, UserPlus, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Chip } from "@/components/ui/Chip";
import { ACTIVITY_KINDS, useBoardActivity, type ActivityEntry, type ActivityKind } from "@/hooks/useBoardActivity";
import { formatDateTime } from "@/lib/i18n/format";
import { useTranslations } from "@/lib/i18n";
import type { TaskList } from "@/types/task";
import { useAssignable } from "./Assignees";
import { useHistoryText } from "./CardComments";

const KIND_ICONS: Record<ActivityKind, typeof History> = {
  created: Plus,
  moved: ArrowRight,
  comment: MessageSquare,
  assigned: UserPlus,
  deleted: Trash2,
  edited: Pencil,
  archived: Archive,
};

/**
 * Where the "since your last visit" divider goes: before the first entry
 * (newest first) at or before `lastSeen`, when there is a newer one above
 * it; -1: none.
 */
export function sinceIndex(entries: { ts: number }[], lastSeen: number | null | undefined): number {
  if (lastSeen == null) return -1;
  const i = entries.findIndex((e) => e.ts <= lastSeen);
  return i > 0 ? i : -1;
}

function ActivityRow({
  e,
  title,
  text,
  canOpen,
  onOpen,
}: {
  e: ActivityEntry;
  title: string | null;
  text: string;
  canOpen: boolean;
  onOpen: () => void;
}) {
  const t = useTranslations("tasks.activity");
  const tc = useTranslations("tasks.comments");
  const Icon = KIND_ICONS[e.kind as ActivityKind] ?? History;
  const body = (
    <>
      <Icon className="mt-0.5 size-3.5 shrink-0 text-muted-foreground" aria-hidden />
      <span className="min-w-0 flex-1">
        <span className="block truncate text-sm font-medium">{title || t("untitled")}</span>
        <span className="block text-xs text-muted-foreground">
          {text}
          {e.via === "agent" && (
            <span className="ml-1 inline-flex items-center gap-0.5" title={tc("byAgent")}>
              <Bot className="size-3" aria-hidden />
              {tc("agent")}
            </span>
          )}
        </span>
        {e.action === "comment" && (e.utd || e.body) && (
          <span className="mt-0.5 line-clamp-2 block text-xs break-words">{e.utd ? t("undecryptable") : e.body}</span>
        )}
        {!e.task_id && <span className="block text-xs text-muted-foreground italic">{t("gone")}</span>}
      </span>
      <time className="shrink-0 text-xs text-muted-foreground" dateTime={new Date(e.ts).toISOString()}>
        {formatDateTime(e.ts)}
      </time>
    </>
  );
  return (
    <li data-testid="board-activity-entry" data-kind={e.kind}>
      {canOpen ? (
        <button type="button" onClick={onOpen} className="flex w-full items-start gap-2 px-3 py-2 text-left hover:bg-accent/50 focus-visible:bg-accent/50 focus-visible:outline-none">
          {body}
        </button>
      ) : (
        <div className="flex items-start gap-2 px-3 py-2">{body}</div>
      )}
    </li>
  );
}

/**
 * A shared board's activity log (#67): every card's history and comments,
 * newest first, older ones loaded as the list is scrolled; filters by kind
 * and person; a row opens its card (a card no longer on the board is shown,
 * not opened). On a wide screen it is the side panel, on a phone the whole
 * screen.
 */
export function BoardActivity({
  list,
  isMobile,
  canOpen,
  onOpenTask,
  onClose,
  lastSeen,
}: {
  list: TaskList;
  isMobile: boolean;
  /** Whether a task can be opened (it is among the board's loaded tasks). */
  canOpen: (taskId: string) => boolean;
  onOpenTask: (taskId: string) => void;
  onClose: () => void;
  /**
   * "Since your last visit": the user's visit to this board before this one
   * (ms, from any device; useBoardVisit); a divider goes above the entries
   * up to it. null/undefined: no divider (the first visit).
   */
  lastSeen?: number | null;
}) {
  const t = useTranslations("tasks.activity");
  const tc = useTranslations("common");
  const [kinds, setKinds] = useState<ActivityKind[]>([]);
  const [sender, setSender] = useState<string | null>(null);
  const filter = useMemo(() => ({ kinds, sender }), [kinds, sender]);
  const q = useBoardActivity(list.id, filter);
  const assignable = useAssignable(list);
  const historyText = useHistoryText(list);
  const tco = useTranslations("tasks.comments");
  const entries = useMemo(() => q.data?.pages.flatMap((p) => p.entries) ?? [], [q.data]);
  // A card's title from any entry of it (a deleted card's comes with its deletion).
  const titles = useMemo(() => {
    const m = new Map<string, string>();
    for (const e of entries) if (e.title && !m.has(e.card)) m.set(e.card, e.title);
    return m;
  }, [entries]);
  const divider = sinceIndex(entries, lastSeen);
  const filtering = kinds.length > 0 || sender !== null;

  // Older entries load when the end of the list comes into view.
  const end = useRef<HTMLDivElement>(null);
  const { hasNextPage, isFetchingNextPage, fetchNextPage } = q;
  useEffect(() => {
    const el = end.current;
    if (!el || !hasNextPage || typeof IntersectionObserver === "undefined") return;
    const io = new IntersectionObserver((xs) => {
      if (xs.some((x) => x.isIntersecting) && !isFetchingNextPage) void fetchNextPage();
    });
    io.observe(el);
    return () => io.disconnect();
  }, [hasNextPage, isFetchingNextPage, fetchNextPage]);

  const toggleKind = (k: ActivityKind) => setKinds((ks) => (ks.includes(k) ? ks.filter((x) => x !== k) : [...ks, k]));
  const textOf = (e: ActivityEntry) => {
    if (e.action !== "comment") return historyText(e);
    return t("commented", { name: e.sender_name || assignable.names.get(e.sender) || e.sender });
  };

  return (
    <div className="flex h-full min-h-0 flex-col" role="region" aria-label={t("heading")} data-testid="board-activity">
      <div className="flex items-center gap-1.5 border-b border-border px-3 py-2">
        {isMobile && (
          <Button variant="ghost" size="icon" aria-label={tc("back")} onClick={onClose}>
            <ChevronLeft className="size-5" />
          </Button>
        )}
        <History className="size-4 shrink-0 text-muted-foreground" aria-hidden />
        <h2 className="min-w-0 flex-1 truncate text-sm font-semibold">{t("heading")}</h2>
        {!isMobile && (
          <Button variant="ghost" size="icon" aria-label={t("close")} onClick={onClose}>
            <X className="size-4" />
          </Button>
        )}
      </div>
      <div className="space-y-2 border-b border-border px-3 py-2">
        <div role="group" aria-label={t("kindsLabel")} className="flex flex-wrap gap-1" data-testid="board-activity-kinds">
          <Chip variant="muted" onClick={() => setKinds([])} active={kinds.length === 0}>
            {tc("all")}
          </Chip>
          {ACTIVITY_KINDS.map((k) => (
            <Chip key={k} variant="muted" onClick={() => toggleKind(k)} active={kinds.includes(k)}>
              {t(`kinds.${k}`)}
            </Chip>
          ))}
        </div>
        <div className="flex items-center gap-2">
          <select
            aria-label={t("personLabel")}
            value={sender ?? ""}
            onChange={(ev) => setSender(ev.target.value || null)}
            className="h-7 min-w-0 flex-1 rounded border border-input bg-background px-1 text-xs"
            data-testid="board-activity-person"
          >
            <option value="">{t("everyone")}</option>
            {assignable.people.map((p) => (
              <option key={p.id} value={p.id}>
                {p.id === assignable.me ? `${p.name} (${tco("you")})` : p.name}
              </option>
            ))}
          </select>
          {filtering && (
            <Button
              variant="ghost"
              size="sm"
              onClick={() => {
                setKinds([]);
                setSender(null);
              }}
            >
              {t("clearFilters")}
            </Button>
          )}
        </div>
      </div>
      <div className="min-h-0 flex-1 overflow-y-auto">
        {q.isLoading && <p className="p-4 text-xs text-muted-foreground">{t("loading")}</p>}
        {q.isError && <p className="p-4 text-xs text-destructive">{t("loadFailed")}</p>}
        {q.isSuccess && entries.length === 0 && !hasNextPage && (
          <p className="p-4 text-center text-sm text-muted-foreground">{filtering ? t("noMatch") : t("empty")}</p>
        )}
        <ul className="divide-y divide-border" data-testid="board-activity-list">
          {entries.map((e, i) => (
            <Fragment key={`${e.event_id}-${e.action}-${i}`}>
              {i === divider && (
                <li role="separator" className="flex items-center gap-2 px-3 py-1 text-xs font-medium text-primary" data-testid="board-activity-since">
                  <span className="h-px flex-1 bg-primary/40" />
                  {t("since")}
                  <span className="h-px flex-1 bg-primary/40" />
                </li>
              )}
              <ActivityRow
                e={e}
                title={e.title || titles.get(e.card) || null}
                text={textOf(e)}
                canOpen={!!e.task_id && canOpen(e.task_id)}
                onOpen={() => e.task_id && onOpenTask(e.task_id)}
              />
            </Fragment>
          ))}
        </ul>
        <div ref={end} className="flex justify-center p-3">
          {hasNextPage ? (
            <Button variant="ghost" size="sm" disabled={isFetchingNextPage} onClick={() => void fetchNextPage()} data-testid="board-activity-more">
              {isFetchingNextPage && <Loader2 className="size-4 animate-spin" />}
              {t("more")}
            </Button>
          ) : (
            q.isSuccess && entries.length > 0 && <span className="text-xs text-muted-foreground">{t("start")}</span>
          )}
        </div>
      </div>
    </div>
  );
}

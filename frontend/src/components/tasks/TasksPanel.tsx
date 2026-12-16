"use client";

import { useCallback, useEffect, useMemo, useRef, useState, type FormEvent, type ReactNode } from "react";
import { AddFab } from "@/components/shared/AddFab";
import { InlineAdd } from "./InlineAdd";
import { useViewActions } from "@/lib/crossView";
import { isEmptyQuery, matchesTaskQuery, needsMarks, parseTaskQuery } from "@/lib/taskQuery";
import { CheckSquare, ChevronDown, ChevronLeft, ChevronRight, Columns3, Flag, History, List, ListTodo, Loader2, Mail, Pencil, Plus, Search, Settings, SquareKanban, Tags, Trash2, Users, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useDebouncedValue } from "@/hooks/useDebouncedValue";
import { useIsMobile } from "@/hooks/useIsMobile";
import { useWindowPlace } from "@/hooks/useDocumentTitle";
import {
  defaultTaskList,
  rememberTaskList,
  useBoard,
  useCreateTask,
  useCreateTaskList,
  useDeleteTaskList,
  useSetListView,
  useTaskLists,
  useTasks,
  useUpdateTask,
  useUpdateTaskList,
} from "@/hooks/useTasks";
import { useBoardVisit } from "@/hooks/useBoardSeen";
import { useUiStore } from "@/stores/useUiStore";
import { getEventColorClasses } from "@/components/calendar/calendarUtils";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import type { Task, TaskList } from "@/types/task";
import { AccountIcon, KeptBadge, ReadOnlyMark, SEARCH_LIMIT } from "./ListSource";
import { BoardView } from "./BoardView";
import { BoardColumnsDialog } from "./BoardColumnsDialog";
import { BoardMarksDialog } from "./BoardMarksDialog";
import { PointMenu, type PointMenuItem } from "@/components/shared/PointMenu";
import { BlockedMark, useBlockedGuard } from "./CardLinks";
import { BoardInvites, BoardSharingDialog, NewBoardDialog, SharedMark, ShareListButton, ShareProgress, useBoardAccounts } from "./SharedBoard";
import { NewTaskDetail, TaskDetail } from "./TaskDetail";
import { BoardActivity } from "./BoardActivity";
import { checklist } from "./boardUtils";
import { dueTime, isOverdue, priorityLevel, taskRows } from "./taskUtils";
import { TabDrawer } from "@/components/shared/TabDrawer";
import { ResizeHandle } from "@/components/shared/ResizeHandle";

/** Rave's own lists first, then each account's lists under its name. */
export function groupLists(lists: TaskList[]): { account: string | null; lists: TaskList[] }[] {
  const own = lists.filter((l) => l.kind === "local");
  const groups = new Map<string, TaskList[]>();
  for (const l of lists.filter((l) => l.kind !== "local")) {
    const key = l.account ?? "";
    groups.set(key, [...(groups.get(key) ?? []), l]);
  }
  return [{ account: null, lists: own }, ...[...groups.entries()].map(([account, lists]) => ({ account, lists }))].filter(
    (g) => g.lists.length > 0,
  );
}

function DueChip({ task }: { task: Task }) {
  const t = useTranslations("tasks");
  if (!task.due) return null;
  const day = new Date(`${task.due.slice(0, 10)}T00:00:00`);
  const time = dueTime(task);
  const label = `${day.toLocaleDateString(undefined, { day: "numeric", month: "short" })}${time ? ` ${time}` : ""}`;
  const overdue = isOverdue(task);
  return (
    <span
      className={cn("shrink-0 rounded px-1.5 py-0.5 text-[11px]", overdue ? "bg-destructive/10 text-destructive" : "bg-muted text-muted-foreground")}
      title={overdue ? t("overdue") : t("due")}
      data-testid="task-due"
    >
      {label}
    </span>
  );
}

function PriorityMark({ priority }: { priority: number }) {
  const t = useTranslations("tasks.priorities");
  const level = priorityLevel(priority);
  if (!level) return null;
  const color = level === "high" ? "text-red-600 dark:text-red-400" : level === "medium" ? "text-amber-600 dark:text-amber-400" : "text-sky-600 dark:text-sky-400";
  return <Flag className={cn("size-3.5 shrink-0", color)} aria-label={t(level)} />;
}

/** A task in a list; a search hit also names its list (`list`). */
function TaskRow({ task, depth, active, onOpen, list }: { task: Task; depth: 0 | 1; active: boolean; onOpen: () => void; list?: TaskList }) {
  const t = useTranslations("tasks");
  const tb = useTranslations("tasks.board");
  const update = useUpdateTask();
  const blockedGuard = useBlockedGuard();
  const items = checklist(task.notes);
  return (
    <li
      className={cn("flex items-center gap-2 px-3 py-2 text-sm hover:bg-accent/50", active && "bg-accent", depth === 1 && "pl-9")}
      data-testid="task-row"
    >
      <input
        type="checkbox"
        checked={task.completed}
        disabled={!task.can_write}
        aria-label={task.completed ? t("markOpen", { title: task.title }) : t("markDone", { title: task.title })}
        onChange={async (e) => {
          const done = e.target.checked;
          if (done && !(await blockedGuard(task))) return;
          update.mutate({ id: task.id, patch: { completed: done } });
        }}
      />
      <button type="button" onClick={onOpen} className="flex min-w-0 flex-1 items-center gap-2 text-left">
        <span className="flex min-w-0 flex-1 flex-col">
          <span className={cn("truncate", task.completed && "text-muted-foreground line-through")}>{task.title || t("untitled")}</span>
          {list && (
            <span className="flex min-w-0 items-center gap-1 text-xs text-muted-foreground" data-testid="task-hit-list">
              <span className={cn("size-2 shrink-0 rounded-full", getEventColorClasses(list.color).dot)} aria-hidden />
              <span className="truncate">{list.name}</span>
            </span>
          )}
        </span>
        {items && (
          <span
            className="inline-flex shrink-0 items-center gap-0.5 text-[11px] text-muted-foreground"
            title={tb("checklist", { done: items.done, total: items.total })}
            data-testid="task-checklist"
          >
            <CheckSquare className="size-3" aria-hidden />
            {items.done}/{items.total}
          </span>
        )}
        {task.mail && <Mail className="size-3.5 shrink-0 text-muted-foreground" aria-label={t("fromEmail")} />}
        {!task.completed && <BlockedMark card={task} />}
        <PriorityMark priority={task.priority} />
        <DueChip task={task} />
      </button>
    </li>
  );
}

/**
 * A search field (over all lists, or the open list or board): an × and Escape clear it; `trailing` beside it (a phone's board filters).
 * `inline`: no bar of its own, a field of a sensible width in a row of other things (a wide screen's board filters).
 */
function TaskSearch({
  value,
  onChange,
  label,
  hint,
  testId,
  trailing,
  inline = false,
}: {
  value: string;
  onChange: (v: string) => void;
  label?: string;
  hint?: string;
  testId?: string;
  trailing?: ReactNode;
  inline?: boolean;
}) {
  const t = useTranslations("tasks");
  const ts = useTranslations("search");
  const ref = useRef<HTMLInputElement>(null);
  const name = label ?? t("search");
  return (
    <div className={cn(inline ? "min-w-56 max-w-md flex-1" : "border-b border-border p-2", trailing && "flex items-center gap-1.5")} data-testid={testId}>
      {/* The icons centre on the field itself (the row around it can be taller on a phone). */}
      <div className={cn("relative", trailing && "min-w-0 flex-1")}>
      <Search className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
      <input
        ref={ref}
        type="text"
        placeholder={name}
        aria-label={name}
        title={hint}
        value={value}
        maxLength={200}
        onChange={(e) => onChange(e.target.value)}
        onKeyDown={(e) => {
          // Escape clears the search; handled here so the app's Escape shortcut does not run too.
          if (e.key === "Escape" && value) {
            e.preventDefault();
            e.stopPropagation();
            onChange("");
          }
        }}
        className="h-8 w-full rounded-md border border-input bg-transparent pl-8 pr-8 text-sm outline-none placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50 dark:bg-input/30"
      />
      {value && (
        <button
          type="button"
          onClick={() => {
            onChange("");
            ref.current?.focus();
          }}
          aria-label={ts("clear")}
          title={ts("clear")}
          className="touch-expand absolute right-2.5 top-1/2 flex size-4 -translate-y-1/2 items-center justify-center rounded-sm text-muted-foreground hover:text-foreground"
        >
          <X className="size-3.5" />
        </button>
      )}
      </div>
      {trailing}
    </div>
  );
}

/** What a search finds in all lists: open tasks first, then done ones, each with its list. */
function SearchResults({
  query,
  lists,
  activeId,
  onOpen,
}: {
  query: string;
  lists: TaskList[];
  activeId: string | null;
  onOpen: (task: Task) => void;
}) {
  const t = useTranslations("tasks");
  const { data, isLoading } = useTasks({ status: "all", q: query });
  const hits = useMemo(() => data?.tasks ?? [], [data]);
  const byId = useMemo(() => new Map(lists.map((l) => [l.id, l])), [lists]);
  const open = hits.filter((x) => !x.completed);
  const done = hits.filter((x) => x.completed);
  if (isLoading) {
    return (
      <div className="flex justify-center p-6">
        <Loader2 className="size-5 animate-spin text-muted-foreground" />
      </div>
    );
  }
  if (hits.length === 0) return <p className="p-6 text-center text-sm text-muted-foreground">{t("searchEmpty")}</p>;
  const rows = (xs: Task[]) =>
    xs.map((x) => <TaskRow key={x.id} task={x} depth={0} active={x.id === activeId} list={byId.get(x.list_id)} onOpen={() => onOpen(x)} />);
  return (
    <div data-testid="task-search-results">
      <p className="px-3 py-2 text-xs text-muted-foreground" aria-live="polite">
        {hits.length >= SEARCH_LIMIT ? t("searchLimit", { count: SEARCH_LIMIT }) : t("searchCount", { count: hits.length })}
      </p>
      {open.length > 0 && <ul className="divide-y divide-border border-t border-border">{rows(open)}</ul>}
      {done.length > 0 && (
        <>
          <div className="border-t border-border px-3 py-2 text-xs font-medium text-muted-foreground">{t("completed")}</div>
          <ul className="divide-y divide-border border-t border-border" data-testid="task-search-done">
            {rows(done)}
          </ul>
        </>
      )}
    </div>
  );
}

function ListsNav({
  lists,
  selected,
  onSelect,
  search,
  onSearch,
  results,
}: {
  lists: TaskList[];
  selected: number | null;
  onSelect: (id: number) => void;
  search: string;
  onSearch: (v: string) => void;
  /** Shown in place of the lists (a phone's search results). */
  results?: ReactNode;
}) {
  const t = useTranslations("tasks");
  const tn = useTranslations("nav");
  const ts = useTranslations("tasks.shared");
  const create = useCreateTaskList();
  const [adding, setAdding] = useState(false);
  const [sharing, setSharing] = useState(false);
  const canShare = useBoardAccounts().length > 0;
  const [name, setName] = useState("");
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (!name.trim()) return;
    create.mutate(
      { name: name.trim() },
      {
        onSuccess: (l) => {
          setName("");
          setAdding(false);
          onSelect(l.id);
        },
      },
    );
  };
  return (
    <nav aria-label={t("lists")} className="flex h-full min-h-0 flex-col" data-testid="task-lists-nav">
      <div className="flex items-center justify-between border-b border-border px-4 py-3">
        <div className="flex min-w-0 items-center gap-1">
          <TabDrawer title={tn("tasks")} className="-my-2 -ml-3" />
          <h2 className="text-sm font-semibold">{t("lists")}</h2>
        </div>
        <div className="flex items-center">
          {canShare && (
            <Button variant="ghost" size="icon" aria-label={ts("newBoard")} title={ts("newBoard")} onClick={() => setSharing(true)}>
              <Users className="size-4" />
            </Button>
          )}
          <Button variant="ghost" size="icon" aria-label={t("newList")} onClick={() => setAdding((a) => !a)}>
            <Plus className="size-4" />
          </Button>
        </div>
      </div>
      {sharing && (
        <NewBoardDialog
          from={lists.find((l) => l.id === selected)}
          onClose={() => setSharing(false)}
          onCreated={(id) => {
            setSharing(false);
            onSelect(id);
          }}
        />
      )}
      {canShare && <BoardInvites onJoined={onSelect} />}
      {adding && (
        <form onSubmit={submit} className="flex gap-2 border-b border-border p-2">
          <Input autoFocus aria-label={t("listName")} placeholder={t("listName")} value={name} maxLength={200} onChange={(e) => setName(e.target.value)} />
          <Button type="submit" size="sm" disabled={!name.trim() || create.isPending}>
            {t("add")}
          </Button>
        </form>
      )}
      <TaskSearch value={search} onChange={onSearch} />
      {results ? (
        <div className="min-h-0 flex-1 overflow-y-auto">{results}</div>
      ) : (
        <div className="min-h-0 flex-1 overflow-y-auto py-1">
          {groupLists(lists).map((g) => (
            <div key={g.account ?? "rave"} className="py-1">
              <div className="flex items-center gap-1.5 px-4 py-1 text-[11px] font-medium uppercase tracking-wide text-muted-foreground" data-testid="task-list-group">
                {g.account !== null && <AccountIcon kind={g.lists[0].kind} account={g.account} />}
                <span className="min-w-0 truncate">{g.account ?? t("raveLists")}</span>
              </div>
              <ul>
                {g.lists.map((l) => (
                  <li key={l.id}>
                    <button
                      type="button"
                      onClick={() => onSelect(l.id)}
                      aria-current={selected === l.id ? "true" : undefined}
                      className={cn("flex w-full items-center gap-2 px-4 py-1.5 text-left text-sm hover:bg-accent/50", selected === l.id && "bg-accent font-medium")}
                    >
                      <span className={cn("size-2.5 shrink-0 rounded-full", getEventColorClasses(l.color).dot)} aria-hidden />
                      <span className="min-w-0 flex-1 truncate">{l.name}</span>
                      <SharedMark list={l} />
                      {l.detached && <KeptBadge />}
                      {!l.can_write && <ReadOnlyMark />}
                      {(l.shared?.changed ?? 0) > 0 && (
                        <span
                          className="rounded-full bg-primary px-1.5 py-0.5 text-[11px] font-medium text-primary-foreground"
                          title={t("changes.count", { count: l.shared!.changed! })}
                          aria-label={t("changes.count", { count: l.shared!.changed! })}
                          data-testid="list-changed"
                        >
                          {l.shared!.changed}
                        </span>
                      )}
                      {l.open > 0 && <span className="text-xs text-muted-foreground">{l.open}</span>}
                    </button>
                  </li>
                ))}
              </ul>
            </div>
          ))}
        </div>
      )}
    </nav>
  );
}

/**
 * Rename or delete a list of Rave's own (synced lists are managed on the
 * account's card); a shared board: its people and sharing, renamed by its
 * managers, never deleted (leaving it keeps the cards). A board's columns and
 * labels & milestones are edited here too (on a shared board by its managers):
 * all of it in one settings menu beside the list's name.
 */
function ListActions({ list, onDeleted }: { list: TaskList; onDeleted: () => void }) {
  const t = useTranslations("tasks");
  const ts = useTranslations("tasks.shared");
  const tb = useTranslations("tasks.board");
  const tm = useTranslations("tasks.marks");
  const tc = useTranslations("common");
  const update = useUpdateTaskList();
  const remove = useDeleteTaskList();
  const [renaming, setRenaming] = useState(false);
  const [name, setName] = useState(list.name);
  const [confirm, setConfirm] = useState(false);
  const [people, setPeople] = useState(false);
  // The settings menu, open below its button (which takes the focus back when it closes).
  const [menu, setMenu] = useState<{ x: number; y: number; from: HTMLElement } | null>(null);
  const [editing, setEditing] = useState<"columns" | "marks" | null>(null);
  // Stable: the menu's keys are set up once while it is open.
  const closeMenu = useCallback(() => setMenu(null), []);
  const { data: board } = useBoard(list.view === "board" ? list.id : null);
  const shared = list.kind === "matrix" ? list.shared : null;
  // A board's columns, labels and milestones: anyone on a list of their own, a shared board's managers.
  const canEditBoard = list.view === "board" && !!board && (!board.shared || board.shared.can_manage);
  const canRename = list.kind === "local" || !!shared?.can_manage;
  const canDelete = list.kind === "local";
  const dialogs = (
    <>
      {editing === "columns" && board && <BoardColumnsDialog board={board} list={list} onClose={() => setEditing(null)} />}
      {editing === "marks" && board && <BoardMarksDialog board={board} list={list} onClose={() => setEditing(null)} />}
    </>
  );
  if (renaming) {
    return (
      <form
        className="flex gap-1"
        onSubmit={(e) => {
          e.preventDefault();
          if (name.trim()) update.mutate({ id: list.id, name: name.trim() }, { onSuccess: () => setRenaming(false) });
        }}
      >
        <Input autoFocus aria-label={t("listName")} value={name} maxLength={200} onChange={(e) => setName(e.target.value)} className="h-8" />
        <Button type="submit" size="sm" disabled={!name.trim()}>
          {tc("save")}
        </Button>
      </form>
    );
  }
  if (confirm) {
    return (
      <div className="flex items-center gap-1 text-xs">
        <span>{t("confirmDeleteList")}</span>
        <Button variant="destructive" size="sm" onClick={() => remove.mutate(list.id, { onSuccess: onDeleted })}>
          {tc("delete")}
        </Button>
        <Button variant="ghost" size="sm" onClick={() => setConfirm(false)}>
          {tc("cancel")}
        </Button>
      </div>
    );
  }
  const items: PointMenuItem[] = [
    ...(canRename ? [{ key: "rename", label: t("renameList"), icon: <Pencil className="size-4" />, onSelect: () => setRenaming(true), testId: "list-rename" }] : []),
    ...(canEditBoard
      ? [
          { key: "columns", label: tb("editColumns"), icon: <Columns3 className="size-4" />, onSelect: () => setEditing("columns"), testId: "board-edit-columns" },
          { key: "marks", label: tm("edit"), icon: <Tags className="size-4" />, onSelect: () => setEditing("marks"), testId: "board-edit-marks" },
        ]
      : []),
    ...(canDelete ? [{ key: "delete", label: t("deleteList"), icon: <Trash2 className="size-4" />, onSelect: () => setConfirm(true), testId: "list-delete" }] : []),
  ];
  const settingsLabel = list.view === "board" ? t("boardSettings") : t("listSettings");
  return (
    <>
      {shared && (
        <Button variant="ghost" size="sm" aria-label={ts("people")} title={ts("people")} onClick={() => setPeople(true)} data-testid="board-people">
          <Users className="size-4" />
          {shared.members}
        </Button>
      )}
      {items.length > 0 && (
        <Button
          variant="ghost"
          size="icon"
          aria-label={settingsLabel}
          title={settingsLabel}
          aria-haspopup="menu"
          aria-expanded={!!menu}
          // Not the menu's click-outside: a second click closes it rather than opening it again.
          onMouseDown={(e) => menu && e.stopPropagation()}
          onClick={(e) => {
            const r = e.currentTarget.getBoundingClientRect();
            setMenu(menu ? null : { x: r.right - 220, y: r.bottom + 4, from: e.currentTarget });
          }}
          data-testid="list-settings"
        >
          <Settings className="size-4" />
        </Button>
      )}
      {menu && <PointMenu at={menu} items={items} label={settingsLabel} onClose={closeMenu} returnFocus={menu.from} testId="list-settings-menu" />}
      {people && shared && <BoardSharingDialog list={list} onClose={() => setPeople(false)} onLeft={onDeleted} />}
      {dialogs}
    </>
  );
}

/** List or board: what the open list is shown as (kept per list). */
function ViewToggle({ list }: { list: TaskList }) {
  const tb = useTranslations("tasks.board");
  const setView = useSetListView();
  const item = (view: TaskList["view"], label: string, icon: ReactNode) => (
    <Button
      variant="ghost"
      size="icon"
      aria-pressed={list.view === view}
      aria-label={label}
      title={label}
      className={cn("size-8 rounded-none first:rounded-l-md last:rounded-r-md", list.view === view && "bg-accent text-accent-foreground")}
      onClick={() => list.view !== view && setView.mutate({ id: list.id, view })}
    >
      {icon}
    </Button>
  );
  return (
    <div role="group" aria-label={tb("viewAs")} className="flex shrink-0 rounded-md border border-border" data-testid="task-view-toggle">
      {item("list", tb("list"), <List className="size-4" />)}
      {item("board", tb("board"), <SquareKanban className="size-4" />)}
    </div>
  );
}

/**
 * The Tasks view: lists (Rave's own, then each account's), the open list's
 * tasks (open first by due date, subtasks under their parent, a folded
 * Completed section) with a search of its own and an Add task row, and the open task's details.
 * A list can be shown as a board instead (BoardView). On a phone one of the
 * three at a time: lists → tasks → task.
 */
/** A pane's width: at least `min`, at most a share of the window. */
function clampPane(w: number, min: number, share: number): number {
  const max = typeof window === "undefined" ? 800 : window.innerWidth * share;
  return Math.round(Math.max(min, Math.min(w, Math.max(min, max))));
}

export function TasksPanel() {
  const t = useTranslations("tasks");
  const isMobile = useIsMobile();
  // The lists column and the open task can be dragged wider or narrower, like mail's panes.
  const listsWidth = clampPane(useUiStore((s) => s.taskListsWidth), 180, 0.35);
  const detailWidth = clampPane(useUiStore((s) => s.taskDetailWidth), 300, 0.5);
  const setListsWidth = useUiStore((s) => s.setTaskListsWidth);
  const setDetailWidth = useUiStore((s) => s.setTaskDetailWidth);
  const getListsWidth = useCallback(() => listsWidth, [listsWidth]);
  const resizeLists = useCallback((w: number) => setListsWidth(clampPane(w, 180, 0.35)), [setListsWidth]);
  const getDetailWidth = useCallback(() => detailWidth, [detailWidth]);
  const resizeDetail = useCallback((w: number) => setDetailWidth(clampPane(w, 300, 0.5)), [setDetailWidth]);
  const listParam = useUiStore((s) => s.taskListId);
  const taskId = useUiStore((s) => s.taskId);
  const setSelection = useUiStore((s) => s.setTaskSelection);
  const { data: listsData, isLoading: listsLoading } = useTaskLists();
  const lists = useMemo(() => listsData?.lists ?? [], [listsData]);
  // The list open last (kept across reloads); one that is gone falls back as
  // if none were chosen: wide screens open the first list, phones show the lists.
  const known = listParam !== null && (!listsData || lists.some((l) => l.id === listParam));
  const listId = known ? listParam : isMobile ? null : (lists[0]?.id ?? null);
  const list = lists.find((l) => l.id === listId);
  // The window title names the open board or list.
  useWindowPlace("tasks", list?.name);
  const { data: tasksData, isLoading: tasksLoading } = useTasks({ list_id: listId ?? 0, status: "all" }, listId !== null);
  const tasks = useMemo(() => tasksData?.tasks ?? [], [tasksData]);
  const [showDone, setShowDone] = useState(false);
  // The open list's own search and its inline add row: both start afresh in another list.
  const [scoped, setScoped] = useState<{ list: number | null; q: string; adding: boolean }>({ list: null, q: "", adding: false });
  const listSearch = scoped.list === listId ? scoped.q : "";
  const adding = scoped.list === listId && scoped.adding;
  const setListSearch = (q: string) => setScoped((s) => ({ list: listId, q, adding: s.list === listId && s.adding }));
  const setAdding = (a: boolean) => setScoped((s) => ({ list: listId, q: s.list === listId ? s.q : "", adding: a }));
  const listQuery = useMemo(() => parseTaskQuery(listSearch), [listSearch]);
  const filtering = !isEmptyQuery(listQuery);
  // label: and milestone: name the board's labels and milestones (a board loads its own).
  const { data: marks } = useBoard(filtering && needsMarks(listQuery) && list?.view !== "board" ? listId : null);
  // The list's search: a matching subtask whose parent does not match is shown on its own.
  const shown = useMemo(() => (filtering ? tasks.filter((x) => matchesTaskQuery(x, listQuery, marks)) : tasks), [tasks, filtering, listQuery, marks]);
  const open = useMemo(() => taskRows(shown.filter((t) => !t.completed)), [shown]);
  const done = useMemo(() => taskRows(shown.filter((t) => t.completed)), [shown]);
  // A new task being written in the panel (New task, ＋), in the list open then.
  const [draft, setDraft] = useState<{ listId: number; title: string; column: string | null } | null>(null);
  // A search over all lists replaces the open list's tasks (on a phone: the lists).
  // "Show all in Tasks" from global search starts this search with its query.
  const seed = useUiStore((s) => s.searchSeed);
  const [search, setSearch] = useState(() => (seed?.view === "tasks" ? seed.query : ""));
  const [seenSeed, setSeenSeed] = useState(seed);
  if (seed !== seenSeed) {
    setSeenSeed(seed);
    if (seed?.view === "tasks") setSearch(seed.query);
  }
  useEffect(() => {
    if (seed?.view === "tasks") useUiStore.getState().setSearchSeed(null);
  }, [seed]);
  const query = useDebouncedValue(search.trim(), 250);
  const searching = search.trim() !== "" && query !== "";
  const create = useCreateTask();
  const task = tasks.find((x) => x.id === taskId);
  // A shared board's activity log (#67), in the task's place while no task is open.
  const [activityFor, setActivityFor] = useState<number | null>(null);
  const activityOpen = activityFor !== null && activityFor === listId && list?.kind === "matrix";
  // The shared board's visit before this one (from any device): the activity log's divider.
  const lastVisit = useBoardVisit(list?.shared ? list.id : null);

  const add = (title: string) => {
    if (listId === null) return;
    rememberTaskList(listId);
    create.mutate({ list_id: listId, title });
  };
  const canAdd = !!list && list.can_write !== false;
  // New task, a phone's ＋ and a board's "＋ Add card" (its column chosen): the new-task form
  // in the panel. A plain list's Add task row is the quick way; a board has none.
  const openNewTask = (column: string | null = null) => {
    if (listId === null) return;
    setAdding(false);
    setDraft({ listId, title: "", column });
    if (taskId) setSelection(listId, null);
  };

  // New task from the command palette, from any view (lib/crossView): in the
  // list open if it takes new tasks, else in the list new tasks go to.
  useViewActions(
    listsLoading
      ? {}
      : {
          "tasks.new": () => {
            const target = canAdd ? listId : (defaultTaskList(lists)?.id ?? null);
            if (target === null) return;
            setAdding(false);
            if (target !== listId || taskId) setSelection(target, null);
            setDraft({ listId: target, title: "", column: null });
          },
        },
  );

  const showLists = !isMobile || listId === null;
  // Wide screens show a search's hits in place of the list; a phone shows them under the search, in place of the lists.
  const showResults = searching && !isMobile;
  // Opening a task leaves the new one unwritten.
  if (task && draft) setDraft(null);
  const drafting = draft !== null && draft.listId === listId && !!list && !task;
  const showTasks = !showResults && listId !== null && (!isMobile || (!task && !drafting && !activityOpen));
  const results = searching ? (
    <SearchResults query={query} lists={lists} activeId={taskId} onOpen={(x) => setSelection(x.list_id, x.id)} />
  ) : null;
  const showDetail = !!task || drafting || activityOpen;

  return (
    <div className="flex h-full min-w-0 flex-1" data-testid="tasks-panel">
      {showLists && (
        <div className={cn("flex min-h-0 flex-col border-r border-border", isMobile ? "w-full" : "shrink-0")} style={isMobile ? undefined : { width: listsWidth }}>
          {listsLoading ? (
            <div className="flex flex-1 items-center justify-center">
              <Loader2 className="size-5 animate-spin text-muted-foreground" />
            </div>
          ) : (
            <ListsNav
              lists={lists}
              selected={listId}
              onSelect={(id) => setSelection(id, null)}
              search={search}
              onSearch={setSearch}
              results={isMobile ? (results ?? undefined) : undefined}
            />
          )}
        </div>
      )}
      {showLists && !isMobile && <ResizeHandle getSize={getListsWidth} setSize={resizeLists} />}
      {showResults && (
        <section className="flex min-h-0 min-w-0 flex-1 flex-col" aria-label={t("searchHeading")} data-testid="task-search-view">
          <div className="flex items-center gap-2 border-b border-border px-4 py-3">
            <Search className="size-4 shrink-0 text-muted-foreground" aria-hidden />
            <h1 className="min-w-0 flex-1 truncate text-sm font-semibold">{t("searchHeading")}</h1>
          </div>
          <div className="min-h-0 flex-1 overflow-y-auto">{results}</div>
        </section>
      )}
      {showTasks && (
        <section className="flex min-h-0 min-w-0 flex-1 flex-col" aria-label={list?.name ?? t("heading")} data-testid="task-list-view">
          <div className="flex items-center gap-2 border-b border-border px-4 py-3">
            {isMobile && (
              <Button variant="ghost" size="icon" aria-label={t("lists")} onClick={() => setSelection(null, null)}>
                <ChevronLeft className="size-5" />
              </Button>
            )}
            <ListTodo className="size-4 shrink-0 text-muted-foreground" aria-hidden />
            <h1 className="min-w-0 flex-1 truncate text-sm font-semibold">{list?.name ?? ""}</h1>
            {list?.account && <span className="hidden truncate text-xs text-muted-foreground sm:inline">{list.account}</span>}
            {list && <ShareProgress list={list} />}
            {list && <ViewToggle list={list} />}
            {list?.kind === "matrix" && (
              <Button
                variant="ghost"
                size="sm"
                aria-pressed={activityOpen}
                title={t("activity.heading")}
                onClick={() => {
                  setActivityFor(activityOpen ? null : list.id);
                  if (!activityOpen && taskId) setSelection(list.id, null);
                }}
                data-testid="board-activity-button"
              >
                <History className="size-4" />
                <span className="hidden sm:inline">{t("activity.button")}</span>
              </Button>
            )}
            {list && <ShareListButton list={list} onShared={(id) => setSelection(id, null)} />}
            {list && <ListActions key={list.id} list={list} onDeleted={() => setSelection(null, null)} />}
            {/* Phones: the round ＋ at the bottom instead. */}
            {canAdd && !isMobile && (
              <Button size="sm" onClick={() => openNewTask()} data-testid="task-new-button">
                <Plus className="size-4" />
                {t("newTaskButton")}
              </Button>
            )}
          </div>
          {/* A board draws its search itself, with its filters. */}
          {list && list.view !== "board" && (
            <TaskSearch
              value={listSearch}
              onChange={setListSearch}
              label={t("searchList")}
              hint={t("searchHint")}
              testId="task-list-search"
            />
          )}
          {list?.can_write === false && <p className="border-b border-border px-4 py-2 text-xs text-muted-foreground">{t("readOnlyList")}</p>}
          {list?.view === "board" ? (
            <BoardView
              key={list.id}
              list={list}
              activeId={taskId}
              isMobile={isMobile}
              onOpen={(id) => setSelection(list.id, id)}
              query={listSearch}
              onAdd={(column) => openNewTask(column)}
              // A phone: the board puts its Filters button beside the search.
              searchBar={(trailing) => (
                <TaskSearch
                  value={listSearch}
                  onChange={setListSearch}
                  label={t("searchBoard")}
                  hint={t("searchHint")}
                  testId="task-list-search"
                  trailing={trailing}
                  inline={!isMobile}
                />
              )}
            />
          ) : (
            <div className="min-h-0 flex-1 overflow-y-auto">
              {tasksLoading ? (
                <div className="flex justify-center p-6">
                  <Loader2 className="size-5 animate-spin text-muted-foreground" />
                </div>
              ) : (
                <>
                  {open.length === 0 && !adding && (
                    <p className="p-6 text-center text-sm text-muted-foreground">{filtering ? t("searchNoMatch") : t("empty")}</p>
                  )}
                  <ul className="divide-y divide-border" data-testid="open-tasks">
                    {open.map(({ task: x, depth }) => (
                      <TaskRow key={x.id} task={x} depth={depth} active={x.id === taskId} onOpen={() => setSelection(listId, x.id)} />
                    ))}
                  </ul>
                  {canAdd && (
                    <InlineAdd
                      as="div"
                      className="border-t border-border"
                      label={t("addTask")}
                      placeholder={t("newTaskTitle")}
                      open={adding}
                      onOpenChange={setAdding}
                      onAdd={add}
                      pending={create.isPending}
                      testId="task-add"
                    />
                  )}
                  {done.length > 0 && (
                    <div className="border-t border-border">
                      <button
                        type="button"
                        onClick={() => setShowDone((s) => !s)}
                        aria-expanded={showDone || filtering}
                        className="flex w-full items-center gap-1 px-3 py-2 text-left text-xs font-medium text-muted-foreground hover:text-foreground"
                      >
                        {showDone || filtering ? <ChevronDown className="size-3.5" /> : <ChevronRight className="size-3.5" />}
                        {t("completedCount", { count: done.length })}
                      </button>
                      {(showDone || filtering) && (
                        <ul className="divide-y divide-border" data-testid="completed-tasks">
                          {done.map(({ task: x, depth }) => (
                            <TaskRow key={x.id} task={x} depth={depth} active={x.id === taskId} onOpen={() => setSelection(listId, x.id)} />
                          ))}
                        </ul>
                      )}
                    </div>
                  )}
                </>
              )}
            </div>
          )}
        </section>
      )}
      {canAdd && showTasks && (
        <AddFab label={t("newTaskButton")} onClick={() => openNewTask()} covered={showDetail || adding} testId="tasks-fab" />
      )}
      {showDetail && (
        <>
        {!isMobile && <ResizeHandle reverse getSize={getDetailWidth} setSize={resizeDetail} />}
        <aside className={cn("min-h-0 border-l border-border bg-background", isMobile ? "w-full" : "shrink-0")} style={isMobile ? undefined : { width: detailWidth }}>
          {task ? (
            <TaskDetail
              // Changes come in place (each is saved at once): only another task starts afresh.
              key={task.id}
              task={task}
              list={list}
              lists={lists}
              siblings={tasks}
              isMobile={isMobile}
              onClose={() => setSelection(listId, null)}
              onOpenTask={(id) => setSelection(listId, id)}
              onMoved={(to, id) => setSelection(to, id)}
            />
          ) : list && draft && drafting ? (
              <NewTaskDetail
                key={`new-${draft.listId}-${draft.column ?? ""}`}
                list={list}
                title={draft.title}
                column={draft.column}
                isMobile={isMobile}
                onClose={() => setDraft(null)}
                onCreated={(created) => {
                  setDraft(null);
                  setSelection(created.list_id, created.id);
                }}
              />
          ) : (
            activityOpen &&
            list && (
              <BoardActivity
                key={list.id}
                list={list}
                isMobile={isMobile}
                canOpen={(id) => tasks.some((x) => x.id === id)}
                onOpenTask={(id) => setSelection(list.id, id)}
                onClose={() => setActivityFor(null)}
                lastSeen={lastVisit}
              />
            )
          )}
        </aside>
        </>
      )}
    </div>
  );
}

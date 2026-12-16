"use client";

import { Fragment, useEffect, useLayoutEffect, useMemo, useRef, useState, type DragEvent, type KeyboardEvent, type ReactNode } from "react";
import { Archive, ArrowRight, CheckCheck, CheckSquare, Columns3, Ellipsis, Flag, ListFilter, Loader2, Mail, MessageSquare, PackageCheck, Plus, Sparkles, Tags, UserCheck, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Sheet, SheetClose, SheetTitle } from "@/components/ui/Sheet";
import { useLongPress } from "@/hooks/useLongPress";
import { useArchiveCard, useBoard, useMoveCard } from "@/hooks/useTasks";
import { useSeeBoard } from "@/hooks/useBoardSeen";
import { isEmptyQuery, matchesTaskQuery, parseTaskQuery } from "@/lib/taskQuery";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { useUiStore } from "@/stores/useUiStore";
import type { Board, BoardCard, BoardColumn, Task, TaskList } from "@/types/task";
import { AssigneeFaces, useAssignable, type Assignable } from "./Assignees";
import { BoardColumnsDialog } from "./BoardColumnsDialog";
import { BoardMarksDialog, ReleaseDialog } from "./BoardMarksDialog";
import { CardChangeMark, useChangeReasons } from "./CardChange";
import { ArchivedByMilestone, CardMarks, CardRefText, MarksFilterBar } from "./CardMarks";
import { useBlockedGuard } from "./CardLinks";
import { matchesFilter, NO_FILTER, type MarksFilter } from "./marks";
import { PendingMark } from "./SharedBoard";
import { cardsByColumn, checklist, neighbourColumn, notesExcerptParts, ROLE_KEYS, spotAt, swipeColumn } from "./boardUtils";
import { dueTime, isOverdue, priorityLevel } from "./taskUtils";

/** Cards a column shows before "Show more" (a Done column can hold years of tasks). */
const PAGE = 100;

/** A column's name: its own, or its role's in the language shown. */
/** A filter that is on: tinted in the accent colour, so it is plain at a glance that cards are left out. */
const FILTER_ON = "bg-primary/15 text-primary ring-1 ring-primary/40 hover:bg-primary/20 hover:text-primary";

export function useColumnName(): (c: BoardColumn) => string {
  const t = useTranslations("tasks.board.roles");
  return (c) => c.name || (c.role ? t(ROLE_KEYS[c.role]) : c.id);
}

function CardDue({ card }: { card: BoardCard }) {
  const t = useTranslations("tasks");
  if (!card.due) return null;
  const day = new Date(`${card.due.slice(0, 10)}T00:00:00`);
  const time = dueTime(card);
  const overdue = isOverdue(card);
  return (
    <span
      className={cn("rounded px-1.5 py-0.5 text-[11px]", overdue ? "bg-destructive/10 text-destructive" : "bg-muted text-muted-foreground")}
      title={overdue ? t("overdue") : t("due")}
      data-testid="card-due"
    >
      {day.toLocaleDateString(undefined, { day: "numeric", month: "short" })}
      {time ? ` ${time}` : ""}
    </span>
  );
}

/**
 * A card's actions on a phone (its ⋯ button or a long press): move it to
 * another column or archive it, as a sheet from the bottom.
 */
function CardActionsSheet({
  card,
  columns,
  onClose,
  onMoveTo,
  onArchive,
}: {
  card: BoardCard;
  columns: BoardColumn[];
  onClose: () => void;
  onMoveTo: (column: string) => void;
  onArchive: () => void;
}) {
  const t = useTranslations("tasks");
  const tb = useTranslations("tasks.board");
  const columnName = useColumnName();
  const title = card.title || t("untitled");
  const item = "flex w-full items-center gap-3 rounded-md px-3 py-2.5 text-left text-sm hover:bg-accent focus-visible:bg-accent focus-visible:outline-none";
  const pick = (f: () => void) => () => {
    onClose();
    f();
  };
  return (
    <Sheet
      onClose={onClose}
      testId="card-actions"
      header={
        <div className="px-4 pb-1">
          <SheetTitle className="truncate text-sm font-semibold">{title}</SheetTitle>
        </div>
      }
    >
      <div className="flex flex-col px-2 pb-2">
        <p className="px-3 pb-1 pt-2 text-xs font-semibold uppercase tracking-wide text-muted-foreground" id={`card-move-${card.id}`}>
          {tb("moveToHeading")}
        </p>
        <ul aria-labelledby={`card-move-${card.id}`} className="flex flex-col">
          {columns
            .filter((c) => c.id !== card.column)
            .map((c) => (
              <li key={c.id}>
                <button type="button" className={item} onClick={pick(() => onMoveTo(c.id))}>
                  <ArrowRight className="size-4 text-muted-foreground" aria-hidden />
                  {columnName(c)}
                </button>
              </li>
            ))}
        </ul>
        <div className="my-1 border-t border-border" />
        <button type="button" className={item} onClick={pick(onArchive)}>
          <Archive className="size-4 text-muted-foreground" aria-hidden />
          {tb("archive")}
        </button>
      </div>
    </Sheet>
  );
}

/** Drop position while a card is dragged over a column. */
interface Drop {
  column: string;
  index: number;
}

function CardView({
  card,
  index,
  columns,
  canMove,
  active,
  focus,
  onOpen,
  onKey,
  onMoveTo,
  onArchive,
  onDragStart,
  onDragEnd,
  onDragOverCard,
  dragging,
  showMenu,
  assignable,
  board,
  refs,
  columnLabel,
}: {
  card: BoardCard;
  index: number;
  columns: BoardColumn[];
  canMove: boolean;
  active: boolean;
  focus: boolean;
  onOpen: () => void;
  onKey: (e: KeyboardEvent) => void;
  onMoveTo: (column: string) => void;
  onArchive: () => void;
  onDragStart: () => void;
  onDragEnd: () => void;
  onDragOverCard: (index: number) => void;
  dragging: boolean;
  /** A phone: a compact card, moved and archived from its ⋯ menu (or a long press), not the hover button. */
  showMenu: boolean;
  assignable: Assignable;
  board: Board;
  /** Card references (#12) in its notes: the card of a number, and opening it. */
  refs: CardRefs;
  /** The card's column, named on it (a phone's search results, all columns in one list). */
  columnLabel?: string;
}) {
  const t = useTranslations("tasks");
  const tp = useTranslations("tasks.priorities");
  const tb = useTranslations("tasks.board");
  const columnName = useColumnName();
  const ref = useRef<HTMLDivElement>(null);
  const list = checklist(card.notes);
  const comments = card.comment_count ?? 0;
  const level = priorityLevel(card.priority);
  const excerpt = notesExcerptParts(card.notes);
  const reasons = useChangeReasons(columns, columnName);
  const [actions, setActions] = useState(false);
  const menuButton = useRef<HTMLButtonElement>(null);
  const hasMenu = canMove && showMenu;
  // A long press opens the menu (focus then goes back to its ⋯ button), and is not also a tap.
  const longPress = useLongPress(() => {
    menuButton.current?.focus({ preventScroll: true });
    setActions(true);
  });
  useEffect(() => {
    // A card moved by keyboard is a new element in its new column: focus follows it.
    if (focus) ref.current?.focus();
  }, [focus]);
  return (
    <li
      draggable={canMove}
      onDragStart={(e: DragEvent) => {
        e.dataTransfer?.setData("text/plain", card.id);
        if (e.dataTransfer) e.dataTransfer.effectAllowed = "move";
        onDragStart();
      }}
      onDragEnd={onDragEnd}
      onDragOver={(e: DragEvent<HTMLLIElement>) => {
        e.preventDefault();
        e.stopPropagation();
        const r = e.currentTarget.getBoundingClientRect();
        onDragOverCard(e.clientY > r.top + r.height / 2 ? index + 1 : index);
      }}
      className={cn(
        "group relative rounded-md border border-border bg-card text-sm shadow-xs",
        active && "ring-2 ring-ring",
        card.change && "border-l-2 border-l-primary",
        dragging && "opacity-40",
        canMove && "cursor-grab",
      )}
      data-testid="board-card"
      data-card={card.id}
    >
      {/* Not a <button>: Firefox does not start a drag on one. */}
      <div
        ref={ref}
        role="button"
        tabIndex={0}
        {...(hasMenu ? longPress.handlers : {})}
        onContextMenu={hasMenu ? (e) => e.preventDefault() : undefined}
        onClick={() => {
          if (longPress.triggered.current) {
            longPress.resetTriggered();
            return;
          }
          onOpen();
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter" || e.key === " ") {
            e.preventDefault();
            onOpen();
          } else onKey(e);
        }}
        aria-describedby="board-keys"
        className="flex w-full flex-col gap-1.5 rounded-md p-2 text-left outline-none focus-visible:ring-2 focus-visible:ring-ring"
      >
        {columnLabel && (
          <span className="self-start rounded border border-border bg-background px-1.5 py-0.5 text-[11px] font-medium uppercase tracking-wide text-muted-foreground" data-testid="card-column">
            {columnLabel}
          </span>
        )}
        <span className={cn("flex items-start gap-1.5", hasMenu && "pr-7")}>
          <span className={cn("min-w-0 flex-1 break-words", card.completed && "text-muted-foreground line-through")} data-testid="card-title">{card.title || t("untitled")}</span>
          {level && (
            <Flag
              className={cn(
                "mt-0.5 size-3.5 shrink-0",
                level === "high" ? "text-red-600 dark:text-red-400" : level === "medium" ? "text-amber-600 dark:text-amber-400" : "text-sky-600 dark:text-sky-400",
              )}
              aria-label={tp(level)}
            />
          )}
        </span>
        {card.change && <CardChangeMark reasons={reasons(card.change)} change={card.change} assignable={assignable} />}
        <CardMarks card={card} board={board} />
        {excerpt.length > 0 && (
          <span className={cn("break-words text-xs text-muted-foreground", showMenu ? "line-clamp-1" : "line-clamp-2")} data-testid="card-notes">
            {excerpt.map((p, i) =>
              p.href ? (
                // A link opens in a new tab, not the card (and is not a drag handle).
                <a
                  key={i}
                  href={p.href}
                  target="_blank"
                  rel="noopener noreferrer"
                  draggable={false}
                  onClick={(e) => e.stopPropagation()}
                  onPointerDown={(e) => e.stopPropagation()}
                  onKeyDown={(e) => e.stopPropagation()}
                  className="text-primary underline underline-offset-2 hover:opacity-80"
                >
                  {p.text}
                </a>
              ) : (
                <span key={i}>
                  <CardRefText text={p.text} resolve={refs.resolve} onOpen={refs.open} />
                </span>
              ),
            )}
          </span>
        )}
        {(card.due || list || comments > 0 || card.mail || card.pending || card.assignees.length > 0) && (
          <span className="flex flex-wrap items-center gap-1.5 text-muted-foreground">
            <CardDue card={card} />
            {list && (
              <span className="inline-flex items-center gap-0.5 text-[11px]" title={tb("checklist", { done: list.done, total: list.total })} data-testid="card-checklist">
                <CheckSquare className="size-3" aria-hidden />
                {list.done}/{list.total}
              </span>
            )}
            {comments > 0 && (
              <span className="inline-flex items-center gap-0.5 text-[11px]" title={tb("commentCount", { count: comments })} data-testid="card-comments">
                <MessageSquare className="size-3" aria-hidden />
                {comments}
              </span>
            )}
            {card.mail && <Mail className="size-3.5" aria-label={t("fromEmail")} />}
            {card.pending && <PendingMark />}
            <AssigneeFaces ids={card.assignees} assignable={assignable} />
          </span>
        )}
      </div>
      {canMove && !showMenu && (
        // On a wide screen cards move by dragging or [ ] (see the board's keys); archiving is this button.
        <button
          type="button"
          onClick={onArchive}
          aria-label={tb("archiveCard", { title: card.title || t("untitled") })}
          title={tb("archive")}
          className="absolute bottom-1.5 right-1.5 hidden rounded p-1 text-muted-foreground hover:bg-accent hover:text-foreground group-focus-within:block group-hover:block"
        >
          <Archive className="size-3.5" />
        </button>
      )}
      {hasMenu && (
        <button
          ref={menuButton}
          type="button"
          onClick={() => setActions(true)}
          aria-label={tb("cardActions", { title: card.title || t("untitled") })}
          aria-haspopup="dialog"
          aria-expanded={actions}
          className="absolute right-0.5 top-0.5 flex size-8 items-center justify-center rounded text-muted-foreground hover:bg-accent hover:text-foreground focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
          data-testid="card-menu"
        >
          <Ellipsis className="size-4" />
        </button>
      )}
      {actions && <CardActionsSheet card={card} columns={columns} onClose={() => setActions(false)} onMoveTo={onMoveTo} onArchive={onArchive} />}
    </li>
  );
}

function ColumnView({
  column,
  cards,
  board,
  canMove,
  activeId,
  focusId,
  drop,
  dragId,
  showMenu,
  onOpen,
  onKey,
  onMoveTo,
  onArchive,
  setDrag,
  setDrop,
  onDropAt,
  assignable,
  refs,
  onRelease,
  add,
  onShowChanged,
}: {
  column: BoardColumn;
  cards: BoardCard[];
  board: Board;
  canMove: boolean;
  activeId: string | null;
  focusId: string | null;
  drop: Drop | null;
  dragId: string | null;
  showMenu: boolean;
  onOpen: (card: BoardCard) => void;
  onKey: (card: BoardCard, e: KeyboardEvent) => void;
  onMoveTo: (card: BoardCard, column: string) => void;
  onArchive: (card: BoardCard) => void;
  setDrag: (id: string | null) => void;
  setDrop: (d: Drop | null) => void;
  onDropAt: (column: string, index: number) => void;
  assignable: Assignable;
  refs: CardRefs;
  /** Archive done as release… (a Done column, for those who may). */
  onRelease?: () => void;
  /** "＋ Add card" at the bottom (boards one may change): the new-task form, this column chosen. */
  add?: () => void;
  /** The column's changed-cards badge clicked: only changed cards shown (the board's Changed filter). */
  onShowChanged?: () => void;
}) {
  const tb = useTranslations("tasks.board");
  const tm = useTranslations("tasks.marks");
  const tch = useTranslations("tasks.changes");
  const columnName = useColumnName();
  // Where this column was scrolled, and how many cards it showed, kept across
  // the board being replaced by a card on a phone (and any other remount).
  const scrollKey = `${board.list_id}:${column.id}`;
  const [limit, setLimitState] = useState(() => columnLimit.get(scrollKey) ?? PAGE);
  const setLimit = (f: (n: number) => number) =>
    setLimitState((n) => {
      const next = f(n);
      columnLimit.set(scrollKey, next);
      return next;
    });
  const scroller = useRef<HTMLUListElement>(null);
  const restored = useRef(false);
  useLayoutEffect(() => {
    const el = scroller.current;
    const top = columnScroll.get(scrollKey);
    if (restored.current || !el || !top || cards.length === 0) return;
    restored.current = true;
    el.scrollTop = top;
  }, [scrollKey, cards.length]);
  const name = columnName(column);
  const changed = cards.filter((c) => c.change).length;
  const shown = cards.slice(0, Math.max(limit, cards.findIndex((c) => c.id === focusId || c.id === activeId) + 1));
  const line = <li aria-hidden className="h-0.5 rounded bg-primary" data-testid="drop-line" />;
  return (
    <section
      aria-label={tb("columnLabel", { name, count: cards.length })}
      className={cn("flex min-h-0 flex-col rounded-lg bg-muted/40", showMenu ? "w-full flex-1" : "w-72 shrink-0")}
      data-testid="board-column"
      data-column={column.id}
      onDragOver={(e) => {
        if (!dragId) return;
        e.preventDefault();
        setDrop({ column: column.id, index: shown.length });
      }}
      onDrop={(e) => {
        e.preventDefault();
        if (drop?.column === column.id) onDropAt(column.id, drop.index);
        else onDropAt(column.id, shown.length);
      }}
    >
      {/* A phone: the column's chip above already names it and counts its cards. */}
      {!showMenu && (
        <h2 className="flex items-center gap-2 px-3 pb-1 pt-2 text-xs font-semibold uppercase tracking-wide text-muted-foreground">
          <span className="min-w-0 flex-1 truncate">{name}</span>
          {changed > 0 && (
            <button
              type="button"
              onClick={onShowChanged}
              className="rounded-full bg-primary px-1.5 py-0.5 text-[11px] font-medium normal-case text-primary-foreground hover:bg-primary/85 focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-ring"
              title={tch("showChanged", { count: changed })}
              aria-label={tch("showChanged", { count: changed })}
              data-testid="column-changed"
            >
              {changed}
            </button>
          )}
          <span className="rounded bg-background px-1.5 py-0.5 text-[11px] font-medium normal-case" data-testid="column-count">
            {cards.length}
          </span>
        </h2>
      )}
      {onRelease && column.role === "done" && cards.length > 0 && (
        <Button variant="ghost" size="sm" className="mx-2 justify-start text-xs" onClick={onRelease} data-testid="board-release">
          <PackageCheck className="size-4" />
          {tm("release")}
        </Button>
      )}
      <ul
        ref={scroller}
        onScroll={(e) => columnScroll.set(scrollKey, e.currentTarget.scrollTop)}
        className="flex min-h-12 flex-1 flex-col gap-2 overflow-y-auto p-2"
      >
        {shown.map((c, i) => (
          <Fragment key={c.id}>
            {drop?.column === column.id && drop.index === i && line}
            <CardView
              card={c}
              index={i}
              columns={board.columns}
              canMove={canMove}
              active={c.id === activeId}
              focus={c.id === focusId}
              dragging={c.id === dragId}
              showMenu={showMenu}
              assignable={assignable}
              board={board}
              refs={refs}
              onOpen={() => onOpen(c)}
              onKey={(e) => onKey(c, e)}
              onMoveTo={(to) => onMoveTo(c, to)}
              onArchive={() => onArchive(c)}
              onDragStart={() => setDrag(c.id)}
              onDragEnd={() => {
                setDrag(null);
                setDrop(null);
              }}
              onDragOverCard={(index) => dragId && setDrop({ column: column.id, index })}
            />
          </Fragment>
        ))}
        {drop?.column === column.id && drop.index >= shown.length && line}
        {cards.length === 0 && <li className="px-1 py-2 text-center text-xs text-muted-foreground">{tb("empty")}</li>}
        {cards.length > shown.length && (
          <li>
            <Button variant="ghost" size="sm" className="w-full" onClick={() => setLimit((n) => n + PAGE)}>
              {tb("showMore", { count: Math.min(PAGE, cards.length - shown.length) })}
            </Button>
          </li>
        )}
        {add && (
          <li>
            <button
              type="button"
              onClick={add}
              className="flex w-full items-center gap-2 rounded-md px-3 py-2 text-left text-sm text-muted-foreground hover:bg-accent/50 hover:text-foreground"
              data-testid="card-add-row"
            >
              <Plus className="size-4 shrink-0" aria-hidden />
              {tb("addCard")}
            </button>
          </li>
        )}
      </ul>
    </section>
  );
}

/** Card references (#12) on the board: the card of a number, and opening it. */
interface CardRefs {
  resolve: (n: number) => Task | undefined;
  open: (task: Task) => void;
}

/**
 * A task list as a Kanban board: a column per status (and columns of the
 * user's own), cards moved by dragging, by keyboard ([ and ] to the column
 * before or after, Alt+↑/↓ within one) or with the card's Move to… menu.
 * On a phone one column at a time, picked above it.
 */
/** The column last shown on a phone, per board (list id), for this page's life. */
const shownColumns = new Map<number, string>();

/** How far each column's cards were scrolled ("<list id>:<column id>"), for this page's life. */
const columnScroll = new Map<string, number>();
/** How many cards each column showed ("Show more"), likewise. */
const columnLimit = new Map<string, number>();

/** Forgets the columns shown and how far they were scrolled (tests). */
export function forgetShownColumns(): void {
  shownColumns.clear();
  columnScroll.clear();
  columnLimit.clear();
}

export function BoardView({
  list,
  activeId,
  onOpen,
  isMobile,
  query = "",
  onAdd,
  searchBar,
}: {
  list: TaskList;
  activeId: string | null;
  onOpen: (id: string) => void;
  isMobile: boolean;
  /** The board's search (lib/taskQuery): the other cards are left out. */
  query?: string;
  /** "＋ Add card" of a column: the new-task form with that column chosen. */
  onAdd?: (column: string) => void;
  /** A phone: the board's search field, drawn by the board with its Filters button (`trailing`) beside it. */
  searchBar?: (trailing: ReactNode) => ReactNode;
}) {
  const tb = useTranslations("tasks.board");
  const ta = useTranslations("tasks.assign");
  const tm = useTranslations("tasks.marks");
  const tch = useTranslations("tasks.changes");
  const tc = useTranslations("common");
  const columnName = useColumnName();
  const { data: loaded, isLoading } = useBoard(list.id);
  const seeBoard = useSeeBoard(list.id);
  const assignable = useAssignable(list);
  const [mine, setMine] = useState(false);
  const [marks, setMarks] = useState<MarksFilter>(NO_FILTER);
  // "Changed": only the cards others changed since the user last looked (the board it was turned on for).
  const [changedFor, setChangedFor] = useState<number | null>(null);
  const onlyChanged = changedFor === list.id;
  // The Tasks icon opened this board to show its changes: the filter on, once.
  const changedFocus = useUiStore((s) => s.boardChangedFocus);
  if (changedFocus === list.id && !onlyChanged) setChangedFor(list.id);
  useEffect(() => {
    if (changedFocus === list.id) useUiStore.getState().setBoardChangedFocus(null);
  }, [changedFocus, list.id]);
  // "Assigned to me", "Changed" and the label and milestone filters: the other cards are left out (moves place cards among those shown).
  const search = useMemo(() => parseTaskQuery(query), [query]);
  const searching = !isEmptyQuery(search);
  const board = useMemo(() => {
    if (!loaded || (!mine && !onlyChanged && marks === NO_FILTER && !searching)) return loaded;
    return {
      ...loaded,
      cards: loaded.cards.filter(
        (c) =>
          (!mine || c.assigned_to_me) &&
          (!onlyChanged || !!c.change) &&
          matchesFilter(c, marks, loaded.milestones) &&
          (!searching || matchesTaskQuery(c, search, loaded)),
      ),
    };
  }, [loaded, mine, onlyChanged, marks, search, searching]);

  const move = useMoveCard(list.id);
  const archive = useArchiveCard(list.id);
  const blockedGuard = useBlockedGuard();
  const [dragId, setDragId] = useState<string | null>(null);
  const [drop, setDrop] = useState<Drop | null>(null);
  const [focusId, setFocusId] = useState<string | null>(null);
  const [said, setSaid] = useState("");
  // The column shown on a phone, per board: kept while a card is open (which
  // replaces the board), so going back lands on the same column.
  const [shownColumn, setShownColumnState] = useState<string | null>(() => shownColumns.get(list.id) ?? null);
  const setShownColumn = (id: string) => {
    shownColumns.set(list.id, id);
    setShownColumnState(id);
  };
  const swipeFrom = useRef<{ x: number; y: number } | null>(null);
  const tabsRef = useRef<HTMLDivElement>(null);
  const [showArchived, setShowArchived] = useState(false);
  const [editing, setEditing] = useState(false);
  const [editingMarks, setEditingMarks] = useState(false);
  const [releasing, setReleasing] = useState(false);
  const [filtersOpen, setFiltersOpen] = useState(false);
  const byColumn = useMemo(() => (board ? cardsByColumn(board) : new Map<string, BoardCard[]>()), [board]);
  // Searching on a wide screen: bring the first column with a match into view, so a match
  // in a column off to the right (Done, say) is not missed.
  const firstHit = searching && !isMobile ? (board?.columns.find((c) => (byColumn.get(c.id)?.length ?? 0) > 0)?.id ?? null) : null;
  useEffect(() => {
    if (!firstHit) return;
    const el = Array.from(document.querySelectorAll<HTMLElement>('[data-testid="board-column"]')).find((c) => c.dataset.column === firstHit);
    el?.scrollIntoView?.({ block: "nearest", inline: "nearest", behavior: "smooth" });
  }, [firstHit, query]);
  const archived = useMemo(() => board?.cards.filter((c) => c.archived) ?? [], [board]);
  // The shown column's tab stays in view when a swipe or a card's move changes it.
  useEffect(() => {
    tabsRef.current?.querySelector<HTMLElement>('[aria-selected="true"]')?.scrollIntoView?.({ block: "nearest", inline: "nearest" });
  }, [shownColumn]);
  // Cards others changed since the user last looked, also those a filter hides.
  const changedCount = loaded?.shared ? loaded.cards.filter((c) => c.change && !c.archived).length : 0;
  // All seen (cards opened, *Mark all as seen*): the filter goes off, the board is not left empty.
  if (onlyChanged && loaded && changedCount === 0 && changedFocus !== list.id) setChangedFor(null);

  if (isLoading || !board) {
    return (
      <div className="flex justify-center p-6">
        <Loader2 className="size-5 animate-spin text-muted-foreground" />
      </div>
    );
  }
  const canMove = board.can_write;
  const canManage = !board.shared || board.shared.can_manage;
  const refs: CardRefs = {
    resolve: (n) => loaded?.cards.find((c) => c.number === n),
    open: (task) => onOpen(task.id),
  };
  const current = board.columns.find((c) => c.id === shownColumn) ?? board.columns[0];
  // Searching on a wide screen: only the columns with a match (a filter keeps them all, to drop cards into).
  const columns = isMobile ? [current] : searching ? board.columns.filter((c) => (byColumn.get(c.id)?.length ?? 0) > 0) : board.columns;
  // A phone searching: every match in one list, columns in order (one column shown would hide the others' matches).
  const results = isMobile && searching ? board.columns.flatMap((c) => (byColumn.get(c.id) ?? []).map((card) => ({ card, column: c }))) : null;

  const moveTo = async (card: BoardCard, column: string, index: number) => {
    const to = board.columns.find((c) => c.id === column);
    if (!to) return;
    const spot = spotAt(byColumn.get(column) ?? [], card.id, index);
    const sameSpot = card.column === column && (byColumn.get(column) ?? []).findIndex((c) => c.id === card.id) === index;
    if (sameSpot) return;
    // Into Done while a card it is blocked by is open: asked first.
    if (to.role === "done" && card.column !== column && !card.completed && !(await blockedGuard(card, columnName(to)))) return;
    move.mutate({ id: card.id, column, ...spot });
    setSaid(tb("moved", { title: card.title, column: columnName(to) }));
  };

  const onKey = (card: BoardCard, e: KeyboardEvent) => {
    if (!canMove) return;
    const col = byColumn.get(card.column) ?? [];
    const i = col.findIndex((c) => c.id === card.id);
    let handled = true;
    if (e.key === "[" || e.key === "]") {
      const to = neighbourColumn(board.columns, card.column, e.key === "[" ? -1 : 1);
      if (to) {
        void moveTo(card, to.id, 0);
        if (isMobile) setShownColumn(to.id);
      }
    } else if (e.altKey && e.key === "ArrowUp" && i > 0) {
      void moveTo(card, card.column, i - 1);
    } else if (e.altKey && e.key === "ArrowDown" && i < col.length - 1) {
      void moveTo(card, card.column, i + 1);
    } else {
      handled = false;
    }
    if (handled) {
      // Not the app's own shortcuts for these keys.
      e.preventDefault();
      e.stopPropagation();
      setFocusId(card.id);
    }
  };

  // Filters on (a phone's Filters button counts them, its sheet clears them).
  const activeFilters = [mine, onlyChanged, marks.labels.length > 0, !!marks.milestone, showArchived].filter(Boolean).length;
  const clearFilters = () => {
    setMine(false);
    setChangedFor(null);
    setMarks(NO_FILTER);
    setShowArchived(false);
  };
  const filtersButton = (
    <Button
      variant={activeFilters > 0 ? "secondary" : "ghost"}
      size="icon"
      className="relative shrink-0"
      onClick={() => setFiltersOpen(true)}
      aria-label={tb("filtersCount", { count: activeFilters })}
      aria-haspopup="dialog"
      aria-expanded={filtersOpen}
      data-testid="board-filters-button"
    >
      <ListFilter className="size-4" />
      {activeFilters > 0 && (
        <span aria-hidden className="absolute -right-0.5 -top-0.5 flex size-4 items-center justify-center rounded-full bg-primary text-[10px] font-semibold text-primary-foreground" data-testid="board-filters-badge">
          {activeFilters}
        </span>
      )}
    </Button>
  );
  // A phone: changed cards and *Mark all read* in one tap, above the cards.
  const changedPill = isMobile && changedCount > 0 && (
    <div className="flex items-center gap-1 border-b border-border px-2 py-1.5" data-testid="board-changed-pill">
      <button
        type="button"
        aria-pressed={onlyChanged}
        onClick={() => setChangedFor(onlyChanged ? null : list.id)}
        aria-label={tch("showChanged", { count: changedCount })}
        className={cn(
          "inline-flex items-center gap-1 rounded-full px-2.5 py-1 text-xs font-medium",
          onlyChanged ? "bg-primary text-primary-foreground" : "bg-primary/10 text-primary",
        )}
      >
        <Sparkles className="size-3.5" aria-hidden />
        {tch("changedCount", { count: changedCount })}
      </button>
      <span aria-hidden className="text-muted-foreground">·</span>
      <button
        type="button"
        onClick={() => seeBoard.mutate()}
        disabled={seeBoard.isPending}
        className="inline-flex items-center gap-1 rounded-full px-2.5 py-1 text-xs font-medium text-primary hover:bg-primary/10 disabled:opacity-50"
        data-testid="board-mark-read"
      >
        <CheckCheck className="size-3.5" aria-hidden />
        {tch("markAllRead")}
      </button>
    </div>
  );

  const onDropAt = (column: string, index: number) => {
    const card = board.cards.find((c) => c.id === dragId);
    setDragId(null);
    setDrop(null);
    if (!card || !canMove) return;
    // The index counts the dragged card where it still is; without it, one less below it.
    const col = byColumn.get(column) ?? [];
    const from = col.findIndex((c) => c.id === card.id);
    void moveTo(card, column, from >= 0 && from < index ? index - 1 : index);
  };

  return (
    <div className="flex min-h-0 flex-1 flex-col" data-testid="task-board">
      {isMobile ? (
        <>
          {searchBar ? searchBar(filtersButton) : <div className="flex justify-end border-b border-border p-2">{filtersButton}</div>}
          {filtersOpen && (
            <Sheet
              onClose={() => setFiltersOpen(false)}
              testId="board-filters"
              header={
                <div className="flex items-center gap-2 px-4 pb-1">
                  <SheetTitle className="min-w-0 flex-1 text-sm font-semibold">{tb("filters")}</SheetTitle>
                  <SheetClose asChild>
                    <Button variant="ghost" size="icon" aria-label={tc("close")}>
                      <X className="size-4" />
                    </Button>
                  </SheetClose>
                </div>
              }
            >
              <div className="flex flex-col items-stretch gap-1 px-2 pb-2 [&>button]:justify-start">
                <Button variant="ghost"
            className={cn(mine && FILTER_ON)} aria-pressed={mine} onClick={() => setMine((m) => !m)} data-testid="board-filter-mine">
                  <UserCheck className="size-4" />
                  {ta("filterMine")}
                </Button>
                {(changedCount > 0 || onlyChanged) && (
                  <Button variant="ghost"
            className={cn(onlyChanged && FILTER_ON)} aria-pressed={onlyChanged} onClick={() => setChangedFor(onlyChanged ? null : list.id)} data-testid="board-filter-changed">
                    <Sparkles className="size-4" />
                    {tch("filter", { count: changedCount })}
                  </Button>
                )}
                {loaded && (
                  <div className="px-3 py-1.5">
                    <MarksFilterBar board={loaded} filter={marks} onChange={setMarks} />
                  </div>
                )}
                <Button variant="ghost"
            className={cn(showArchived && FILTER_ON)} aria-pressed={showArchived} onClick={() => setShowArchived((v) => !v)} data-testid="board-show-archived">
                  <Archive className="size-4" />
                  {tb("archived", { count: archived.length })}
                </Button>
                {canManage && <div className="my-1 border-t border-border" />}
                {canManage && (
                  <Button
                    variant="ghost"
                    onClick={() => {
                      setFiltersOpen(false);
                      setEditing(true);
                    }}
                  >
                    <Columns3 className="size-4" />
                    {tb("editColumns")}
                  </Button>
                )}
                {canManage && (
                  <Button
                    variant="ghost"
                    onClick={() => {
                      setFiltersOpen(false);
                      setEditingMarks(true);
                    }}
                    data-testid="board-edit-marks"
                  >
                    <Tags className="size-4" />
                    {tm("edit")}
                  </Button>
                )}
                {!canMove && <p className="px-3 py-1 text-xs text-muted-foreground">{tb("readOnly")}</p>}
                <Button variant="outline" className="mt-2 !justify-center" disabled={activeFilters === 0} onClick={clearFilters} data-testid="board-clear-filters">
                  {tb("clearFilters")}
                </Button>
              </div>
            </Sheet>
          )}
        </>
      ) : (
        <div className="flex flex-wrap items-center gap-2 border-b border-border px-3 py-1.5">
          {(!board.shared || board.shared.can_manage) && (
            <Button variant="ghost" size="sm" onClick={() => setEditing(true)}>
              <Columns3 className="size-4" />
              {tb("editColumns")}
            </Button>
          )}
          {canManage && (
            <Button variant="ghost" size="sm" onClick={() => setEditingMarks(true)} data-testid="board-edit-marks">
              <Tags className="size-4" />
              {tm("edit")}
            </Button>
          )}
          <Button
            variant="ghost"
            className={cn(mine && FILTER_ON)}
            size="sm"
            aria-pressed={mine}
            onClick={() => setMine((m) => !m)}
            data-testid="board-filter-mine"
          >
            <UserCheck className="size-4" />
            {ta("filterMine")}
          </Button>
          {(changedCount > 0 || onlyChanged) && (
            <Button
              variant="ghost"
            className={cn(onlyChanged && FILTER_ON)}
              size="sm"
              aria-pressed={onlyChanged}
              onClick={() => setChangedFor(onlyChanged ? null : list.id)}
              data-testid="board-filter-changed"
            >
              <Sparkles className="size-4" />
              {tch("filter", { count: changedCount })}
            </Button>
          )}
          {loaded && <MarksFilterBar board={loaded} filter={marks} onChange={setMarks} />}
          {changedCount > 0 && (
            <Button variant="ghost" size="sm" onClick={() => seeBoard.mutate()} disabled={seeBoard.isPending} title={tch("count", { count: changedCount })} data-testid="board-mark-seen">
              <CheckCheck className="size-4" />
              {tch("markAllSeen")}
            </Button>
          )}
          <Button variant="ghost" size="sm" className={cn(showArchived && FILTER_ON)} aria-expanded={showArchived} onClick={() => setShowArchived((s) => !s)}>
            <Archive className="size-4" />
            {tb("archived", { count: archived.length })}
          </Button>
          {!canMove && <span className="text-xs text-muted-foreground">{tb("readOnly")}</span>}
        </div>
      )}
      {showArchived && <ArchivedByMilestone board={board} cards={archived} onRestore={(c) => archive.mutate({ id: c.id, archived: false })} onOpen={(c) => onOpen(c.id)} />}
      {changedPill}
      {isMobile && !results && (
        <div ref={tabsRef} role="tablist" aria-label={tb("columns")} className="flex gap-1 overflow-x-auto border-b border-border px-2 py-1.5">
          {board.columns.map((c) => (
            <button
              key={c.id}
              type="button"
              role="tab"
              aria-selected={c.id === current.id}
              onClick={() => setShownColumn(c.id)}
              className={cn("shrink-0 rounded-full px-3 py-1 text-xs", c.id === current.id ? "bg-primary text-primary-foreground" : "bg-muted text-muted-foreground")}
            >
              {columnName(c)} {byColumn.get(c.id)?.length ?? 0}
              {byColumn.get(c.id)?.some((x) => x.change) && <span aria-hidden className="ml-1 inline-block size-1.5 rounded-full bg-current align-middle" data-testid="tab-changed" />}
            </button>
          ))}
        </div>
      )}
      {results ? (
        <section aria-label={tb("searchResults")} className="flex min-h-0 flex-1 flex-col" data-testid="board-search-results">
          <p className="px-3 pt-2 text-xs text-muted-foreground" aria-live="polite" data-testid="board-search-count">
            {results.length > 0 ? tb("searchCount", { count: results.length }) : tb("searchNone")}
          </p>
          {results.length > 0 && (
            <ul className="flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto p-3">
              {results.map(({ card, column }, i) => (
                <CardView
                  key={card.id}
                  card={card}
                  index={i}
                  columns={board.columns}
                  canMove={false}
                  active={card.id === activeId}
                  focus={false}
                  dragging={false}
                  showMenu={false}
                  assignable={assignable}
                  board={board}
                  refs={refs}
                  columnLabel={columnName(column)}
                  onOpen={() => onOpen(card.id)}
                  onKey={() => {}}
                  onMoveTo={() => {}}
                  onArchive={() => {}}
                  onDragStart={() => {}}
                  onDragEnd={() => {}}
                  onDragOverCard={() => {}}
                />
              ))}
            </ul>
          )}
        </section>
      ) : (
        <div
          className={cn("flex min-h-0 flex-1 gap-3 p-3", isMobile ? "flex-col" : "overflow-x-auto")}
          onDragLeave={(e) => e.currentTarget === e.target && setDrop(null)}
          // Phones show one column: a sideways swipe goes to the next or previous one, as its tabs do.
          onTouchStart={isMobile ? (e) => (swipeFrom.current = e.touches.length === 1 ? { x: e.touches[0].clientX, y: e.touches[0].clientY } : null) : undefined}
          onTouchEnd={
            isMobile
              ? (e) => {
                  const from = swipeFrom.current;
                  swipeFrom.current = null;
                  const t = e.changedTouches[0];
                  if (!from || !t) return;
                  const next = swipeColumn(board.columns, current.id, t.clientX - from.x, t.clientY - from.y);
                  if (next) setShownColumn(next);
                }
              : undefined
          }
        >
          {!isMobile && searching && columns.length === 0 && (
            <p className="p-6 text-sm text-muted-foreground" data-testid="board-search-none">
              {tb("searchNone")}
            </p>
          )}
          {columns.map((c) => (
            <ColumnView
              key={c.id}
              column={c}
              cards={byColumn.get(c.id) ?? []}
              board={board}
              canMove={canMove}
              activeId={activeId}
              focusId={focusId}
              drop={drop}
              dragId={dragId}
              showMenu={isMobile}
              onOpen={(card) => onOpen(card.id)}
              onKey={onKey}
              onMoveTo={(card, to) => {
                void moveTo(card, to, 0);
                setFocusId(card.id);
              }}
              onArchive={(card) => archive.mutate({ id: card.id, archived: true })}
              setDrag={setDragId}
              setDrop={setDrop}
              onDropAt={onDropAt}
              assignable={assignable}
              refs={refs}
              onRelease={canMove && canManage ? () => setReleasing(true) : undefined}
              add={canMove && onAdd ? () => onAdd(c.id) : undefined}
              onShowChanged={() => setChangedFor(list.id)}
            />
          ))}
        </div>
      )}
      <p id="board-keys" className="sr-only">
        {tb("keyboardHint")}
      </p>
      <div className="sr-only" aria-live="polite" data-testid="board-announce">
        {said}
      </div>
      {editing && loaded && <BoardColumnsDialog board={loaded} list={list} onClose={() => setEditing(false)} />}
      {editingMarks && loaded && <BoardMarksDialog board={loaded} list={list} onClose={() => setEditingMarks(false)} />}
      {releasing && loaded && <ReleaseDialog board={loaded} onClose={() => setReleasing(false)} />}
    </div>
  );
}

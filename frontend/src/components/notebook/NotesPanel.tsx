"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { DropdownMenu } from "radix-ui";
import { toast } from "sonner";
import { CalendarCheck, CalendarDays, ChevronDown, Compass, Loader2, NotebookPen, Plus, Search, Trash2, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Sheet } from "@/components/ui/Sheet";
import { AddFab } from "@/components/shared/AddFab";
import { ResizeHandle } from "@/components/shared/ResizeHandle";
import { TabDrawer } from "@/components/shared/TabDrawer";
import { useIsMobile } from "@/hooks/useIsMobile";
import { useMediaQuery } from "@/hooks/useMediaQuery";
import { useWindowPlace } from "@/hooks/useDocumentTitle";
import { invalidateNotebook, noteKey, openDayNote, useCreateNote, useNote, useNotebookTrash, useNoteTemplates } from "@/hooks/useNotebook";
import { errorMessage } from "@/lib/apiErrors";
import { useViewActions } from "@/lib/crossView";
import { isoDate } from "@/lib/notebook";
import { parseNotesPlace } from "@/lib/notesPlace";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { activeTab } from "@/lib/noteTabs";
import { useShortcutHandlers } from "@/lib/shortcuts/handlers";
import { shortcutHint, useShortcutBindings } from "@/lib/shortcuts/useShortcutBindings";
import { useNoteTabsStore } from "@/stores/useNoteTabsStore";
import { useUiStore } from "@/stores/useUiStore";
import { DayAgenda } from "./DayAgenda";
import { NoteCalendar } from "./NoteCalendar";
import { NotePane } from "./NoteEditor";
import { NoteInfo } from "./NoteInfo";
import { NoteJumpDialog } from "./NoteJump";
import type { OpenHow } from "./noteOpen";
import { NoteTabStrip, NoteTabWatcher, type NoteTabActions } from "./NoteTabs";
import { NoteTree, TemplateItems } from "./NoteTree";
import { NotebookTrashView, NoteSearchResults } from "./NotesViews";

/** A pane's width: at least `min`, at most a share of the window (as in Files and Tasks). */
function clampPane(w: number, min: number, share: number): number {
  const max = typeof window === "undefined" ? 800 : window.innerWidth * share;
  return Math.round(Math.max(min, Math.min(w, Math.max(min, max))));
}

/** How many notes of the tabs stay open behind the one shown (their scroll, undo and typing kept as they are). */
const KEPT_OPEN = 8;

/**
 * Notes (module `notebook`): the tree of notes beside the note open, with
 * search, the day notes (Today and a month of them) and the trash. Open
 * notes are tabs above the note, as in Trilium: the notes of the last few
 * tabs stay open behind the one shown, so switching keeps where you were
 * and what you typed. On a phone there are no tabs, the tree is in the ☰
 * drawer and a note's info in a sheet.
 */
export function NotesPanel() {
  const t = useTranslations("notes");
  const qc = useQueryClient();
  const isMobile = useIsMobile();
  // Below this width the side panel lies over the note instead of taking a third column.
  const overlayPanel = useMediaQuery("(max-width: 1099px)");
  // The tree and the details panel: dragged wider or narrower, remembered like Files' and Tasks'.
  const sidebarWidth = clampPane(useUiStore((s) => s.notesSidebarWidth), 180, 0.4);
  const infoWidth = clampPane(useUiStore((s) => s.notesInfoWidth), 240, 0.45);
  const setSidebarWidth = useUiStore((s) => s.setNotesSidebarWidth);
  const setInfoWidth = useUiStore((s) => s.setNotesInfoWidth);
  const getSidebarWidth = useCallback(() => sidebarWidth, [sidebarWidth]);
  const resizeSidebar = useCallback((w: number) => setSidebarWidth(clampPane(w, 180, 0.4)), [setSidebarWidth]);
  const getInfoWidth = useCallback(() => infoWidth, [infoWidth]);
  const resizeInfo = useCallback((w: number) => setInfoWidth(clampPane(w, 240, 0.45)), [setInfoWidth]);
  const sidePanel = useUiStore((s) => s.notesSidePanel);
  const setSidePanel = useUiStore((s) => s.setNotesSidePanel);
  const placeKey = useUiStore((s) => s.notesPlace);
  const setPlace = useUiStore((s) => s.setNotesPlace);
  const place = parseNotesPlace(placeKey);
  const openId = place.kind === "note" ? place.id : null;
  const { data: openNote } = useNote(openId);
  // The open note when it is a day note: its agenda goes beside it (no calendar requests for other notes).
  const dayNote =
    openNote && openNote.id === openId && openNote.day
      ? { id: openNote.id, day: openNote.day, canInsert: openNote.trashed_at === null && openNote.kind !== "code" }
      : null;
  const [infoOpen, setInfoOpen] = useState(false);
  // The details panel's section asked for (from the note's ⋯ menu).
  const [infoFocus, setInfoFocus] = useState<{ section: string; n: number } | null>(null);
  const showInfo = useCallback((section: string) => {
    setInfoOpen(true);
    setInfoFocus((f) => ({ section, n: (f?.n ?? 0) + 1 }));
  }, []);
  // A note just made: opened with its title selected for typing.
  const [fresh, setFresh] = useState<string | null>(null);
  const [query, setQuery] = useState(place.kind === "search" ? place.query : "");
  // A search opened from elsewhere (global search's "Show all in Notes", the URL) fills the field.
  const [seenPlace, setSeenPlace] = useState(placeKey);
  if (placeKey !== seenPlace) {
    setSeenPlace(placeKey);
    if (place.kind === "search" && place.query !== query.trim()) setQuery(place.query);
  }

  useWindowPlace("notes", place.kind === "note" ? openNote?.title : place.kind === "trash" ? t("trash") : null);

  // Typing a search shows what it finds (once typing rests); clearing it goes back to the note that was open.
  const beforeSearch = useRef<string | null>(null);
  const searchTimer = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  useEffect(() => () => clearTimeout(searchTimer.current), []);
  const applySearch = (value: string) => {
    const q = value.trim();
    const current = useUiStore.getState().notesPlace;
    if (q) {
      if (current === `search:${q}`) return;
      if (!current?.startsWith("search:")) beforeSearch.current = current;
      setPlace(`search:${q}`);
    } else if (current?.startsWith("search:")) {
      setPlace(beforeSearch.current);
    }
  };
  const search = (value: string, now = false) => {
    setQuery(value);
    clearTimeout(searchTimer.current);
    if (now) applySearch(value);
    else searchTimer.current = setTimeout(() => applySearch(value), 300);
  };

  // ----- Tabs -----
  const tabList = useNoteTabsStore((s) => s.tabs);
  const activeKey = useNoteTabsStore((s) => s.active);
  const active = tabList.find((tb) => tb.key === activeKey) ?? null;

  /** Show a note (or the empty "new tab", null). */
  const go = useCallback(
    (id: string | null) => {
      clearTimeout(searchTimer.current);
      setQuery("");
      setPlace(id);
    },
    [setPlace],
  );

  /** A change of the tabs; when the active tab or its note changed, that note is shown. */
  const runTabs = useCallback(
    (fn: (st: ReturnType<typeof useNoteTabsStore.getState>) => void) => {
      const st = useNoteTabsStore.getState();
      const before = activeTab(st);
      fn(st);
      const after = activeTab(useNoteTabsStore.getState());
      if (after?.key === before?.key && after?.noteId === before?.noteId) return;
      go(after?.noteId ?? null);
    },
    [go],
  );
  const tabActions: NoteTabActions = {
    run: runTabs,
    show: (key) => {
      useNoteTabsStore.getState().activate(key);
      const tab = activeTab(useNoteTabsStore.getState());
      if (tab) go(tab.noteId);
    },
  };

  // A note opened any way (the tree, a link, search, the URL, Back) goes into the tabs.
  useEffect(() => {
    if (openId) useNoteTabsStore.getState().follow(openId);
  }, [openId]);
  // Notes opened without a note in the URL: the active tab's note, as left.
  const restored = useRef(false);
  useEffect(() => {
    if (restored.current) return;
    restored.current = true;
    const tab = activeTab(useNoteTabsStore.getState());
    if (!useUiStore.getState().notesPlace && tab?.noteId) setPlace(tab.noteId);
  }, [setPlace]);
  /** A note deleted or gone: its tab closes. */
  const onGone = useCallback((id: string) => runTabs((st) => st.drop(id)), [runTabs]);

  /** Open a note here, in a new tab, or in a new tab behind (on a phone, with no tabs: here). */
  const open = (id: string, how: OpenHow = "here") => {
    if (how !== "here" && !isMobile) {
      useNoteTabsStore.getState().openNew(id, how === "tab");
      if (how === "background") return;
    }
    go(id);
  };

  // The jump box (Ctrl/⌘+J, the sidebar's button, the command palette).
  const [jumping, setJumping] = useState(false);
  const jumpKey = shortcutHint(useShortcutBindings(), "noteJump");

  // The Notes keys (Ctrl/⌘+J, Alt+W, Alt+←/→, Alt+Shift+T; the ? dialog lists them); false: nothing to do, the key does its usual.
  useShortcutHandlers("notes", {
    noteJump: () => setJumping((j) => !j),
    noteTabClose: () => {
      const key = useNoteTabsStore.getState().active;
      if (isMobile || !key) return false;
      runTabs((st) => st.close(key));
    },
    noteTabNext: () => {
      if (isMobile || useNoteTabsStore.getState().tabs.length < 2) return false;
      runTabs((st) => st.cycle(1));
    },
    noteTabPrev: () => {
      if (isMobile || useNoteTabsStore.getState().tabs.length < 2) return false;
      runTabs((st) => st.cycle(-1));
    },
    noteTabReopen: () => {
      if (isMobile || useNoteTabsStore.getState().closed.length === 0) return false;
      runTabs((st) => st.reopen());
    },
  });

  // The notes kept open: the last shown first, only those in a tab (on a phone only the one shown).
  const [kept, setKept] = useState<string[]>([]);
  if (openId && kept[0] !== openId) setKept([openId, ...kept.filter((x) => x !== openId)].slice(0, KEPT_OPEN));
  const inTabs = new Set(tabList.map((tb) => tb.noteId));
  const layers = isMobile ? (openId ? [openId] : []) : kept.filter((x) => x === openId || inTabs.has(x));
  /** The tab of what is shown: the note's, or the empty tab's on the empty page. */
  const shownKey =
    place.kind === "note"
      ? (tabList.find((tb) => tb.noteId === place.id)?.key ?? null)
      : place.kind === "home" && active?.noteId === null
        ? active.key
        : null;

  const create = useCreateNote();
  const templates = useNoteTemplates().data ?? [];
  /** A new note below `parent`: empty, or a copy of a template (titled after it). */
  const newNote = (parent: string | null, template?: string) =>
    create.mutate(
      template ? { parent_id: parent ?? undefined, title: "", template_id: template } : { parent_id: parent ?? undefined, title: t("untitled") },
      {
        onSuccess: (n) => {
          qc.setQueryData(noteKey(n.id), n);
          setFresh(n.id);
          open(n.id);
        },
      },
    );
  /** New note (the button, the ＋, the palette): at the top of the notebook; a row's menu makes one inside it. */
  const newHere = () => newNote(null);

  const [opening, setOpening] = useState(false);
  const today = async () => {
    setOpening(true);
    try {
      const d = await openDayNote(isoDate(new Date()), t("journal"));
      qc.setQueryData(noteKey(d.id), d);
      invalidateNotebook(qc);
      open(d.id);
    } catch (e) {
      toast.error(errorMessage(e));
    } finally {
      setOpening(false);
    }
  };

  useViewActions({ "notes.new": newHere, "notes.today": () => void today(), "notes.jump": () => setJumping(true) });

  const searchField = (
    <div className="relative">
      <Search className="pointer-events-none absolute left-2 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" aria-hidden />
      <input
        type="search"
        aria-label={t("search")}
        placeholder={t("searchPlaceholder")}
        title={t("searchHint")}
        value={query}
        onChange={(e) => search(e.target.value)}
        className="h-8 w-full rounded-md border border-input bg-background pl-8 pr-7 text-sm outline-none focus-visible:ring-2 focus-visible:ring-ring/50 dark:bg-input/30"
        data-testid="notes-search"
      />
      {query && (
        <button type="button" className="absolute right-1.5 top-1/2 -translate-y-1/2 rounded p-0.5 text-muted-foreground hover:text-foreground" aria-label={t("clearSearch")} onClick={() => search("", true)}>
          <X className="size-3.5" />
        </button>
      )}
    </div>
  );

  const trashCount = useNotebookTrash().data?.length ?? 0;

  const sidebar = (close?: () => void) => {
    // Done in the drawer (phone): it closes.
    const then = (fn: () => void) => {
      fn();
      close?.();
    };
    return (
      <div className="flex h-full min-h-0 flex-col" data-testid="notes-sidebar">
        <div className="flex flex-col gap-2 border-b border-border p-2">
          {!isMobile && searchField}
          {/* A narrow sidebar shows the two buttons as icons (the label stays in the tooltip),
              and a label that still does not fit is cut, so neither button runs past the edge. */}
          <div className="@container flex gap-1">
            {/* New note, with a split part for New note from template. */}
            <div className="flex min-w-0 flex-1">
              <Button size="sm" variant="outline" className="min-w-0 flex-1 rounded-r-none" title={t("newNote")} onClick={() => then(newHere)} disabled={create.isPending} data-testid="notes-new">
                <Plus className="size-4 shrink-0" />
                <span className="hidden truncate @[14rem]:inline">{t("newNote")}</span>
              </Button>
              <DropdownMenu.Root>
                <DropdownMenu.Trigger asChild>
                  <Button
                    size="sm"
                    variant="outline"
                    className="-ml-px shrink-0 rounded-l-none px-1.5"
                    aria-label={t("newFromTemplate")}
                    title={t("newFromTemplate")}
                    disabled={create.isPending}
                    data-testid="notes-new-template"
                  >
                    <ChevronDown className="size-3.5" />
                  </Button>
                </DropdownMenu.Trigger>
                <DropdownMenu.Portal>
                  <DropdownMenu.Content align="start" sideOffset={4} className="z-50 max-h-80 min-w-48 max-w-72 overflow-y-auto rounded-md border border-border bg-popover p-1 shadow-md">
                    <DropdownMenu.Label className="px-2 py-1 text-xs font-medium text-muted-foreground">{t("newFromTemplate")}</DropdownMenu.Label>
                    <TemplateItems templates={templates} onPick={(tpl) => then(() => newNote(null, tpl))} />
                  </DropdownMenu.Content>
                </DropdownMenu.Portal>
              </DropdownMenu.Root>
            </div>
            <Button size="sm" variant="outline" className="min-w-0 shrink-0" title={t("today")} onClick={() => then(() => void today())} disabled={opening} data-testid="notes-today">
              {opening ? <Loader2 className="size-4 shrink-0 animate-spin" /> : <CalendarCheck className="size-4 shrink-0" />}
              <span className="hidden truncate @[14rem]:inline">{t("today")}</span>
            </Button>
            <Button
              size="sm"
              variant="outline"
              className="shrink-0 px-2"
              aria-label={t("jump.title")}
              title={jumpKey ? `${t("jump.title")} (${jumpKey})` : t("jump.title")}
              onClick={() => then(() => setJumping(true))}
              data-testid="notes-jump"
            >
              <Compass className="size-4" />
            </Button>
          </div>
        </div>
        <div className="min-h-0 flex-1 overflow-y-auto px-1">
          <NoteTree selectedId={openId} onOpen={(id, how) => then(() => open(id, how))} onNewNote={(p, tpl) => then(() => newNote(p, tpl))} draggable={!isMobile} />
          {/* The trash as a place below the notes, like Mail's Trash folder. */}
          <button
            type="button"
            className={cn(
              "mt-1 flex w-full items-center gap-2 rounded-md border-t border-border px-2 py-1.5 text-sm hover:bg-accent",
              place.kind === "trash" && "bg-accent font-medium",
            )}
            aria-current={place.kind === "trash" ? "page" : undefined}
            onClick={() => then(() => setPlace("trash"))}
            data-testid="notes-trash-link"
          >
            <Trash2 className="size-4 shrink-0 text-muted-foreground" />
            <span className="flex-1 truncate text-left">{t("trash")}</span>
            {trashCount > 0 && (
              <span className="text-xs tabular-nums text-muted-foreground" data-testid="notes-trash-count">
                {trashCount}
              </span>
            )}
          </button>
        </div>
        <div className="border-t border-border">
          {/* On a wide screen the calendar is in the side panel. */}
          {isMobile && <NoteCalendar selectedId={openId} onOpen={(id) => then(() => open(id))} />}
          {isMobile && dayNote && (
            <div onClickCapture={() => close?.()}>
              <DayAgenda noteId={dayNote.id} day={dayNote.day} canInsert={dayNote.canInsert} className="max-h-[30vh] overflow-y-auto border-t border-border pt-1" />
            </div>
          )}
          {!isMobile && (
            <button
              type="button"
              className="flex w-full items-center gap-2 px-3 py-2 text-sm hover:bg-accent"
              aria-pressed={sidePanel}
              onClick={() => setSidePanel(!sidePanel)}
              data-testid="notes-side-panel-toggle"
            >
              <CalendarDays className="size-4 text-muted-foreground" />
              {t("dayNotes")}
            </button>
          )}
        </div>
      </div>
    );
  };

  // What is shown instead of a note (the notes are the layers below).
  let main: React.ReactNode = null;
  if (place.kind === "trash") {
    main = <NotebookTrashView onOpen={open} />;
  } else if (place.kind === "search") {
    main = <NoteSearchResults query={place.query} onOpen={open} />;
  } else if (place.kind === "home") {
    main = (
      <div className="flex flex-1 flex-col items-center justify-center gap-3 p-6 text-center" data-testid="notes-home">
        <NotebookPen className="size-10 text-muted-foreground/50" aria-hidden />
        <p className="max-w-sm text-sm text-muted-foreground">{t("homeHint")}</p>
        <div className="flex gap-2">
          <Button size="sm" onClick={newHere}>
            <Plus className="size-4" />
            {t("newNote")}
          </Button>
          <Button size="sm" variant="outline" onClick={() => void today()} disabled={opening}>
            <CalendarCheck className="size-4" />
            {t("today")}
          </Button>
        </div>
      </div>
    );
  }

  return (
    <div className="relative flex h-full min-w-0 flex-1" data-testid="notes-panel">
      {!isMobile && (
        <>
          <aside className="flex shrink-0 flex-col border-r border-border bg-sidebar" style={{ width: sidebarWidth }} aria-label={t("title")} data-testid="notes-tree-pane">
            {sidebar()}
          </aside>
          <ResizeHandle getSize={getSidebarWidth} setSize={resizeSidebar} />
        </>
      )}
      <section className="relative flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden" aria-label={t("title")}>
        {isMobile && (
          <header className="flex min-h-14 items-center gap-1 border-b border-border px-2 py-2">
            <TabDrawer title={t("title")} settingsTab="notes">
              {(close) => sidebar(close)}
            </TabDrawer>
            <div className="min-w-0 flex-1">{searchField}</div>
          </header>
        )}
        {!isMobile && <NoteTabStrip shownKey={shownKey} actions={tabActions} />}
        <div className="relative min-h-0 flex-1">
          {layers.map((id) => {
            const shown = id === openId;
            return (
              <div
                key={id}
                className={cn("absolute inset-0 flex min-h-0 min-w-0 flex-col", !shown && "invisible")}
                {...(!shown ? { inert: true, "aria-hidden": true } : {})}
                data-testid="note-layer"
                data-shown={shown || undefined}
              >
                <NotePane
                  id={id}
                  onOpenNote={open}
                  onHome={() => setPlace(null)}
                  infoOpen={infoOpen}
                  onToggleInfo={() => setInfoOpen((o) => !o)}
                  onShowInfo={showInfo}
                  sidePanelOpen={sidePanel}
                  onToggleSidePanel={() => setSidePanel(!sidePanel)}
                  startEditing={fresh === id}
                />
              </div>
            );
          })}
          {main && <div className="absolute inset-0 flex min-h-0 min-w-0 flex-col">{main}</div>}
        </div>
        {tabList.map((tb) => tb.noteId && <NoteTabWatcher key={`${tb.key}:${tb.noteId}`} noteId={tb.noteId} onGone={onGone} />)}
        {isMobile && <AddFab label={t("newNote")} onClick={newHere} testId="notes-fab" covered={infoOpen} lift={openId ? 44 : 0} />}
      </section>
      {!isMobile && ((openId && infoOpen) || sidePanel) && (
        <>
          {!overlayPanel && <ResizeHandle reverse getSize={getInfoWidth} setSize={resizeInfo} />}
          <aside
            className={cn(
              "flex min-h-0 shrink-0 flex-col border-l border-border",
              // Too narrow for three columns (a tablet, an unfolded phone): over the note, not beside it.
              overlayPanel && "absolute inset-y-0 right-0 z-20 max-w-[85%] bg-background shadow-xl",
            )}
            style={{ width: infoWidth }} aria-label={t("sidePanel")} data-testid="notes-info-pane">
            {sidePanel && (
              <section className="shrink-0 border-b border-border pt-1" aria-label={t("dayNotes")} data-testid="notes-side-panel">
                <NoteCalendar selectedId={openId} onOpen={open} />
                {dayNote && <DayAgenda noteId={dayNote.id} day={dayNote.day} canInsert={dayNote.canInsert} className="max-h-[40vh] overflow-y-auto border-t border-border pt-1" />}
              </section>
            )}
            {openId && infoOpen && (
              <div className="min-h-0 flex-1">
                <NoteInfo id={openId} onOpenNote={open} onClose={() => setInfoOpen(false)} focus={infoFocus} />
              </div>
            )}
          </aside>
        </>
      )}
      {jumping && <NoteJumpDialog onOpen={open} onClose={() => setJumping(false)} />}
      {openId && infoOpen && isMobile && (
        <Sheet open onClose={() => setInfoOpen(false)} title={t("info")} testId="note-info-sheet" className="max-h-[85dvh]">
          <NoteInfo id={openId} onOpenNote={(id) => { setInfoOpen(false); open(id); }} focus={infoFocus} />
        </Sheet>
      )}
    </div>
  );
}

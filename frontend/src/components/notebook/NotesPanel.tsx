"use client";

import { useCallback, useEffect, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { toast } from "sonner";
import { CalendarCheck, CalendarDays, Loader2, NotebookPen, Plus, Search, Trash2, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Sheet } from "@/components/ui/Sheet";
import { AddFab } from "@/components/shared/AddFab";
import { ResizeHandle } from "@/components/shared/ResizeHandle";
import { TabDrawer } from "@/components/shared/TabDrawer";
import { useIsMobile } from "@/hooks/useIsMobile";
import { useWindowPlace } from "@/hooks/useDocumentTitle";
import { invalidateNotebook, noteKey, openDayNote, useCreateNote, useNote, useNotebookTrash } from "@/hooks/useNotebook";
import { errorMessage } from "@/lib/apiErrors";
import { useViewActions } from "@/lib/crossView";
import { isoDate } from "@/lib/notebook";
import { parseNotesPlace } from "@/lib/notesPlace";
import { useTranslations } from "@/lib/i18n";
import { cn } from "@/lib/utils";
import { useUiStore } from "@/stores/useUiStore";
import { NoteCalendar } from "./NoteCalendar";
import { NotePane } from "./NoteEditor";
import { NoteInfo } from "./NoteInfo";
import { NoteTree } from "./NoteTree";
import { NotebookTrashView, NoteSearchResults } from "./NotesViews";

/**
 * Notes (module `notebook`): the tree of notes beside the note open, with
 * search, the day notes (Today and a month of them) and the trash. On a
 * phone the tree is in the ☰ drawer and a note's info in a sheet.
 */
/** A pane's width: at least `min`, at most a share of the window (as in Files and Tasks). */
function clampPane(w: number, min: number, share: number): number {
  const max = typeof window === "undefined" ? 800 : window.innerWidth * share;
  return Math.round(Math.max(min, Math.min(w, Math.max(min, max))));
}

export function NotesPanel() {
  const t = useTranslations("notes");
  const qc = useQueryClient();
  const isMobile = useIsMobile();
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

  const open = (id: string) => {
    clearTimeout(searchTimer.current);
    setQuery("");
    setPlace(id);
  };

  const create = useCreateNote();
  const newNote = (parent: string | null) =>
    create.mutate(
      { parent_id: parent ?? undefined, title: t("untitled") },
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

  useViewActions({ "notes.new": newHere, "notes.today": () => void today() });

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
          <div className="flex gap-1">
            <Button size="sm" variant="outline" className="flex-1" onClick={() => then(newHere)} disabled={create.isPending} data-testid="notes-new">
              <Plus className="size-4" />
              {t("newNote")}
            </Button>
            <Button size="sm" variant="outline" className="flex-1" onClick={() => then(() => void today())} disabled={opening} data-testid="notes-today">
              {opening ? <Loader2 className="size-4 animate-spin" /> : <CalendarCheck className="size-4" />}
              {t("today")}
            </Button>
          </div>
        </div>
        <div className="min-h-0 flex-1 overflow-y-auto px-1">
          <NoteTree selectedId={openId} onOpen={(id) => then(() => open(id))} onNewNote={(p) => then(() => newNote(p))} draggable={!isMobile} />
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

  let main: React.ReactNode;
  if (place.kind === "note") {
    main = (
      <NotePane
        id={place.id}
        onOpenNote={open}
        onHome={() => setPlace(null)}
        infoOpen={infoOpen}
        onToggleInfo={() => setInfoOpen((o) => !o)}
        onShowInfo={showInfo}
        sidePanelOpen={sidePanel}
        onToggleSidePanel={() => setSidePanel(!sidePanel)}
        startEditing={fresh === place.id}
      />
    );
  } else if (place.kind === "trash") {
    main = <NotebookTrashView onOpen={open} />;
  } else if (place.kind === "search") {
    main = <NoteSearchResults query={place.query} onOpen={open} />;
  } else {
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
    <div className="flex h-full min-w-0 flex-1" data-testid="notes-panel">
      {!isMobile && (
        <>
          <aside className="flex shrink-0 flex-col border-r border-border bg-sidebar" style={{ width: sidebarWidth }} aria-label={t("title")} data-testid="notes-tree-pane">
            {sidebar()}
          </aside>
          <ResizeHandle getSize={getSidebarWidth} setSize={resizeSidebar} />
        </>
      )}
      <section className="relative flex min-h-0 min-w-0 flex-1 flex-col" aria-label={t("title")}>
        {isMobile && (
          <header className="flex min-h-14 items-center gap-1 border-b border-border px-2 py-2">
            <TabDrawer title={t("title")} settingsTab="notes">
              {(close) => sidebar(close)}
            </TabDrawer>
            <div className="min-w-0 flex-1">{searchField}</div>
          </header>
        )}
        {main}
        {isMobile && <AddFab label={t("newNote")} onClick={newHere} testId="notes-fab" covered={infoOpen} />}
      </section>
      {!isMobile && ((openId && infoOpen) || sidePanel) && (
        <>
          <ResizeHandle reverse getSize={getInfoWidth} setSize={resizeInfo} />
          <aside className="flex min-h-0 shrink-0 flex-col border-l border-border" style={{ width: infoWidth }} aria-label={t("sidePanel")} data-testid="notes-info-pane">
            {sidePanel && (
              <section className="shrink-0 border-b border-border pt-1" aria-label={t("dayNotes")} data-testid="notes-side-panel">
                <NoteCalendar selectedId={openId} onOpen={open} />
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
      {openId && infoOpen && isMobile && (
        <Sheet open onClose={() => setInfoOpen(false)} title={t("info")} testId="note-info-sheet" className="max-h-[85dvh]">
          <NoteInfo id={openId} onOpenNote={(id) => { setInfoOpen(false); open(id); }} focus={infoFocus} />
        </Sheet>
      )}
    </div>
  );
}

"use client";

import { toast } from "sonner";
import { Code2, FileText, Loader2, RotateCcw, Trash2 } from "lucide-react";
import { Button } from "@/components/ui/button";
import { confirmDialog } from "@/components/ui/AlertDialog";
import { Highlighted } from "@/components/mail/Highlighted";
import { FileTags, fileDate } from "@/components/files/parts";
import { useEmptyNotebookTrash, useNoteSearch, useNotebookTrash, useRestoreNote } from "@/hooks/useNotebook";
import { errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import { NoteIcon } from "./NoteIcon";
import { openNoteProps, type OpenHow } from "./noteOpen";

/** What a search finds: titles, the words around the match, where each note is. */
export function NoteSearchResults({ query, onOpen }: { query: string; onOpen: (id: string, how?: OpenHow) => void }) {
  const t = useTranslations("notes");
  const { data, isLoading, error, isFetching } = useNoteSearch(query);
  if (isLoading) {
    return (
      <div className="flex flex-1 items-center justify-center">
        <Loader2 className="size-5 animate-spin text-muted-foreground" aria-label={t("searching")} />
      </div>
    );
  }
  if (error) return <p className="p-4 text-sm text-destructive">{errorMessage(error)}</p>;
  const items = data?.items ?? [];
  return (
    <section className="min-h-0 flex-1 overflow-y-auto" aria-label={t("searchResults")} aria-busy={isFetching} data-testid="note-search-results">
      <p className="border-b border-border px-4 py-2 text-xs text-muted-foreground">{t("found", { count: data?.total ?? 0, query })}</p>
      {items.length === 0 ? (
        <p className="p-4 text-sm text-muted-foreground">{t("noResults")}</p>
      ) : (
        <ul className="m-0 list-none p-0">
          {items.map((n) => (
            <li key={n.id} className="border-b border-border">
              <button type="button" className="flex w-full flex-col gap-0.5 px-4 py-2 text-left hover:bg-accent" {...openNoteProps((how) => onOpen(n.id, how))} data-testid="note-search-hit">
                <span className="flex items-center gap-2 text-sm font-medium">
                  <NoteIcon icon={n.icon} fallback={n.kind === "code" ? Code2 : FileText} className="size-3.5" />
                  <span className="min-w-0 flex-1 truncate">{n.title}</span>
                  <span className="shrink-0 text-xs font-normal text-muted-foreground">{fileDate(n.modified_at)}</span>
                </span>
                {n.snippet && (
                  <span className="line-clamp-2 text-xs text-muted-foreground">
                    <Highlighted text={n.snippet} ranges={n.snippet_highlights ?? []} />
                  </span>
                )}
                <span className="flex items-center gap-2">
                  {n.path && <span className="truncate text-xs text-muted-foreground">{n.path}</span>}
                  <FileTags tags={n.tags} />
                </span>
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

/** The trash: notes deleted (with what went along), restored or deleted for good. */
export function NotebookTrashView({ onOpen }: { onOpen: (id: string) => void }) {
  const t = useTranslations("notes");
  const tc = useTranslations("common");
  const { data, isLoading } = useNotebookTrash();
  const restore = useRestoreNote();
  const empty = useEmptyNotebookTrash();
  const items = data ?? [];
  const emptyAll = async () => {
    const ok = await confirmDialog({ title: t("emptyTrashTitle"), message: t("emptyTrashMessage"), confirmLabel: t("emptyTrash"), destructive: true });
    if (ok) empty.mutate(undefined, { onSuccess: () => toast.success(t("trashEmptied")) });
  };
  return (
    <section className="flex min-h-0 flex-1 flex-col" aria-label={t("trash")} data-testid="note-trash">
      <header className="flex items-center gap-2 border-b border-border px-4 py-2">
        <h2 className="flex-1 text-sm font-semibold">{t("trash")}</h2>
        <Button size="sm" variant="outline" className="text-destructive" disabled={items.length === 0 || empty.isPending} onClick={() => void emptyAll()} data-testid="note-trash-empty">
          <Trash2 className="size-4" />
          {t("emptyTrash")}
        </Button>
      </header>
      <p className="border-b border-border px-4 py-2 text-xs text-muted-foreground">{t("trashHint")}</p>
      {isLoading ? (
        <Loader2 className="m-4 size-5 animate-spin text-muted-foreground" aria-label={t("loading")} />
      ) : items.length === 0 ? (
        <p className="p-4 text-sm text-muted-foreground">{t("trashEmpty")}</p>
      ) : (
        <ul className="m-0 min-h-0 flex-1 list-none overflow-y-auto p-0">
          {items.map((e) => (
            <li key={e.id} className="flex items-center gap-2 border-b border-border px-4 py-2 text-sm" data-testid="note-trash-item">
              <button type="button" className="min-w-0 flex-1 text-left hover:underline" onClick={() => onOpen(e.id)}>
                <span className="block truncate font-medium">{e.title}</span>
                <span className="text-xs text-muted-foreground">
                  {t("trashedAt", { date: fileDate(e.trashed_at) })}
                  {e.notes > 1 && ` · ${t("withBelow", { count: e.notes - 1 })}`}
                </span>
              </button>
              <Button size="sm" variant="ghost" onClick={() => restore.mutate(e.id, { onSuccess: () => toast.success(t("restoredNote", { title: e.title })) })}>
                <RotateCcw className="size-4" />
                {tc("restore")}
              </Button>
              <Button
                size="icon-sm"
                variant="ghost"
                className="text-destructive"
                aria-label={t("deleteForever", { title: e.title })}
                onClick={async () => {
                  const ok = await confirmDialog({ message: t("deleteForeverMessage", { title: e.title }), confirmLabel: tc("delete"), destructive: true });
                  if (ok) empty.mutate([e.id]);
                }}
              >
                <Trash2 className="size-4" />
              </Button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

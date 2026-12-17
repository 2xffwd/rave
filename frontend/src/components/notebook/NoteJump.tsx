"use client";

import { useEffect, useMemo, useRef, useState } from "react";
import { Loader2, Search } from "lucide-react";
import { Dialog } from "@/components/ui/Dialog";
import { useNoteTitles } from "@/hooks/useNotebook";
import { useTranslations } from "@/lib/i18n";
import { jumpMatches, jumpPaths } from "@/lib/noteJump";
import { cn } from "@/lib/utils";
import { NoteIcon } from "./NoteIcon";
import { openNoteProps, type OpenHow } from "./noteOpen";

/** How many notes the list shows (typing narrows them). */
const SHOWN = 50;

/**
 * The jump box (Ctrl/⌘+J, as in Trilium): type part of a title, ↑/↓ and
 * Enter open the note, Ctrl/⌘+Enter in a new tab. The titles are all in
 * the browser (one request, kept), so each key shows its result at once;
 * each row shows where the note is, to tell notes of the same title apart.
 * As `purpose="link"` it picks the note a link goes to (the slash menu's
 * Link to a note) instead of opening it.
 */
export function NoteJumpDialog({
  onOpen,
  onClose,
  purpose = "open",
}: {
  onOpen: (id: string, how: OpenHow) => void;
  onClose: () => void;
  purpose?: "open" | "link";
}) {
  const t = useTranslations("notes.jump");
  const link = purpose === "link";
  const { data, isLoading } = useNoteTitles();
  const [query, setQuery] = useState("");
  const [cursor, setCursor] = useState(0);
  const listRef = useRef<HTMLUListElement>(null);
  const paths = useMemo(() => jumpPaths(data ?? []), [data]);
  const matches = useMemo(() => jumpMatches(data ?? [], query, SHOWN, paths), [data, query, paths]);
  const at = Math.min(cursor, Math.max(0, matches.length - 1));

  useEffect(() => {
    listRef.current?.querySelector(`[data-index="${at}"]`)?.scrollIntoView?.({ block: "nearest" });
  }, [at]);

  const pick = (id: string, how: OpenHow) => {
    onClose();
    onOpen(id, how);
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    // The key that opened it closes it (not the browser's Downloads).
    if ((e.ctrlKey || e.metaKey) && !e.altKey && !e.shiftKey && e.key.toLowerCase() === "j") {
      e.preventDefault();
      onClose();
      return;
    }
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (matches.length) setCursor((at + (e.key === "ArrowDown" ? 1 : -1) + matches.length) % matches.length);
    } else if (e.key === "Enter" && matches[at]) {
      e.preventDefault();
      pick(matches[at].note.id, !link && (e.ctrlKey || e.metaKey) ? "tab" : "here");
    }
  };

  return (
    <Dialog
      onClose={onClose}
      title={link ? t("linkTitle") : t("title")}
      hideTitle
      mobile="center"
      // Top-aligned like the command palette, so the list grows downwards.
      className="top-[20%] translate-y-0 overflow-hidden md:top-[20%] md:max-w-lg md:translate-y-0"
      bodyClassName="overflow-visible p-0"
      showClose={false}
      testId="note-jump"
      // Typing here is not the page's shortcuts.
      onKeyDown={(e) => {
        onKeyDown(e);
        e.stopPropagation();
      }}
    >
      <div className="flex items-center border-b border-border px-3">
        <Search className="mr-2 size-4 shrink-0 text-muted-foreground" aria-hidden />
        <input
          className="flex-1 bg-transparent py-3 text-sm outline-none placeholder:text-muted-foreground/50"
          placeholder={t("placeholder")}
          aria-label={link ? t("linkTitle") : t("title")}
          role="combobox"
          aria-expanded
          aria-controls="note-jump-list"
          aria-activedescendant={matches[at] ? `note-jump-${matches[at].note.id}` : undefined}
          value={query}
          onChange={(e) => {
            setQuery(e.target.value);
            setCursor(0);
          }}
          autoFocus
          data-testid="note-jump-input"
        />
        {isLoading && <Loader2 className="size-4 animate-spin text-muted-foreground" aria-hidden />}
      </div>
      <ul ref={listRef} id="note-jump-list" role="listbox" aria-label={link ? t("linkTitle") : t("title")} className="m-0 max-h-[min(420px,55vh)] list-none overflow-y-auto p-2">
        {!isLoading && matches.length === 0 && <li className="px-3 py-6 text-center text-sm text-muted-foreground">{t("none")}</li>}
        {matches.map((m, i) => (
          <li
            key={m.note.id}
            id={`note-jump-${m.note.id}`}
            role="option"
            aria-selected={i === at}
            data-index={i}
            className={cn("flex cursor-pointer items-center gap-3 rounded-lg px-3 py-1.5 text-sm", i === at && "bg-accent text-accent-foreground")}
            onMouseMove={() => i !== at && setCursor(i)}
            {...(link ? { onClick: () => pick(m.note.id, "here") } : openNoteProps((how) => pick(m.note.id, how)))}
            data-testid="note-jump-item"
          >
            <NoteIcon icon={m.note.icon} className="size-4" />
            <span className="min-w-0 flex-1">
              <span className="block truncate">{m.note.title}</span>
              {m.path.length > 0 && (
                <span className="block truncate text-xs text-muted-foreground" data-testid="note-jump-path">
                  {m.path.join(" › ")}
                </span>
              )}
            </span>
          </li>
        ))}
      </ul>
      <p className="border-t border-border px-3 py-1.5 text-xs text-muted-foreground">{link ? t("linkHint") : t("hint")}</p>
    </Dialog>
  );
}

"use client";

import { useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Loader2, Search } from "lucide-react";
import { toast } from "sonner";
import { InitialsAvatar, photoOf } from "@/components/contacts/ContactCard";
import { MergeDialog, type MergeChoice } from "@/components/contacts/MergeDialog";
import { Dialog } from "@/components/ui/Dialog";
import { displayName, filterContacts, indexContacts, secondLine, useAllContacts } from "@/hooks/useAllContacts";
import { useLinkContacts, useMergeContacts, useMergePreview, useUndoMerge } from "@/hooks/useContactMerge";
import { errorMessage } from "@/lib/apiErrors";
import { useTranslations } from "@/lib/i18n";
import type { Contact } from "@/types/contact";

/** An address book's contact (a card). */
export const isCard = (c: Pick<Contact, "book_id">) => c.book_id != null;

/**
 * Whether two contacts can be merged or linked: Rave's own into Rave's own, Rave's own folded into
 * an address book's contact, or two contacts of different address books linked as one person; two
 * of one address book not yet (a later release).
 */
export const canMergePair = (a: Pick<Contact, "book_id">, b: Pick<Contact, "book_id">) => !(isCard(a) && isCard(b) && a.book_id === b.book_id);

/**
 * Two contacts the user chose to merge (one dragged onto the other, or
 * Merge with…), suggested or not: the merge dialog for them, `survivor`
 * (the one dropped on, or picked) kept by default. Logged and undoable like
 * every merge.
 */
export function ManualMerge({ survivor, other, onClose }: { survivor: string; other: string; onClose: () => void }) {
  const t = useTranslations("contacts.duplicates");
  const tc = useTranslations("common");
  const { data: group, error } = useMergePreview(survivor, other);
  const merge = useMergeContacts();
  const link = useLinkContacts();
  const undoMerge = useUndoMerge();

  useEffect(() => {
    if (!error) return;
    toast.error(errorMessage(error));
    onClose();
  }, [error, onClose]);
  // Two contacts of one address book: said why, nothing to merge.
  const usable = !!group && (group.mergeable || !!group.linkable);
  useEffect(() => {
    if (!group || usable) return;
    toast.error(t("blocked", { why: group.blocked ?? "books" }));
    onClose();
  }, [group, usable, onClose, t]);

  if (!group || !usable) return null;

  const undoAction = (id: number) => ({
    label: tc("undo"),
    onClick: () => undoMerge.mutate({ id }, { onSuccess: () => toast.success(t("undone")), onError: (err) => toast.error(errorMessage(err)) }),
  });
  // Contacts of different address books: linked as one person.
  const onLink = (choice: MergeChoice) =>
    link.mutate(
      { members: group.members.map((m) => m.id), primary: choice.survivor, token: group.token },
      {
        onSuccess: (done) => {
          toast.success(t("linked", { name: displayName(done.primary) }), { action: undoAction(done.id) });
          onClose();
        },
        onError: (err) => {
          toast.error(errorMessage(err));
          onClose();
        },
      },
    );

  const onMerge = (choice: MergeChoice) =>
    group.linkable ? onLink(choice) : merge.mutate(
      { members: group.members.map((m) => m.id), survivor: choice.survivor, token: group.token, fields: choice.fields },
      {
        onSuccess: (done) => {
          toast.success(t("merged", { name: displayName(done.survivor) }), { action: undoAction(done.id) });
          onClose();
        },
        onError: (err) => {
          toast.error(errorMessage(err));
          onClose();
        },
      },
    );

  return <MergeDialog group={group} onClose={onClose} onMerge={onMerge} isPending={merge.isPending || link.isPending} />;
}

/**
 * Merge with…: pick the contact to merge `contact` into, by a search over
 * the contacts it can be merged with (an address book's contact: Rave's own
 * only; the keyboard's and the phone's way to drag one onto another). Enter
 * picks the first hit, Escape cancels.
 */
export function MergeWithPicker({ contact, onPick, onClose }: { contact: Contact; onPick: (other: Contact) => void; onClose: () => void }) {
  const t = useTranslations("contacts.mergeWith");
  const { data: all = [], isLoading } = useAllContacts();
  const [query, setQuery] = useState("");
  const input = useRef<HTMLInputElement>(null);
  const rows = useMemo(() => indexContacts(all.filter((c) => c.id !== contact.id && canMergePair(c, contact))), [all, contact]);
  const hits = useMemo(() => filterContacts(rows, query).slice(0, 50), [rows, query]);

  return (
    <Dialog
      onClose={onClose}
      title={t("title", { name: displayName(contact) })}
      description={t("hint")}
      initialFocus={input}
      // Top-aligned on wide screens, so the box doesn't jump as hits come and go.
      className="md:top-[12vh] md:max-h-[70vh] md:translate-y-0"
      bodyClassName="flex flex-col p-0"
    >
      <div className="border-b border-border px-5 pb-3">
        {isCard(contact) && <p className="mb-2 text-xs text-muted-foreground">{t("cardHint")}</p>}
        <div className="relative">
          <Search className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
          <input
            ref={input}
            type="search"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && hits[0]) {
                e.preventDefault();
                onPick(hits[0].contact);
              }
            }}
            placeholder={t("search")}
            aria-label={t("search")}
            className="h-9 w-full rounded-md border border-input bg-background pl-8 pr-2 text-sm text-foreground placeholder:text-muted-foreground focus:outline-none focus:ring-2 focus:ring-ring"
          />
        </div>
      </div>
      <ul className="min-h-0 flex-1 overflow-y-auto py-1" aria-label={t("results")}>
        {isLoading && (
          <li className="flex justify-center py-6">
            <Loader2 className="size-5 animate-spin text-muted-foreground" />
          </li>
        )}
        {!isLoading && hits.length === 0 && <li className="px-4 py-6 text-center text-sm text-muted-foreground">{t("none")}</li>}
        {hits.map(({ contact: c }) => (
          <li key={c.id}>
            <button type="button" onClick={() => onPick(c)} className="flex w-full items-center gap-3 px-5 py-2 text-left hover:bg-accent focus:bg-accent focus:outline-none">
              <InitialsAvatar name={displayName(c)} email={c.email} size="sm" photo={photoOf(c)} />
              <span className="min-w-0 flex-1">
                <span className="block truncate text-sm font-medium text-foreground">{displayName(c)}</span>
                {secondLine(c) && <span className="block truncate text-xs text-muted-foreground">{secondLine(c)}</span>}
              </span>
            </button>
          </li>
        ))}
      </ul>
    </Dialog>
  );
}

/** A contact's menu in the list (right-click, or press and hold): Merge with…. */
export function ContactMenu({ contact, x, y, onMergeWith, onClose }: { contact: Contact; x: number; y: number; onMergeWith: () => void; onClose: () => void }) {
  const t = useTranslations("contacts.mergeWith");
  const menu = useRef<HTMLDivElement>(null);

  useEffect(() => {
    menu.current?.querySelector<HTMLButtonElement>("button")?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    const onDown = (e: MouseEvent | TouchEvent) => {
      if (menu.current && !menu.current.contains(e.target as Node)) onClose();
    };
    window.addEventListener("keydown", onKey);
    document.addEventListener("mousedown", onDown);
    document.addEventListener("touchstart", onDown);
    return () => {
      window.removeEventListener("keydown", onKey);
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("touchstart", onDown);
    };
  }, [onClose]);

  // Kept inside the window.
  const left = typeof window === "undefined" ? x : Math.max(4, Math.min(x, window.innerWidth - 232));
  const top = typeof window === "undefined" ? y : Math.max(4, Math.min(y, window.innerHeight - 96));
  return createPortal(
    <div ref={menu} role="menu" aria-label={displayName(contact)} style={{ left, top }} className="fixed z-50 w-56 rounded-lg border border-border bg-background p-1 shadow-lg">
      <button
        type="button"
        role="menuitem"
        onClick={() => {
          onClose();
          onMergeWith();
        }}
        className="flex w-full flex-col items-start rounded-md px-3 py-2 text-left text-sm text-foreground hover:bg-accent focus:bg-accent focus:outline-none disabled:cursor-not-allowed disabled:opacity-60 disabled:hover:bg-transparent"
      >
        {t("action")}
      </button>
    </div>,
    document.body,
  );
}

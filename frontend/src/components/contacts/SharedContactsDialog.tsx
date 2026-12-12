"use client";

import { useMemo, useState } from "react";
import { createPortal } from "react-dom";
import { toast } from "sonner";
import { useQueryClient } from "@tanstack/react-query";
import { Loader2, UserRound, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Label } from "@/components/ui/label";
import { ContactDialog } from "@/components/contacts/ContactDialog";
import { useContactBooks, useCreateContact } from "@/hooks/useContacts";
import { apiPost } from "@/lib/api";
import { contactInput, type VCardContact } from "@/lib/chatSpecial";
import { useTranslations } from "@/lib/i18n";
import type { SharedContacts } from "@/lib/vcardShare";
import { useUiStore } from "@/stores/useUiStore";
import type { Contact, ContactInput } from "@/types/contact";

const cardName = (c: VCardContact) => c.name || c.emails[0]?.value || c.phones[0]?.value || "";

/** One shared card: the contact form, prefilled (the address book chosen there). */
function OneShared({ card, onDone }: { card: VCardContact; onDone: () => void }) {
  const t = useTranslations("contacts.shareImport");
  const create = useCreateContact();
  const input = useMemo(() => contactInput(card), [card]);
  return (
    <ContactDialog
      open
      onClose={onDone}
      isPending={create.isPending}
      onSubmit={(data: ContactInput) =>
        create.mutate(data, {
          onSuccess: (saved: Contact) => {
            toast.success(t("added", { count: 1 }));
            onDone();
            if (saved?.id) useUiStore.getState().setContact(saved.id);
          },
        })
      }
      initialName={input.name}
      initialEmail={input.email}
      initialEmailKind={input.email_kind}
      initialEmails={input.emails}
      initialPhones={input.phones}
      initialCompany={input.company}
      initialNotes={input.notes}
      initialBirthday={input.birthday}
      initialAddresses={input.addresses}
    />
  );
}

/**
 * Several shared cards: which to add, and where (an address book, or Rave
 * only). Into Rave only, the chosen cards as the list shows them go to
 * `/contacts/import-cards` (which finds contacts already there and only
 * fills in what they lack, as the dialog says); into a book each chosen card
 * is created.
 */
function ManyShared({ shared, onDone }: { shared: SharedContacts; onDone: () => void }) {
  const t = useTranslations("contacts.shareImport");
  const tc = useTranslations("common");
  const tct = useTranslations("contacts");
  const allBooks = useContactBooks().data;
  const books = useMemo(() => (allBooks ?? []).filter((b) => b.can_write), [allBooks]);
  const [book, setBook] = useState<string | null>(null);
  const chosenBook = book ?? (books[0] ? String(books[0].id) : "");
  const [picked, setPicked] = useState<Set<number>>(() => new Set(shared.cards.map((_, i) => i)));
  const [busy, setBusy] = useState(false);
  const qc = useQueryClient();
  const count = picked.size;
  const allPicked = count === shared.cards.length;
  const chosen = () => [...picked].sort((a, b) => a - b);

  const save = async () => {
    if (count === 0 || busy) return;
    setBusy(true);
    try {
      if (!chosenBook) {
        // Exactly the cards shown and chosen, with all they hold.
        const cards = chosen().map((i) => contactInput(shared.cards[i]));
        const r = await apiPost<{ created: number; updated: number; skipped: number }>("/contacts/import-cards", { cards });
        void qc.invalidateQueries({ queryKey: ["contacts"] });
        void qc.invalidateQueries({ queryKey: ["contacts-all-for-autocomplete"] });
        toast.success(tct("imported", { created: r.created, updated: r.updated, skipped: r.skipped }));
      } else {
        let added = 0;
        // One by one, and on after a refusal (the rest still go in).
        for (const i of chosen()) {
          const body = { ...contactInput(shared.cards[i]), ...(chosenBook ? { book_id: Number(chosenBook) } : {}) };
          try {
            await apiPost<Contact>("/contacts", body as Record<string, unknown>);
            added++;
          } catch {
            // counted below
          }
        }
        void qc.invalidateQueries({ queryKey: ["contacts"] });
        void qc.invalidateQueries({ queryKey: ["contacts-all-for-autocomplete"] });
        void qc.invalidateQueries({ queryKey: ["calendar-caldav"] });
        if (added > 0) toast.success(t("added", { count: added }));
        if (added < count) toast.error(t("someFailed", { count: count - added }));
      }
      onDone();
    } catch {
      toast.error(t("failed"));
    } finally {
      setBusy(false);
    }
  };

  const toggle = (i: number) =>
    setPicked((s) => {
      const next = new Set(s);
      if (next.has(i)) next.delete(i);
      else next.add(i);
      return next;
    });

  if (typeof document === "undefined") return null;
  return createPortal(
    <div className="fixed inset-0 z-50 flex items-center justify-center">
      <div className="absolute inset-0 bg-black/50" onClick={onDone} aria-hidden />
      <div
        role="dialog"
        aria-modal="true"
        aria-labelledby="shared-contacts-title"
        data-state="open"
        data-testid="shared-contacts-dialog"
        onKeyDown={(e) => {
          if (e.key === "Escape") {
            e.stopPropagation();
            onDone();
          }
        }}
        className="relative z-10 flex max-h-[90dvh] w-full max-w-md flex-col rounded-lg border border-border bg-background shadow-xl max-md:mx-3"
      >
        <div className="flex items-center justify-between border-b border-border px-5 py-3">
          <h2 id="shared-contacts-title" className="text-base font-semibold">
            {t("title", { count: shared.cards.length })}
          </h2>
          <Button variant="ghost" size="icon-sm" onClick={onDone} aria-label={tc("close")} className="text-muted-foreground">
            <X className="size-4" />
          </Button>
        </div>
        <div className="flex items-center justify-between gap-2 px-5 py-2 text-xs text-muted-foreground">
          <span>{t("picked", { count, total: shared.cards.length })}</span>
          <button
            type="button"
            className="text-primary hover:underline"
            onClick={() => setPicked(allPicked ? new Set() : new Set(shared.cards.map((_, i) => i)))}
          >
            {allPicked ? t("pickNone") : t("pickAll")}
          </button>
        </div>
        <ul className="min-h-0 flex-1 divide-y divide-border overflow-y-auto border-y border-border" data-testid="shared-contacts-list">
          {shared.cards.map((c, i) => (
            <li key={i}>
              <label className="flex cursor-pointer items-center gap-3 px-5 py-2.5 hover:bg-accent/50">
                <input type="checkbox" checked={picked.has(i)} onChange={() => toggle(i)} aria-label={cardName(c)} />
                <span className="flex size-8 shrink-0 items-center justify-center rounded-full bg-primary/15 text-primary">
                  <UserRound className="size-4" aria-hidden />
                </span>
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-sm font-medium">{cardName(c)}</span>
                  {(c.company || (c.name && (c.emails[0] || c.phones[0]))) && (
                    <span className="block truncate text-xs text-muted-foreground">
                      {[c.company, c.name ? (c.emails[0]?.value ?? c.phones[0]?.value) : ""].filter(Boolean).join(" · ")}
                    </span>
                  )}
                </span>
              </label>
            </li>
          ))}
        </ul>
        <div className="space-y-3 px-5 py-4">
          {!chosenBook && (
            <p className="text-xs text-muted-foreground" data-testid="shared-contacts-merge-note">
              {t("mergeNote")}
            </p>
          )}
          {books.length > 0 && (
            <div className="space-y-1.5">
              <Label htmlFor="shared-contacts-book">{tct("dialog.saveIn")}</Label>
              <select
                id="shared-contacts-book"
                value={chosenBook}
                onChange={(e) => setBook(e.target.value)}
                className="h-9 w-full rounded-md border border-input bg-background px-3 text-sm text-foreground outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 dark:bg-input/30"
              >
                {books.map((b) => (
                  <option key={b.id} value={String(b.id)}>
                    {`${b.name} (${b.account})`}
                  </option>
                ))}
                <option value="">{tct("dialog.raveOnly")}</option>
              </select>
            </div>
          )}
          <div className="flex justify-end gap-2">
            <Button type="button" variant="outline" onClick={onDone} disabled={busy}>
              {tc("cancel")}
            </Button>
            <Button type="button" onClick={() => void save()} disabled={busy || count === 0} data-testid="shared-contacts-save">
              {busy && <Loader2 className="size-4 animate-spin" />}
              {t("add", { count })}
            </Button>
          </div>
        </div>
      </div>
    </div>,
    document.body,
  );
}

/** Contacts shared to Rave (lib/vcardShare): offered once Contacts is open, then forgotten. */
export function SharedContactsDialog() {
  const shared = useUiStore((s) => s.sharedContacts);
  const done = () => useUiStore.getState().setSharedContacts(null);
  if (!shared || shared.cards.length === 0) return null;
  if (shared.cards.length === 1) return <OneShared card={shared.cards[0]} onDone={done} />;
  return <ManyShared shared={shared} onDone={done} />;
}

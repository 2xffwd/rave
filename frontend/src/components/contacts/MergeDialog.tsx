"use client";

import { useMemo, useState } from "react";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/Dialog";
import { displayName } from "@/hooks/useAllContacts";
import { useContactBooks } from "@/hooks/useContacts";
import { SourceBadge, bookLabel } from "@/components/contacts/ContactSource";
import { useTranslations } from "@/lib/i18n";
import type { Contact, ContactBook, ContactEntry, DuplicateGroup, MergeFields, PostalAddress } from "@/types/contact";

/** One line of a postal address. */
function addressLine(a: PostalAddress): string {
  return [a.street.replace(/\n/g, ", "), [a.postal_code, a.city].filter(Boolean).join(" "), a.region, a.country].filter(Boolean).join(", ");
}

/** The members' different non-empty values of a field, in the members' order. */
function choices(members: Contact[], pick: (c: Contact) => string): string[] {
  const out: string[] = [];
  for (const m of members) {
    const v = pick(m).trim();
    if (v && !out.includes(v)) out.push(v);
  }
  return out;
}

/** What the dialog starts with: the suggested merge. */
export type MergeChoice = { survivor: string; fields: MergeFields };

/** The merged contact from the choices: kept entries in their order, the main address first. */
export function mergedFields(
  group: DuplicateGroup,
  c: { name: string; company: string; birthday: string; notes: string; photo: string; main: string; emails: Set<string>; phones: Set<string>; addresses: Set<number> },
): MergeFields {
  const emails: ContactEntry[] = group.defaults.emails.filter((e) => c.emails.has(e.value));
  const main = emails.findIndex((e) => e.value === c.main);
  if (main > 0) emails.unshift(...emails.splice(main, 1));
  return {
    name: c.name,
    emails,
    phones: group.defaults.phones.filter((p) => c.phones.has(p.value)),
    company: c.company,
    birthday: c.birthday,
    notes: c.notes,
    addresses: group.defaults.addresses.filter((_, i) => c.addresses.has(i)),
    photo_from: c.photo,
  };
}

function Row({ label, children }: { label: string; children: React.ReactNode }) {
  return (
    <fieldset className="grid gap-1 border-t border-border py-3 sm:grid-cols-[9rem_1fr] sm:gap-3">
      <legend className="sr-only">{label}</legend>
      <div aria-hidden="true" className="text-sm font-medium text-muted-foreground">{label}</div>
      <div className="flex min-w-0 flex-col gap-1.5">{children}</div>
    </fieldset>
  );
}

function Pick({ name, value, checked, onChange, children, type = "radio", disabled = false }: {
  name: string;
  value: string;
  checked: boolean;
  onChange: () => void;
  children: React.ReactNode;
  type?: "radio" | "checkbox";
  disabled?: boolean;
}) {
  return (
    <label className="flex min-w-0 items-start gap-2 text-sm text-foreground">
      <input type={type} name={name} value={value} checked={checked} disabled={disabled} onChange={onChange} className="mt-0.5 shrink-0 accent-primary" />
      <span className="min-w-0 break-words">{children}</span>
    </label>
  );
}

/** Digits of a phone number (with a leading +), to compare numbers however written. */
const numberKey = (v: string) => (v.trim().startsWith("+") ? "+" : "") + v.replace(/\D/g, "");

type DialogProps = {
  group: DuplicateGroup;
  onClose: () => void;
  /** Merge with the choices, or (a `linkable` group) link with `survivor` as the one shown. */
  onMerge: (choice: MergeChoice) => void;
  isPending: boolean;
  /** Where this group is when going through them one by one. */
  position?: { index: number; total: number };
  /** Leave this group as it is and go on to the next. */
  onSkip?: () => void;
};

/**
 * Review and merge: each field of the merged contact with the members'
 * values to choose from (one value, or entries to keep), the suggested
 * merge chosen; which contact stays and which go. Contacts of Rave's own, or
 * contacts of Rave's own folded into one address book's contact
 * (`into_card`): the card stays as it is (its fields and entries are not
 * choices), the entries the others bring are kept on it in Rave only.
 * Contacts of different address books (`linkable`): linked as one person
 * instead ([`LinkBody`]), nothing to choose but the contact it is shown as.
 */
export function MergeDialog(props: DialogProps) {
  return props.group.linkable ? <LinkDialog {...props} /> : <MergeFieldsDialog {...props} />;
}

/** The dialog's frame: a title, a scrolling body, the buttons. */
function Frame({ title, onClose, children, buttons }: { title: React.ReactNode; onClose: () => void; children: React.ReactNode; buttons: React.ReactNode }) {
  return (
    // Phones: a sheet sized to its content (full screen left a gap above the buttons).
    <Dialog onClose={onClose} title={title} size="lg" mobile="sheet" testId="merge-dialog" footer={buttons}>
      {children}
    </Dialog>
  );
}

/**
 * Link as one person: contacts of different address books (Google, CardDAV
 * accounts) shown as one in Rave, each kept and edited where it is; nothing
 * is written to or deleted from any book (read-only ones included). The
 * choice is the contact whose name and photo the person shows.
 */
function LinkDialog({ group, onClose, onMerge, isPending, position, onSkip }: DialogProps) {
  const t = useTranslations("contacts.duplicates");
  const tc = useTranslations("common");
  const { data: books = [] } = useContactBooks();
  const bookOf = (c: Contact): ContactBook | undefined => (c.book_id != null ? books.find((b) => b.id === c.book_id) : undefined);
  const [primary, setPrimary] = useState(group.members[0].id);
  const places = [...new Set(group.members.map((m) => { const b = bookOf(m); return b ? bookLabel(b) : t("link.rave"); }))];
  const title = (
    <>
      {position && position.index > 1 ? t("dialog.next", position) : t("link.title")}
      {position && position.index === 1 && <span className="ml-2 text-sm font-normal text-muted-foreground">{t("dialog.position", position)}</span>}
    </>
  );
  return (
    <Frame
      title={title}
      onClose={onClose}
      buttons={
        <>
          <Button type="button" variant="outline" size="sm" onClick={onClose}>
            {position ? tc("done") : tc("cancel")}
          </Button>
          {onSkip && (
            <Button type="button" variant="outline" size="sm" disabled={isPending} onClick={onSkip}>
              {t("dialog.skip")}
            </Button>
          )}
          <Button type="button" size="sm" disabled={isPending} onClick={() => onMerge({ survivor: primary, fields: group.defaults })}>
            {isPending ? t("link.linking") : t("link.link")}
          </Button>
        </>
      }
    >
      <p className="pb-3 text-sm text-foreground">{t("link.explain", { places: places.join(", ") })}</p>
      <Row label={t("link.showAs")}>
        {group.members.map((m) => {
          const book = bookOf(m);
          const lines = [m.email, ...(m.emails ?? []).map((e) => e.value), ...(m.phones ?? []).map((p) => p.value)].filter(Boolean);
          return (
            <Pick key={m.id} name="link-primary" value={m.id} checked={primary === m.id} onChange={() => setPrimary(m.id)}>
              <span className="flex items-center gap-1.5">
                <span className="font-medium">{displayName(m)}</span>
                {book && <SourceBadge book={book} />}
                <span className="text-xs text-muted-foreground">{book ? bookLabel(book) : t("link.rave")}</span>
                {book && !book.can_write && <span className="text-xs text-muted-foreground">({t("link.readOnly")})</span>}
              </span>
              {lines.length > 0 && <span className="block text-xs text-muted-foreground">{lines.join(" · ")}</span>}
            </Pick>
          );
        })}
      </Row>
      <p className="border-t border-border py-3 text-xs text-muted-foreground">{t("link.hint")}</p>
    </Frame>
  );
}

function MergeFieldsDialog({
  group,
  onClose,
  onMerge,
  isPending,
  position,
  onSkip,
}: DialogProps) {
  const t = useTranslations("contacts.duplicates");
  const tc = useTranslations("common");
  const { data: books = [] } = useContactBooks();
  const members = group.members;
  const d = group.defaults;
  const card = group.into_card ? members[0] : null;
  const bookName = card ? (books.find((b) => b.id === card.book_id)?.name ?? "") : "";
  // The card's own entries (and what it keeps in Rave only already): always kept.
  const onCard = useMemo(() => {
    if (!card) return null;
    return {
      emails: new Set([card.email, ...(card.emails ?? []).map((e) => e.value)].filter(Boolean).map((v) => v.toLowerCase())),
      phones: new Set((card.phones ?? []).map((p) => numberKey(p.value))),
      addresses: new Set((card.addresses ?? []).map((a) => addressLine(a))),
    };
  }, [card]);
  const cardEmail = (v: string) => !!onCard?.emails.has(v.toLowerCase());
  const cardPhone = (v: string) => !!onCard?.phones.has(numberKey(v));
  const cardAddress = (a: PostalAddress) => !!onCard?.addresses.has(addressLine(a));
  const localOnly = <span className="ml-1 text-xs text-muted-foreground">({t("dialog.localOnly")})</span>;
  const [survivor, setSurvivor] = useState(members[0].id);
  const [name, setName] = useState(d.name);
  const [company, setCompany] = useState(d.company);
  const [birthday, setBirthday] = useState(d.birthday);
  const [photo, setPhoto] = useState(d.photo_from);
  const [main, setMain] = useState(d.emails[0]?.value ?? "");
  const [emails, setEmails] = useState(() => new Set(d.emails.map((e) => e.value)));
  const [phones, setPhones] = useState(() => new Set(d.phones.map((p) => p.value)));
  const [addresses, setAddresses] = useState(() => new Set(d.addresses.map((_, i) => i)));
  const noteChoices = useMemo(() => choices(group.into_card ? members.slice(0, 1) : members, (m) => m.notes), [members, group.into_card]);
  const [notes, setNotes] = useState(d.notes);

  const toggle = <T,>(set: Set<T>, v: T, update: (s: Set<T>) => void) => {
    const next = new Set(set);
    if (next.has(v)) next.delete(v);
    else next.add(v);
    update(next);
  };
  const toggleEmail = (v: string) =>
    toggle(emails, v, (next) => {
      setEmails(next);
      // The main address is one that is kept.
      if (!next.has(main)) setMain(d.emails.find((e) => next.has(e.value))?.value ?? "");
    });

  // Folded into a card: its own values only.
  const pickFrom = card ? [card] : members;
  const names = choices(pickFrom, (m) => m.name);
  const companies = choices(pickFrom, (m) => m.company);
  const birthdays = choices(pickFrom, (m) => m.birthday ?? "");
  const photos = card ? [] : members.filter((m) => m.photo);
  const going = members.filter((m) => m.id !== survivor);
  const fields = mergedFields(group, { name, company, birthday, notes, photo, main, emails, phones, addresses });
  const blank = !fields.name && fields.emails.length === 0 && fields.phones.length === 0 && !fields.company;

  const single = (list: string[], value: string, set: (v: string) => void, field: string) =>
    list.length <= 1 ? (
      <span className="text-sm text-foreground">{list[0] ?? "—"}</span>
    ) : (
      list.map((v) => (
        <Pick key={v} name={`merge-${field}`} value={v} checked={value === v} onChange={() => set(v)}>
          {v}
        </Pick>
      ))
    );

  const title = (
    <>
      {position && position.index > 1 ? t("dialog.next", position) : t("dialog.title")}
      {position && position.index === 1 && <span className="ml-2 text-sm font-normal text-muted-foreground">{t("dialog.position", position)}</span>}
    </>
  );
  return (
    <Frame
      title={title}
      onClose={onClose}
      buttons={
        <>
          <Button type="button" variant="outline" size="sm" onClick={onClose}>
            {position ? tc("done") : tc("cancel")}
          </Button>
          {onSkip && (
            <Button type="button" variant="outline" size="sm" disabled={isPending} onClick={onSkip}>
              {t("dialog.skip")}
            </Button>
          )}
          <Button type="button" size="sm" disabled={isPending || blank} onClick={() => onMerge({ survivor, fields })}>
            {isPending ? t("dialog.merging") : t("dialog.merge")}
          </Button>
        </>
      }
    >
          <Row label={t("dialog.keep")}>
            {card ? (
              <>
                <span className="text-sm text-foreground">{t("dialog.keepCard", { name: displayName(card), book: bookName })}</span>
                <p className="text-xs text-muted-foreground">{t("dialog.foldInto", { names: going.map(displayName).join(", "), book: bookName })}</p>
              </>
            ) : (
            <>
            <select
              aria-label={t("dialog.keep")}
              value={survivor}
              onChange={(e) => setSurvivor(e.target.value)}
              className="h-9 rounded-md border border-input bg-background px-2 text-sm text-foreground outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 dark:bg-input/30"
            >
              {members.map((m) => (
                <option key={m.id} value={m.id}>
                  {[displayName(m), m.email].filter(Boolean).join(" · ")}
                </option>
              ))}
            </select>
            <p className="text-xs text-muted-foreground">{t("dialog.willDelete", { names: going.map(displayName).join(", ") })}</p>
            </>
            )}
          </Row>
          <Row label={t("dialog.name")}>{single(names, name, setName, "name")}</Row>
          {d.emails.length > 0 && (
            <Row label={t("dialog.emails")}>
              {d.emails.map((e) => (
                <div key={e.value} className="flex items-center gap-3">
                  <Pick type="checkbox" name="merge-emails" value={e.value} checked={emails.has(e.value)} disabled={cardEmail(e.value)} onChange={() => toggleEmail(e.value)}>
                    {e.value}
                    {card && !cardEmail(e.value) && localOnly}
                  </Pick>
                  {!card && d.emails.length > 1 && (
                    <label className="ml-auto flex shrink-0 items-center gap-1 text-xs text-muted-foreground">
                      <input
                        type="radio"
                        name="merge-main"
                        checked={main === e.value}
                        disabled={!emails.has(e.value)}
                        onChange={() => setMain(e.value)}
                        className="accent-primary"
                      />
                      {t("dialog.main")}
                    </label>
                  )}
                </div>
              ))}
            </Row>
          )}
          {d.phones.length > 0 && (
            <Row label={t("dialog.phones")}>
              {d.phones.map((p) => (
                <Pick key={p.value} type="checkbox" name="merge-phones" value={p.value} checked={phones.has(p.value)} disabled={cardPhone(p.value)} onChange={() => toggle(phones, p.value, setPhones)}>
                  {p.value}
                  {card && !cardPhone(p.value) && localOnly}
                </Pick>
              ))}
            </Row>
          )}
          {companies.length > 0 && <Row label={t("dialog.company")}>{single(companies, company, setCompany, "company")}</Row>}
          {birthdays.length > 0 && <Row label={t("dialog.birthday")}>{single(birthdays, birthday, setBirthday, "birthday")}</Row>}
          {d.addresses.length > 0 && (
            <Row label={t("dialog.addresses")}>
              {d.addresses.map((a, i) => (
                <Pick key={i} type="checkbox" name="merge-addresses" value={String(i)} checked={addresses.has(i)} disabled={cardAddress(a)} onChange={() => toggle(addresses, i, setAddresses)}>
                  {addressLine(a)}
                  {card && !cardAddress(a) && localOnly}
                </Pick>
              ))}
            </Row>
          )}
          {noteChoices.length > 0 && (
            <Row label={t("dialog.notes")}>
              {noteChoices.length === 1 ? (
                <span className="whitespace-pre-wrap text-sm text-foreground">{noteChoices[0]}</span>
              ) : (
                <>
                  <Pick name="merge-notes" value="both" checked={notes === d.notes} onChange={() => setNotes(d.notes)}>
                    {t("dialog.notesBoth")}
                  </Pick>
                  {noteChoices.map((n) => (
                    <Pick key={n} name="merge-notes" value={n} checked={notes === n} onChange={() => setNotes(n)}>
                      <span className="whitespace-pre-wrap">{n}</span>
                    </Pick>
                  ))}
                </>
              )}
            </Row>
          )}
          {photos.length > 0 && (
            <Row label={t("dialog.photo")}>
              {photos.map((m) => (
                <Pick key={m.id} name="merge-photo" value={m.id} checked={photo === m.id} onChange={() => setPhoto(m.id)}>
                  {t("dialog.photoOf", { name: displayName(m) })}
                </Pick>
              ))}
              <Pick name="merge-photo" value="" checked={photo === ""} onChange={() => setPhoto("")}>
                {t("dialog.noPhoto")}
              </Pick>
            </Row>
          )}
          {card && <p className="border-t border-border py-3 text-xs text-muted-foreground">{t("dialog.cardFields", { book: bookName })}</p>}
    </Frame>
  );
}

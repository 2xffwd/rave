"use client";

import { useState, useCallback, useEffect, useMemo } from "react";
import { Plus, X } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { Label } from "@/components/ui/label";
import { Dialog } from "@/components/ui/Dialog";
import { useTranslations } from "@/lib/i18n";
import { useContactBooks } from "@/hooks/useContacts";
import { EMAIL_KINDS, PHONE_KINDS, kindKey, kindText } from "@/lib/contactKinds";
import { appLocale } from "@/lib/dateLocale";
import { cn } from "@/lib/utils";
import type { ContactBook, ContactEntry, ContactInput, EntryKind, PostalAddress } from "@/types/contact";

/** Entries as saved: trimmed, empty ones dropped. */
function filled(entries: ContactEntry[]): ContactEntry[] {
  return entries.map((e) => ({ ...e, value: e.value.trim() })).filter((e) => e.value);
}

const fieldClass =
  "w-full min-w-0 rounded-md border border-input bg-transparent px-3 py-2 text-sm shadow-xs placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-ring/50 focus-visible:ring-[3px] outline-none resize-none dark:bg-input/30";

const OWN = "__own";
const selectClass =
  "h-9 shrink-0 rounded-md border border-input bg-background px-2 text-sm text-foreground outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 dark:bg-input/30";

/** The kind of an entry: the kinds offered, and the entry's own (a label of
 * its own, or types the form does not offer) while it keeps it. */
function KindSelect({ kind, kinds, onChange, label }: { kind: EntryKind; kinds: string[][]; onChange: (k: EntryKind) => void; label: string }) {
  const tk = useTranslations("contacts.kind");
  const own = Boolean(kind.label) || !kinds.some((k) => kindKey(k) === kindKey(kind.types));
  return (
    <select
      aria-label={label}
      value={own ? OWN : kindKey(kind.types)}
      onChange={(e) => {
        if (e.target.value !== OWN) onChange({ types: e.target.value.split(" ").filter(Boolean) });
      }}
      className={selectClass}
    >
      {own && <option value={OWN}>{kindText(kind, tk) || tk("none")}</option>}
      {kinds.map((k) => (
        <option key={kindKey(k)} value={kindKey(k)}>
          {kindText({ types: k }, tk) || tk("none")}
        </option>
      ))}
    </select>
  );
}

/** A birthday's parts from `YYYY-MM-DD` or `--MM-DD`: [year, month, day] ("" when absent). */
function birthdayParts(b: string): [string, string, string] {
  const m = b.match(/^(\d{4}|-)-(\d{2})-(\d{2})$/);
  return m ? [m[1] === "-" ? "" : m[1], String(Number(m[2])), String(Number(m[3]))] : ["", "", ""];
}

/** A birthday from its parts: none without a day and month, `--MM-DD` without a year. */
function birthdayOf(year: string, month: string, day: string): string {
  if (!month || !day) return "";
  const md = `${month.padStart(2, "0")}-${day.padStart(2, "0")}`;
  return /^\d{4}$/.test(year.trim()) ? `${year.trim()}-${md}` : `--${md}`;
}

/** Day, month and (optional) year of a birthday. */
function BirthdayField({ value, onChange }: { value: string; onChange: (b: string) => void }) {
  const t = useTranslations("contacts");
  const [parts, setParts] = useState(() => birthdayParts(value));
  const [year, month, day] = parts;
  const set = (next: [string, string, string]) => {
    setParts(next);
    onChange(birthdayOf(...next));
  };
  const months = useMemo(
    () => Array.from({ length: 12 }, (_, i) => new Date(Date.UTC(2000, i, 1)).toLocaleDateString(appLocale(), { month: "long", timeZone: "UTC" })),
    [],
  );
  return (
    <fieldset className="space-y-1.5">
      <legend className="mb-1.5 text-sm font-medium leading-none">{t("dialog.birthday")}</legend>
      <div className="flex items-center gap-2">
        <select aria-label={t("dialog.day")} value={day} onChange={(e) => set([year, month, e.target.value])} className={selectClass}>
          <option value="">{t("dialog.day")}</option>
          {Array.from({ length: 31 }, (_, i) => (
            <option key={i} value={String(i + 1)}>
              {i + 1}
            </option>
          ))}
        </select>
        <select aria-label={t("dialog.month")} value={month} onChange={(e) => set([year, e.target.value, day])} className={cn(selectClass, "min-w-0 flex-1")}>
          <option value="">{t("dialog.month")}</option>
          {months.map((m, i) => (
            <option key={i} value={String(i + 1)}>
              {m}
            </option>
          ))}
        </select>
        <Input
          aria-label={t("dialog.year")}
          placeholder={t("dialog.year")}
          inputMode="numeric"
          maxLength={4}
          value={year}
          onChange={(e) => set([e.target.value.replace(/\D/g, ""), month, day])}
          className="w-24 shrink-0"
        />
      </div>
    </fieldset>
  );
}

const NO_POSTAL: PostalAddress = { street: "", city: "", region: "", postal_code: "", country: "", types: ["home"] };

/** Postal addresses: street, postal code and city, region and country, with a kind. */
function AddressRows({ addresses, onChange }: { addresses: PostalAddress[]; onChange: (a: PostalAddress[]) => void }) {
  const t = useTranslations("contacts");
  const set = (i: number, a: PostalAddress) => onChange(addresses.map((x, j) => (j === i ? a : x)));
  return (
    <fieldset className="space-y-2">
      <legend className="mb-1.5 text-sm font-medium leading-none">{t("dialog.addresses")}</legend>
      {addresses.map((a, i) => (
        <div key={i} className="space-y-2 rounded-md border border-border p-2" data-testid="address-row">
          <div className="flex items-start gap-2">
            <textarea
              aria-label={t("dialog.street")}
              placeholder={t("dialog.street")}
              value={a.street}
              rows={1}
              onChange={(e) => set(i, { ...a, street: e.target.value })}
              className={cn(fieldClass, "min-h-9")}
            />
            <KindSelect kind={a} kinds={EMAIL_KINDS} label={t("dialog.addressKind")} onChange={(k) => set(i, { ...a, ...k, label: k.label })} />
            <Button
              type="button"
              variant="ghost"
              size="icon-sm"
              className="mt-1 shrink-0 text-muted-foreground"
              aria-label={t("dialog.remove", { what: a.street.split("\n")[0] || t("dialog.address") })}
              onClick={() => onChange(addresses.filter((_, j) => j !== i))}
            >
              <X className="size-4" />
            </Button>
          </div>
          <div className="flex gap-2">
            <Input aria-label={t("dialog.postalCode")} placeholder={t("dialog.postalCode")} value={a.postal_code} onChange={(e) => set(i, { ...a, postal_code: e.target.value })} className="w-28 shrink-0" />
            <Input aria-label={t("dialog.city")} placeholder={t("dialog.city")} value={a.city} onChange={(e) => set(i, { ...a, city: e.target.value })} />
          </div>
          <div className="flex gap-2">
            <Input aria-label={t("dialog.region")} placeholder={t("dialog.region")} value={a.region} onChange={(e) => set(i, { ...a, region: e.target.value })} />
            <Input aria-label={t("dialog.country")} placeholder={t("dialog.country")} value={a.country} onChange={(e) => set(i, { ...a, country: e.target.value })} />
          </div>
        </div>
      ))}
      <Button type="button" variant="ghost" size="sm" className="text-muted-foreground" onClick={() => onChange([...addresses, { ...NO_POSTAL }])}>
        <Plus className="size-4" />
        {t("dialog.addAddress")}
      </Button>
    </fieldset>
  );
}

/** Phone numbers or more addresses, one row each with its kind. */
function EntryRows({
  legend,
  entries,
  onChange,
  kinds,
  fresh,
  inputLabel,
  kindLabel,
  addLabel,
  type,
}: {
  legend: string;
  entries: ContactEntry[];
  onChange: (entries: ContactEntry[]) => void;
  kinds: string[][];
  fresh: string[];
  inputLabel: string;
  kindLabel: string;
  addLabel: string;
  type: "tel" | "email";
}) {
  const t = useTranslations("contacts");
  const set = (i: number, e: ContactEntry) => onChange(entries.map((x, j) => (j === i ? e : x)));
  return (
    <fieldset className="space-y-1.5">
      <legend className="mb-1.5 text-sm font-medium leading-none">{legend}</legend>
      {entries.map((e, i) => (
        <div key={i} className="flex items-center gap-2">
          <Input type={type} aria-label={inputLabel} value={e.value} onChange={(ev) => set(i, { ...e, value: ev.target.value })} />
          <KindSelect kind={e} kinds={kinds} label={kindLabel} onChange={(k) => set(i, { value: e.value, ...k })} />
          <Button
            type="button"
            variant="ghost"
            size="icon-sm"
            className="shrink-0 text-muted-foreground"
            aria-label={t("dialog.remove", { what: e.value || inputLabel })}
            onClick={() => onChange(entries.filter((_, j) => j !== i))}
          >
            <X className="size-4" />
          </Button>
        </div>
      ))}
      <Button type="button" variant="ghost" size="sm" className="text-muted-foreground" onClick={() => onChange([...entries, { value: "", types: fresh }])}>
        <Plus className="size-4" />
        {addLabel}
      </Button>
    </fieldset>
  );
}


/** Props for the ContactDialog component. */
type ContactDialogProps = {
  open: boolean;
  onClose: () => void;
  onSubmit: (data: ContactInput) => void;
  isPending: boolean;
  mode?: "create" | "edit";
  initialEmail?: string;
  initialName?: string;
  initialCompany?: string;
  initialNotes?: string;
  initialEmailKind?: EntryKind;
  initialPhones?: ContactEntry[];
  /** Addresses after the first. */
  initialEmails?: ContactEntry[];
  initialBirthday?: string;
  initialAddresses?: PostalAddress[];
};

const NO_ADDRESSES: PostalAddress[] = [];

const NONE: ContactEntry[] = [];
const NO_KIND: EntryKind = { types: [] };
const NO_BOOKS: ContactBook[] = [];

export function ContactDialog({
  open,
  onClose,
  onSubmit,
  isPending,
  mode = "create",
  initialEmail = "",
  initialName = "",
  initialCompany = "",
  initialNotes = "",
  initialEmailKind = NO_KIND,
  initialPhones = NONE,
  initialEmails = NONE,
  initialBirthday = "",
  initialAddresses = NO_ADDRESSES,
}: ContactDialogProps) {
  const t = useTranslations("contacts");
  const tc = useTranslations("common");
  const [name, setName] = useState(initialName);
  const [email, setEmail] = useState(initialEmail);
  const [company, setCompany] = useState(initialCompany);
  const [notes, setNotes] = useState(initialNotes);
  const [emailKind, setEmailKind] = useState<EntryKind>(initialEmailKind);
  const [phones, setPhones] = useState<ContactEntry[]>(initialPhones);
  const [moreEmails, setMoreEmails] = useState<ContactEntry[]>(initialEmails);
  const [birthday, setBirthday] = useState(initialBirthday);
  const [addresses, setAddresses] = useState<PostalAddress[]>(initialAddresses);
  // A new key per opening resets the birthday's own fields.
  const [opened, setOpened] = useState(0);
  // New contacts: kept in an address book of an account (the first one
  // offered), or in Rave only ("").
  const allBooks = useContactBooks(open && mode === "create").data;
  const books = useMemo(() => (allBooks ?? NO_BOOKS).filter((b) => b.can_write), [allBooks]);
  const [book, setBook] = useState<string | null>(null);
  const chosenBook = book ?? (books[0] ? String(books[0].id) : "");

  // Reset form when dialog opens, seeding with any pre-filled values
  useEffect(() => {
    if (open) {
      // eslint-disable-next-line react-hooks/set-state-in-effect -- intentional reset on dialog open
      setName(initialName);
      setEmail(initialEmail);
      setCompany(initialCompany);
      setNotes(initialNotes);
      setEmailKind(initialEmailKind);
      setPhones(initialPhones);
      setMoreEmails(initialEmails);
      setBirthday(initialBirthday);
      setAddresses(initialAddresses);
      setOpened((n) => n + 1);
      setBook(null);
    }
  }, [open, initialEmail, initialName, initialCompany, initialNotes, initialEmailKind, initialPhones, initialEmails, initialBirthday, initialAddresses]);

  // A name, an address, a phone number or a company is enough (no address is needed).
  const canSave = Boolean(name.trim() || email.trim() || company.trim() || phones.some((p) => p.value.trim()));

  const handleSubmit = useCallback(
    (e: React.FormEvent) => {
      e.preventDefault();
      if (!canSave) return;
      onSubmit({
        name: name.trim(),
        email: email.trim(),
        company: company.trim() || undefined,
        notes: notes.trim() || undefined,
        email_kind: emailKind,
        phones: filled(phones),
        emails: filled(moreEmails),
        birthday,
        addresses: addresses.filter((a) => [a.street, a.city, a.region, a.postal_code, a.country].some((v) => v.trim())),
        ...(mode === "create" && chosenBook ? { book_id: Number(chosenBook) } : {}),
      });
    },
    [canSave, name, email, company, notes, emailKind, phones, moreEmails, birthday, addresses, mode, chosenBook, onSubmit],
  );

  return (
    <Dialog
      open={open}
      onClose={onClose}
      title={mode === "edit" ? t("editContact") : t("newContact")}
      testId="contact-dialog-content-transition"
      // Nothing focused at first, as before: on a phone a field would bring up the keyboard over the form.
      initialFocus={false}
      footer={
        <>
          <Button type="button" variant="outline" onClick={onClose} disabled={isPending}>
            {tc("cancel")}
          </Button>
          <Button type="submit" form="contact-dialog-form" disabled={isPending || !canSave}>
            {isPending
              ? mode === "edit" ? tc("saving") : t("dialog.creating")
              : mode === "edit" ? t("dialog.saveChanges") : t("dialog.create")}
          </Button>
        </>
      }
    >
        <form id="contact-dialog-form" onSubmit={handleSubmit} className="space-y-4">
          <div className="space-y-1.5">
            <Label htmlFor="contact-name">{tc("name")}</Label>
            <Input
              id="contact-name"
              value={name}
              onChange={(e) => setName(e.target.value)}
              placeholder={t("dialog.namePlaceholder")}
            />
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="contact-email">{t("dialog.email")}</Label>
            <div className="flex items-center gap-2">
              <Input
                id="contact-email"
                type="email"
                value={email}
                onChange={(e) => setEmail(e.target.value)}
                placeholder={t("dialog.emailPlaceholder")}
              />
              <KindSelect kind={emailKind} kinds={EMAIL_KINDS} label={t("dialog.emailKind")} onChange={setEmailKind} />
            </div>
          </div>

          <EntryRows
            legend={t("dialog.moreEmails")}
            entries={moreEmails}
            onChange={setMoreEmails}
            kinds={EMAIL_KINDS}
            fresh={[]}
            inputLabel={t("dialog.otherEmail")}
            kindLabel={t("dialog.emailKind")}
            addLabel={t("dialog.addEmail")}
            type="email"
          />

          <EntryRows
            legend={t("dialog.phones")}
            entries={phones}
            onChange={setPhones}
            kinds={PHONE_KINDS}
            fresh={["cell"]}
            inputLabel={t("dialog.phone")}
            kindLabel={t("dialog.phoneKind")}
            addLabel={t("dialog.addPhone")}
            type="tel"
          />

          <AddressRows addresses={addresses} onChange={setAddresses} />

          <BirthdayField key={opened} value={birthday} onChange={setBirthday} />

          <div className="space-y-1.5">
            <Label htmlFor="contact-company">{t("dialog.company")}</Label>
            <Input
              id="contact-company"
              value={company}
              onChange={(e) => setCompany(e.target.value)}
              placeholder={t("dialog.companyPlaceholder")}
            />
          </div>

          <div className="space-y-1.5">
            <Label htmlFor="contact-notes">{t("dialog.notes")}</Label>
            <textarea
              id="contact-notes"
              value={notes}
              onChange={(e) => setNotes(e.target.value)}
              placeholder={t("dialog.notesPlaceholder")}
              rows={3}
              className={fieldClass}
            />
          </div>

          {mode === "create" && books.length > 0 && (
            <div className="space-y-1.5">
              <Label htmlFor="contact-book">{t("dialog.saveIn")}</Label>
              <select
                id="contact-book"
                value={chosenBook}
                onChange={(e) => setBook(e.target.value)}
                className="h-9 w-full rounded-md border border-input bg-background px-3 text-sm text-foreground outline-none focus:border-ring focus:ring-[3px] focus:ring-ring/50 dark:bg-input/30"
              >
                {books.map((b) => (
                  <option key={b.id} value={String(b.id)}>
                    {`${b.name} (${b.account})`}
                  </option>
                ))}
                <option value="">{t("dialog.raveOnly")}</option>
              </select>
            </div>
          )}

          {!canSave && (
            <p className="text-xs text-muted-foreground" data-testid="contact-needs-one">
              {t("dialog.needsOne")}
            </p>
          )}

        </form>
    </Dialog>
  );
}

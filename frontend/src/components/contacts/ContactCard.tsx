"use client";

import { appLocale } from "@/lib/dateLocale";
import { Trash2, Building2, Mail, StickyNote, Clock, Tag, Users, Plus, Send, Pencil, Star, Cake, MapPin, Phone, Lock, GitMerge, Link2, Unlink, type LucideIcon } from "lucide-react";
import { toast } from "sonner";
import { createElement, useState, useRef, useEffect, useMemo } from "react";
import { AnimatePresence } from "framer-motion";
import { useComposeStore } from "@/stores/useComposeStore";
import { useContactBooks, useSetFavorite, useUpdateContact } from "@/hooks/useContacts";
import { ContactDialog } from "@/components/contacts/ContactDialog";
import { BookIcon, bookLabel, useBookTitle } from "@/components/contacts/ContactSource";
import { Button } from "@/components/ui/button";
import { Chip } from "@/components/ui/Chip";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import { createScaleFadeVariants } from "@/lib/motion/variants";
import { useUiStore } from "@/stores/useUiStore";
import type { Contact, ContactGroup, PostalAddress } from "@/types/contact";
import {
  useAddGroupMember,
  useRemoveGroupMember,
} from "@/hooks/useContactGroups";
import { useQuery } from "@tanstack/react-query";
import { apiGet } from "@/lib/api";
import { useTranslations } from "@/lib/i18n";
import { formatBirthday, kindIcon, kindText, postalLines } from "@/lib/contactKinds";
import { displayName, hasAddress } from "@/hooks/useAllContacts";
import { contactPhotoUrl } from "@/hooks/useContactPhotos";
import { PhotoFill } from "@/components/shared/PhotoFill";
import { SenderImageFill } from "@/components/mail/SenderAvatar";
import { ContactChatButton } from "@/components/contacts/ContactChatButton";
import { useSetPersonPrimary, useUnlinkPerson } from "@/hooks/useContactMerge";
import { errorMessage } from "@/lib/apiErrors";
import { BreakableAddress } from "@/components/shared/BreakableAddress";

/** The icon of an entry's kind (`plain`, the entry's own, when it has none). */
function KindIcon({ types, plain, className }: { types: string[] | undefined; plain: LucideIcon; className: string }) {
  // One of lucide's icons, chosen by kind (not a component made here).
  return createElement(kindIcon(types, plain), { className, "aria-hidden": true });
}

/** The kind of a phone number or address, in the same line of text after it
 * (so both share a baseline); nothing when it has none. */
function KindTag({ text }: { text: string }) {
  if (!text) return null;
  return <span className="ml-1.5 whitespace-nowrap text-xs text-muted-foreground/70">{text}</span>;
}

function formatDate(dateStr: string): string {
  try {
    return new Date(dateStr).toLocaleDateString(appLocale(), {
      year: "numeric",
      month: "short",
      day: "numeric",
    });
  } catch {
    return dateStr;
  }
}

/** A contact's photo URL, if it has one. */
export function photoOf(contact: Pick<Contact, "id" | "photo">): string | undefined {
  return contact.photo ? contactPhotoUrl(contact.id, contact.photo) : undefined;
}

function InitialsAvatar({
  name,
  email,
  size = "lg",
  photo,
}: {
  name: string;
  email: string;
  size?: "sm" | "lg";
  /** Its photo's URL: shown over the letter. */
  photo?: string;
}) {
  const letter = (name || email || "?").charAt(0).toUpperCase();

  // Deterministic color from the first character
  const colors = [
    "bg-blue-500",
    "bg-emerald-500",
    "bg-violet-500",
    "bg-amber-500",
    "bg-rose-500",
    "bg-cyan-500",
    "bg-pink-500",
    "bg-teal-500",
    "bg-orange-500",
    "bg-indigo-500",
  ];
  const colorIndex = (name || email || "?").charCodeAt(0) % colors.length;

  return (
    <div
      className={`relative flex shrink-0 items-center justify-center overflow-hidden rounded-full text-white font-semibold ${colors[colorIndex]} ${
        size === "lg" ? "size-14 text-xl" : "size-9 text-sm"
      }`}
    >
      {letter}
      {/* The contact's own photo, else the sender image (BIMI, Gravatar, site icon) as in the mail list. */}
      {/* A contact without an address has no sender image. */}
      {photo ? <PhotoFill src={photo} /> : email ? <SenderImageFill address={email} /> : null}
    </div>
  );
}

export { InitialsAvatar };

/** Digits of a phone number (with a leading +), to compare numbers however written. */
const numberKey = (v: string) => (v.trim().startsWith("+") ? "+" : "") + v.replace(/\D/g, "");

/**
 * One of the other contacts of a person (contacts of different address books linked as one): where
 * it is kept, and what it has that the contact shown has not; edited in its own book, or made the
 * one the person is shown as.
 */
function LinkedMember({ member, shown, personId }: { member: Contact; shown: Contact; personId: string }) {
  const t = useTranslations("contacts");
  const tk = useTranslations("contacts.kind");
  const { data: books } = useContactBooks(member.book_id != null);
  const book = member.book_id != null ? books?.find((b) => b.id === member.book_id) : undefined;
  const bookTitle = useBookTitle();
  const updateContact = useUpdateContact();
  const setPrimary = useSetPersonPrimary();
  const [editOpen, setEditOpen] = useState(false);
  const has = {
    emails: new Set([shown.email, ...(shown.emails ?? []).map((e) => e.value)].filter(Boolean).map((v) => v.toLowerCase())),
    phones: new Set((shown.phones ?? []).map((p) => numberKey(p.value))),
    addresses: new Set((shown.addresses ?? []).map((a) => postalLines(a).join("|"))),
  };
  const emails = [{ value: member.email, types: member.email_kind?.types ?? [], label: member.email_kind?.label }, ...(member.emails ?? [])].filter(
    (e) => e.value && !has.emails.has(e.value.toLowerCase()),
  );
  const phones = (member.phones ?? []).filter((p) => p.value.trim() && !has.phones.has(numberKey(p.value)));
  const addresses = (member.addresses ?? []).filter((a) => postalLines(a).length > 0 && !has.addresses.has(postalLines(a).join("|")));
  const differs = (a: string | undefined, b: string | undefined) => !!a?.trim() && a.trim() !== (b ?? "").trim();
  const row = "flex items-start gap-2 text-sm text-muted-foreground";
  return (
    <div data-testid="contact-linked-member" className="rounded-md border border-border/70 p-2.5">
      <div className="flex flex-wrap items-center gap-x-1.5 gap-y-1 text-xs">
        {book ? <BookIcon book={book} className="size-3.5 shrink-0" /> : <Tag className="size-3.5 shrink-0 text-muted-foreground" aria-hidden="true" />}
        <span className="min-w-0 break-words font-medium text-foreground/80" title={book ? bookTitle(book) : undefined}>
          {book ? bookLabel(book) : t("person.rave")}
        </span>
        {book && !book.can_write && (
          <span className="inline-flex items-center gap-0.5 rounded-full bg-muted px-1.5 py-px text-muted-foreground">
            <Lock className="size-2.5" aria-hidden="true" />
            {t("source.readOnly")}
          </span>
        )}
        <span className="ml-auto flex items-center gap-1">
          <Button variant="ghost" size="sm" className="h-6 px-1.5 text-xs" disabled={setPrimary.isPending} onClick={() => setPrimary.mutate({ person: personId, member: member.id }, { onError: (err) => toast.error(errorMessage(err)) })}>
            {t("person.showAs")}
          </Button>
          {(!book || book.can_write) && (
            <Button variant="ghost" size="icon-sm" className="size-6 text-muted-foreground" onClick={() => setEditOpen(true)} title={t("person.edit", { place: book ? bookLabel(book) : t("person.rave") })} aria-label={t("person.edit", { place: book ? bookLabel(book) : t("person.rave") })}>
              <Pencil className="size-3.5" />
            </Button>
          )}
        </span>
      </div>
      <div className="mt-1.5 space-y-1">
        {differs(member.name, shown.name) && <div className="text-sm font-medium text-foreground">{member.name}</div>}
        {emails.map((e) => (
          <div key={e.value} className={row}>
            <KindIcon types={e.types} plain={Mail} className="mt-0.5 size-4 shrink-0" />
            <span className="min-w-0">
              <a href={`mailto:${e.value}`} className="hover:underline"><BreakableAddress address={e.value} /></a>
              <KindTag text={kindText(e, tk)} />
            </span>
          </div>
        ))}
        {phones.map((p) => (
          <div key={p.value} className={row}>
            <KindIcon types={p.types} plain={Phone} className="mt-0.5 size-4 shrink-0" />
            <span className="min-w-0">
              <a href={`tel:${p.value.replace(/[^+\d]/g, "")}`} className="hover:underline" aria-label={t("card.call", { phone: p.value })}>
                {p.value}
              </a>
              <KindTag text={kindText(p, tk)} />
            </span>
          </div>
        ))}
        {addresses.map((a, i) => (
          <div key={i} className={row}>
            <KindIcon types={a.types} plain={MapPin} className="mt-0.5 size-4 shrink-0" />
            <span className="min-w-0 break-words">{postalLines(a).join(", ")}</span>
          </div>
        ))}
        {differs(member.birthday, shown.birthday) && (
          <div className={row}>
            <Cake className="mt-0.5 size-4 shrink-0" aria-hidden="true" />
            <span>{formatBirthday(member.birthday!, appLocale())}</span>
          </div>
        )}
        {differs(member.company, shown.company) && (
          <div className={row}>
            <Building2 className="mt-0.5 size-4 shrink-0" />
            <span className="truncate">{member.company}</span>
          </div>
        )}
        {differs(member.notes, shown.notes) && (
          <div className={row}>
            <StickyNote className="mt-0.5 size-4 shrink-0" />
            <span className="line-clamp-4">{member.notes}</span>
          </div>
        )}
      </div>
      <ContactDialog
        open={editOpen}
        onClose={() => setEditOpen(false)}
        onSubmit={(data) => updateContact.mutate({ id: member.id, source: member.source, ...data }, { onSuccess: () => setEditOpen(false) })}
        isPending={updateContact.isPending}
        mode="edit"
        initialEmail={member.email}
        initialName={member.name}
        initialCompany={member.company}
        initialNotes={member.notes}
        initialEmailKind={member.email_kind}
        initialPhones={member.phones}
        initialEmails={member.emails}
        initialBirthday={member.birthday}
        initialAddresses={member.addresses}
      />
    </div>
  );
}

/** The other contacts of a person, and Unlink. */
function LinkedContacts({ contact }: { contact: Contact }) {
  const t = useTranslations("contacts");
  const unlink = useUnlinkPerson();
  const linked = contact.linked ?? [];
  if (!contact.person || linked.length === 0) return null;
  const personId = contact.person.id;
  return (
    <div data-testid="contact-linked" className="space-y-2 border-t border-border pt-3">
      <div className="flex items-center gap-2 text-xs text-muted-foreground">
        <Link2 className="size-3.5 shrink-0" aria-hidden="true" />
        <span className="flex-1">{t("person.title", { count: linked.length })}</span>
        <Button
          variant="ghost"
          size="sm"
          className="h-6 gap-1 px-1.5 text-xs"
          disabled={unlink.isPending}
          title={t("person.unlinkHint")}
          onClick={() =>
            unlink.mutate(personId, {
              onSuccess: () => toast.success(t("person.unlinked")),
              onError: (err) => toast.error(errorMessage(err)),
            })
          }
        >
          <Unlink className="size-3.5" aria-hidden="true" />
          {t("person.unlink")}
        </Button>
      </div>
      {linked.map((m) => (
        <LinkedMember key={m.id} member={m} shown={contact} personId={personId} />
      ))}
    </div>
  );
}

/** Props for the ContactCard component. */
type ContactCardProps = {
  contact: Contact;
  onDelete: (id: string) => void;
  isDeleting: boolean;
  groups?: ContactGroup[];
  /** Merge with… (pick the contact to merge this one into). */
  onMergeWith?: (contact: Contact) => void;
};

export function ContactCard({
  contact,
  onDelete,
  isDeleting,
  groups = [],
  onMergeWith,
}: ContactCardProps) {
  const t = useTranslations("contacts");
  const tc = useTranslations("common");
  const tk = useTranslations("contacts.kind");
  const addMember = useAddGroupMember();
  const removeMember = useRemoveGroupMember();
  const [groupPickerOpen, setGroupPickerOpen] = useState(false);
  const groupPickerRef = useRef<HTMLDivElement>(null);
  const [deletePopoverOpen, setDeletePopoverOpen] = useState(false);
  const deletePopoverRef = useRef<HTMLDivElement>(null);
  const [editOpen, setEditOpen] = useState(false);
  const [optimisticFavorite, setOptimisticFavorite] = useState<boolean | null>(null);
  const isFavorite = optimisticFavorite ?? contact.is_favorite;
  const setFavorite = useSetFavorite();
  const updateContact = useUpdateContact();
  // The address book (and account) a contact is kept in, by name.
  const { data: books } = useContactBooks(contact.book_id != null);
  const book = contact.book_id != null ? books?.find((b) => b.id === contact.book_id) : undefined;
  const bookTitle = useBookTitle();
  const effectiveAnimationMode = useUiStore((s) => s.effectiveAnimationMode);
  const deletePopoverMotion = useMemo(() => createScaleFadeVariants(effectiveAnimationMode), [effectiveAnimationMode]);

  useEffect(() => {
    if (!groupPickerOpen) return;
    function handleClick(e: MouseEvent) {
      if (groupPickerRef.current && !groupPickerRef.current.contains(e.target as Node)) {
        setGroupPickerOpen(false);
      }
    }
    document.addEventListener("mousedown", handleClick);
    return () => document.removeEventListener("mousedown", handleClick);
  }, [groupPickerOpen]);

  useEffect(() => {
    if (!deletePopoverOpen) return;
    function handleClick(e: MouseEvent) {
      if (deletePopoverRef.current && !deletePopoverRef.current.contains(e.target as Node)) {
        setDeletePopoverOpen(false);
      }
    }
    document.addEventListener("mousedown", handleClick);
    return () => document.removeEventListener("mousedown", handleClick);
  }, [deletePopoverOpen]);

  // Fetch which groups this contact belongs to
  const { data: contactGroupsData } = useQuery({
    queryKey: ["contact-groups-for", contact.id],
    queryFn: async () => {
      // We don't have a direct endpoint, so derive from the groups list
      // by checking membership. For efficiency, we use the group members endpoint.
      // But since that's per-group, let's just use a simple approach:
      // check all groups' member lists. This is fine for small group counts.
      const membershipResults = await Promise.all(
        groups.map(async (g) => {
          try {
            const res = await apiGet<{ members: Contact[] }>(
              `/contact-groups/${g.id}/members`,
            );
            const isMember = res.members.some((m) => m.id === contact.id);
            return { groupId: g.id, isMember };
          } catch {
            return { groupId: g.id, isMember: false };
          }
        }),
      );
      return membershipResults;
    },
    enabled: groups.length > 0,
  });

  const memberGroupIds = new Set(
    contactGroupsData
      ?.filter((r) => r.isMember)
      .map((r) => r.groupId) ?? [],
  );

  const memberGroups = groups.filter((g) => memberGroupIds.has(g.id));
  const shown = displayName(contact);
  const canWrite = hasAddress(contact);
  // Without an address the first phone number goes where the address would
  // be, under the name (unless the name shown is that number).
  const leadPhone = !canWrite && contact.phones?.[0] && contact.phones[0].value.trim() !== shown ? contact.phones[0] : undefined;
  const phonesBelow = leadPhone ? (contact.phones ?? []).slice(1) : (contact.phones ?? []);
  // Entries of an address book's contact kept in Rave only (brought by contacts merged into it).
  const extra = contact.local_extra;
  const localEmail = (v: string) => !!extra?.emails?.some((e) => e.value.toLowerCase() === v.toLowerCase());
  const localPhone = (v: string) => !!extra?.phones?.some((e) => e.value === v);
  const localAddress = (a: PostalAddress) => !!extra?.addresses?.some((x) => JSON.stringify(x) === JSON.stringify(a));
  const localTag = (
    <span className="ml-1.5 rounded-full bg-muted px-1.5 py-px text-[0.7rem] text-muted-foreground" title={t("card.localOnlyHint")}>
      {t("card.localOnly")}
    </span>
  );
  const nonMemberGroups = groups.filter((g) => !memberGroupIds.has(g.id));

  return (
    <div className="rounded-lg border border-border bg-card p-6">
      <div className="flex items-start gap-4">
        <InitialsAvatar name={shown} email={contact.email} size="lg" photo={photoOf(contact)} />

        <div className="min-w-0 flex-1">
          {/* The name with the actions beside it, the address below it over the whole width. */}
          {/* In a narrow card the actions wrap below instead of squeezing the name. */}
          <div className="flex flex-wrap items-start justify-between gap-x-2 gap-y-1">
            {contact.name ? (
              <h2 className="line-clamp-2 min-w-0 flex-1 basis-40 pt-0.5 text-lg font-semibold text-foreground">{contact.name}</h2>
            ) : (
              <h2 className="min-w-0 flex-1 basis-40 pt-0.5 text-lg font-medium text-muted-foreground"><BreakableAddress address={shown} /></h2>
            )}
            <div className="-mr-2 flex max-w-full flex-wrap items-center gap-1">
              <Button
                variant="ghost"
                size="icon-sm"
                onClick={() => {
                  const next = !isFavorite;
                  setOptimisticFavorite(next);
                  setFavorite.mutate({ id: contact.id, is_favorite: next }, { onSettled: () => setOptimisticFavorite(null) });
                }}
                className={isFavorite ? "text-amber-400 hover:text-amber-500" : "text-muted-foreground hover:text-amber-400"}
                title={isFavorite ? t("card.removeFavorite") : t("card.addFavorite")}
                aria-label={isFavorite ? t("card.removeFavorite") : t("card.addFavorite")}
                aria-pressed={isFavorite}
              >
                <Star className={isFavorite ? "size-4 fill-current" : "size-4"} />
              </Button>
              <Button
                variant="ghost"
                size="icon-sm"
                onClick={() => setEditOpen(true)}
                className="text-muted-foreground"
                title={t("editContact")}
                aria-label={t("editContact")}
              >
                <Pencil className="size-4" />
              </Button>
              <ContactChatButton contactId={contact.id} />
              {onMergeWith && (
                <Button
                  variant="ghost"
                  size="icon-sm"
                  onClick={() => onMergeWith(contact)}
                  className="text-muted-foreground"
                  title={t("mergeWith.action")}
                  aria-label={t("mergeWith.action")}
                >
                  <GitMerge className="size-4" />
                </Button>
              )}
              {/* Nothing to write to without an address. */}
              {canWrite && (
                <Button
                  variant="ghost"
                  size="icon-sm"
                  onClick={() => {
                    useComposeStore.getState().openCompose();
                    useComposeStore.setState({ to: contact.name ? `${contact.name} <${contact.email}>` : contact.email });
                  }}
                  className="text-muted-foreground"
                  title={t("card.compose")}
                  aria-label={t("card.compose")}
                >
                  <Send className="size-4" />
                </Button>
              )}
              <div ref={deletePopoverRef} className="relative">
                <Button
                  variant="ghost"
                  size="icon-sm"
                  className="text-muted-foreground hover:text-destructive"
                  title={t("deleteContact")}
                  aria-label={t("deleteContact")}
                  onClick={() => setDeletePopoverOpen((v) => !v)}
                >
                  <Trash2 className="size-4" />
                </Button>
                <AnimatePresence>
                  {deletePopoverOpen && (
                    <AnimatedDiv
                      variants={deletePopoverMotion}
                      initial="initial"
                      animate="animate"
                      exit="exit"
                      className="absolute right-0 top-full z-20 mt-1 w-52 rounded-lg border border-border bg-background p-3 shadow-lg"
                    >
                      <p className="mb-3 text-sm font-medium text-foreground">{t("card.deleteConfirm")}</p>
                      <div className="flex justify-end gap-2">
                        <Button variant="outline" size="sm" onClick={() => setDeletePopoverOpen(false)}>
                          {tc("cancel")}
                        </Button>
                        <Button
                          variant="destructive"
                          size="sm"
                          disabled={isDeleting}
                          onClick={() => { onDelete(contact.id); setDeletePopoverOpen(false); }}
                        >
                          {tc("delete")}
                        </Button>
                      </div>
                    </AnimatedDiv>
                  )}
                </AnimatePresence>
              </div>
            </div>
          </div>
          {leadPhone && (
            <div className="mt-0.5 flex items-start gap-1.5 text-sm text-muted-foreground" data-testid="contact-lead-phone">
              <KindIcon types={leadPhone.types} plain={Phone} className="mt-[3px] size-3.5 shrink-0" />
              <span className="min-w-0">
                <a
                  href={`tel:${leadPhone.value.replace(/[^+\d]/g, "")}`}
                  className="font-medium text-foreground hover:underline"
                  aria-label={kindText(leadPhone, tk) ? t("card.callKind", { phone: leadPhone.value, kind: kindText(leadPhone, tk) }) : t("card.call", { phone: leadPhone.value })}
                >
                  {leadPhone.value}
                </a>
                <KindTag text={kindText(leadPhone, tk)} />
              </span>
            </div>
          )}
          {contact.name && canWrite && (
            <div className="mt-0.5 flex items-start gap-1.5 text-sm text-muted-foreground">
              <KindIcon types={contact.email_kind?.types} plain={Mail} className="mt-[3px] size-3.5 shrink-0" />
              <span className="min-w-0">
                <BreakableAddress address={contact.email} />
                <KindTag text={kindText(contact.email_kind, tk)} />
              </span>
            </div>
          )}
          {/* The address book (and account) it is kept in, near the top. */}
          {book && (
            <div className="mt-1.5 flex flex-wrap items-center gap-x-1.5 gap-y-0.5 text-xs" title={bookTitle(book)}>
              <BookIcon book={book} className="size-3.5 shrink-0" />
              <span data-testid="contact-source" className="min-w-0 break-words font-medium text-foreground/80">
                {bookLabel(book)}
              </span>
              {!book.can_write && (
                <span data-testid="contact-source-readonly" className="inline-flex items-center gap-0.5 rounded-full bg-muted px-1.5 py-px text-muted-foreground">
                  <Lock className="size-2.5" aria-hidden="true" />
                  {t("source.readOnly")}
                </span>
              )}
            </div>
          )}

          <div className="mt-4 space-y-2">
            {(contact.emails ?? []).map((e) => (
              <div key={e.value} className="flex items-start gap-2 text-sm text-muted-foreground">
                <KindIcon types={e.types} plain={Mail} className="mt-0.5 size-4 shrink-0" />
                <span className="min-w-0">
                  <a href={`mailto:${e.value}`} className="hover:underline">
                    <BreakableAddress address={e.value} />
                  </a>
                  <KindTag text={kindText(e, tk)} />
                  {localEmail(e.value) && localTag}
                </span>
              </div>
            ))}

            {phonesBelow.map((p) => {
              const kind = kindText(p, tk);
              return (
                <div key={p.value} className="flex items-start gap-2 text-sm text-muted-foreground">
                  <KindIcon types={p.types} plain={Phone} className="mt-0.5 size-4 shrink-0" />
                  <span className="min-w-0">
                    <a
                      href={`tel:${p.value.replace(/[^+\d]/g, "")}`}
                      className="hover:underline"
                      aria-label={kind ? t("card.callKind", { phone: p.value, kind }) : t("card.call", { phone: p.value })}
                    >
                      {p.value}
                    </a>
                    <KindTag text={kind} />
                    {localPhone(p.value) && localTag}
                  </span>
                </div>
              );
            })}

            {(contact.addresses ?? []).map((a, i) => {
              const lines = postalLines(a);
              if (lines.length === 0) return null;
              return (
                <div key={i} className="flex items-start gap-2 text-sm text-muted-foreground" data-testid="contact-address">
                  <KindIcon types={a.types} plain={MapPin} className="mt-0.5 size-4 shrink-0" />
                  <span className="min-w-0 break-words">
                    {lines[0]}
                    <KindTag text={kindText(a, tk)} />
                    {localAddress(a) && localTag}
                    {lines.slice(1).map((l, j) => (
                      <span key={j} className="block">
                        {l}
                      </span>
                    ))}
                  </span>
                </div>
              );
            })}

            {contact.birthday && (
              <div className="flex items-center gap-2 text-sm text-muted-foreground" title={t("dialog.birthday")}>
                <Cake className="size-4 shrink-0" aria-hidden="true" />
                <span data-testid="contact-birthday">{formatBirthday(contact.birthday, appLocale())}</span>
              </div>
            )}

            {contact.company && (
              <div className="flex items-center gap-2 text-sm text-muted-foreground">
                <Building2 className="size-4 shrink-0" />
                <span className="truncate">{contact.company}</span>
              </div>
            )}

            {contact.notes && (
              <div className="flex items-start gap-2 text-sm text-muted-foreground">
                <StickyNote className="size-4 shrink-0 mt-0.5" />
                <span className="line-clamp-4">{contact.notes}</span>
              </div>
            )}

            {/* Contacts of other address books linked with this one as one person. */}
            <LinkedContacts contact={contact} />

            {/* Groups section */}
            {groups.length > 0 && (
              <div className="flex items-start gap-2 text-sm text-muted-foreground">
                <Users className="size-4 shrink-0 mt-0.5" aria-label={t("card.groups")} />
                <div className="flex flex-wrap gap-1">
                  {memberGroups.map((g) => (
                    <Chip
                      key={g.id}
                      onRemove={() => removeMember.mutate({ groupId: g.id, contactId: contact.id })}
                    >
                      <span className="max-w-[120px] truncate">{g.name}</span>
                    </Chip>
                  ))}
                  {nonMemberGroups.length > 0 && (
                    <div ref={groupPickerRef} className="relative">
                      <Chip
                        variant="outline"
                        icon={<Plus className="size-3" />}
                        onClick={() => setGroupPickerOpen((v) => !v)}
                      >
                        {t("card.addToGroup")}
                      </Chip>
                      {groupPickerOpen && (
                        <div className="absolute left-0 top-full z-10 mt-1 min-w-[140px] max-w-[200px] rounded-md border border-border bg-popover p-1 shadow-md">
                          {nonMemberGroups.map((g) => (
                            <button
                              key={g.id}
                              type="button"
                              onClick={() => {
                                addMember.mutate({ groupId: g.id, contactId: contact.id });
                                setGroupPickerOpen(false);
                              }}
                              className="flex w-full items-center gap-2 rounded-sm px-2 py-1 text-xs text-foreground hover:bg-accent"
                            >
                              <span className="truncate">{g.name}</span>
                            </button>
                          ))}
                        </div>
                      )}
                    </div>
                  )}
                </div>
              </div>
            )}

            <div className="space-y-1 text-xs text-muted-foreground/70">
              <div className="flex flex-wrap items-center gap-x-4 gap-y-1">
                <div className="flex items-center gap-1">
                  <Clock className="size-3" />
                  <span>{t("card.created", { date: formatDate(contact.created_at) })}</span>
                </div>
                {contact.last_contacted && (
                  <span>{t("card.lastContacted", { date: formatDate(contact.last_contacted) })}</span>
                )}
                {contact.contact_count > 0 && (
                  <span>{t("card.interactions", { count: contact.contact_count })}</span>
                )}
              </div>
              {/* How Rave's own contacts came (a book's is shown under the name). */}
              {!book && (
                <div className="flex items-start gap-1">
                  <Tag className="mt-0.5 size-3 shrink-0" />
                  <span data-testid="contact-source" className="min-w-0 break-words">
                    {t("card.source", { source: contact.source })}
                  </span>
                </div>
              )}
            </div>
          </div>
        </div>
      </div>

      <ContactDialog
        open={editOpen}
        onClose={() => setEditOpen(false)}
        onSubmit={(data) => {
          updateContact.mutate(
            { id: contact.id, source: contact.source, ...data },
            { onSuccess: () => setEditOpen(false) },
          );
        }}
        isPending={updateContact.isPending}
        mode="edit"
        initialEmail={contact.email}
        initialName={contact.name}
        initialCompany={contact.company}
        initialNotes={contact.notes}
        initialEmailKind={contact.email_kind}
        initialPhones={contact.phones}
        initialEmails={contact.emails}
        initialBirthday={contact.birthday}
        initialAddresses={contact.addresses}
      />
    </div>
  );
}

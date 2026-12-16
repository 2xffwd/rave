"use client";

import { useState, useCallback, useId, useMemo, useRef, useEffect } from "react";
import {
  Search,
  UserPlus,
  Users,
  Loader2,
  FolderPlus,
  Upload,
  Pencil,
  Trash2,
  ChevronLeft,
  Star,
  X,
  GitMerge,
} from "lucide-react";
import { useIsMobile } from "@/hooks/useIsMobile";
import { useWindowPlace } from "@/hooks/useDocumentTitle";
import { useVirtualizer } from "@tanstack/react-virtual";
import { INDEX_LETTERS, collapsePeople, displayName, indexContacts, personMembers, secondLine, useAllContacts } from "@/hooks/useAllContacts";
import { LetterBubble, LetterRail } from "@/components/contacts/LetterRail";
import { ContactMasonry } from "@/components/contacts/ContactMasonry";
import { DemoLocked, LOCKED_CLASS } from "@/components/shared/DemoLocked";
import { Button } from "@/components/ui/button";
import { Chip } from "@/components/ui/Chip";
import {
  useCreateContact,
  useDeleteContact,
  useImportContacts,
  useContactBooks,
} from "@/hooks/useContacts";
import { BookIcon, SourceBadge, bookLabel, useBookTitle } from "@/components/contacts/ContactSource";
import {
  useContactGroups,
  useCreateGroup,
  useDeleteGroup,
  useUpdateGroup,
  useGroupsMembers,
} from "@/hooks/useContactGroups";
import { NO_NETWORK, useContactNetworks } from "@/hooks/useContactNetworks";
import { useContactFilterHelp } from "@/components/contacts/ContactFilterHelp";
import { NetworkIcon } from "@/components/chat/NetworkIcon";
import { useViewActions } from "@/lib/crossView";
import { networkName } from "@/lib/chat";
import {
  applyContactFilter,
  groupsNeeded,
  readContactChip,
  sameChip,
  storeContactChip,
  type ContactChip,
  type ContactFilterContext,
} from "@/lib/contactFilter";
import { ContactCard, InitialsAvatar, photoOf } from "@/components/contacts/ContactCard";
import { ContactDialog } from "@/components/contacts/ContactDialog";
import { GroupDialog } from "@/components/contacts/GroupDialog";
import { DuplicatesView } from "@/components/contacts/DuplicatesView";
import { ContactMenu, ManualMerge, MergeWithPicker, isCard } from "@/components/contacts/ManualMerge";
import { useDuplicateCount } from "@/hooks/useContactMerge";
import { useUiStore } from "@/stores/useUiStore";
import { createFadeSlideVariants } from "@/lib/motion/variants";
import { AnimatedDiv } from "@/lib/motion/AnimatedDiv";
import type { Contact, ContactBook } from "@/types/contact";
import { useTranslations } from "@/lib/i18n";
import { useServerCapability } from "@/hooks/usePgp";
import { TabDrawer } from "@/components/shared/TabDrawer";
import { AddFab } from "@/components/shared/AddFab";
import { SharedContactsDialog } from "@/components/contacts/SharedContactsDialog";
import { CsvMappingDialog, ExportMenu } from "@/components/contacts/ContactsImportExport";
import { errorMessage } from "@/lib/apiErrors";
import type { CsvMapping, CsvMappingNeeded } from "@/types/contact";

export function ContactsPanel() {
  const t = useTranslations("contacts");
  const tc = useTranslations("common");
  const ts = useTranslations("search");
  // "Show all in Contacts" from global search starts the search with its query.
  const seed = useUiStore((s) => s.searchSeed);
  const [search, setSearch] = useState(() => (seed?.view === "contacts" ? seed.query : ""));
  const [seenSeed, setSeenSeed] = useState(seed);
  if (seed !== seenSeed) {
    setSeenSeed(seed);
    if (seed?.view === "contacts") setSearch(seed.query);
  }
  useEffect(() => {
    if (seed?.view === "contacts") useUiStore.getState().setSearchSeed(null);
  }, [seed]);
  const searchRef = useRef<HTMLInputElement>(null);
  const [dialogOpen, setDialogOpen] = useState(false);
  const [groupDialogOpen, setGroupDialogOpen] = useState(false);
  const [editingGroup, setEditingGroup] = useState<{
    id: string;
    name: string;
  } | null>(null);
  // The open contact is in the store (and the URL), so Back returns to the list.
  const contactId = useUiStore((s) => s.contactId);
  const setContact = useUiStore((s) => s.setContact);
  const fileInputRef = useRef<HTMLInputElement>(null);
  const effectiveAnimationMode = useUiStore((s) => s.effectiveAnimationMode);
  const panelTransition = useMemo(() => createFadeSlideVariants(effectiveAnimationMode, "x"), [effectiveAnimationMode]);
  const isMobile = useIsMobile();

  const { data: everyone, isLoading, error } = useAllContacts();
  const createContact = useCreateContact();
  const deleteContact = useDeleteContact();
  const importContacts = useImportContacts();

  const { data: groupsData } = useContactGroups();
  const groups = useMemo(() => groupsData?.groups ?? [], [groupsData]);
  const createGroup = useCreateGroup();
  const updateGroup = useUpdateGroup();
  const deleteGroup = useDeleteGroup();
  const { data: booksData } = useContactBooks();
  const books = useMemo(() => booksData ?? [], [booksData]);
  const bookById = useMemo(() => new Map<number, ContactBook>(books.map((b) => [b.id, b])), [books]);
  const bookTitle = useBookTitle();
  const networksOf = useContactNetworks();

  // Sorted and indexed once per load; the chip and the search only filter.
  // Contacts linked as one person are listed once.
  const indexed = useMemo(() => indexContacts(collapsePeople(everyone ?? [])), [everyone]);
  const totalCount = indexed.length;
  // A person's other contacts lead to the contact it is shown as.
  const byId = useMemo(() => new Map(indexed.flatMap((r) => personMembers(r.contact).map((m) => [m.id, r.contact] as const))), [indexed]);
  // What the chips count: the starred, each source (Rave's own under "rave",
  // each book under its id) and each chat network.
  const counts = useMemo(() => {
    let favorites = 0;
    const sources = new Map<number | "rave", number>();
    const networks = new Map<string, number>();
    for (const r of indexed) {
      // A person counts once under each place and network of its contacts.
      const all = personMembers(r.contact);
      if (all.some((m) => m.is_favorite)) favorites++;
      for (const k of new Set(all.map((m) => m.book_id ?? ("rave" as const)))) sources.set(k, (sources.get(k) ?? 0) + 1);
      for (const n of new Set(all.flatMap((m) => [...(networksOf.get(m.id) ?? [])]))) {
        if (n !== NO_NETWORK) networks.set(n, (networks.get(n) ?? 0) + 1);
      }
    }
    return { favorites, sources, networks };
  }, [indexed, networksOf]);
  // Networks by name, plain Matrix last (as chat's chips).
  const networks = useMemo(
    () => [...counts.networks.keys()].sort((a, b) => (a === "matrix" ? 1 : b === "matrix" ? -1 : networkName(a).localeCompare(networkName(b)))),
    [counts.networks],
  );

  // One chip over the list (All, Favourites, a source, a network, a group),
  // remembered on this device; one that is no longer offered (a book or group
  // gone, nobody starred or linked on that network) shows everyone.
  const [storedChip, setStoredChip] = useState<ContactChip>(readContactChip);
  const chooseChip = useCallback((next: ContactChip) => {
    setStoredChip(next);
    storeContactChip(next);
  }, []);
  const chip: ContactChip = useMemo(() => {
    const c = storedChip;
    if (c === "all") return c;
    if (c === "favorites") return everyone && counts.favorites === 0 ? "all" : c;
    if ("source" in c) {
      if (!booksData) return c;
      if (books.length === 0) return "all";
      return c.source === "rave" || books.some((b) => b.id === c.source) ? c : "all";
    }
    if ("network" in c) return everyone && !counts.networks.has(c.network) ? "all" : c;
    return groupsData && !groups.some((g) => g.id === c.group) ? "all" : c;
  }, [storedChip, everyone, counts, booksData, books, groupsData, groups]);
  /** A chip's click: it, or All when it is the one chosen. */
  const toggleChip = (c: ContactChip) => chooseChip(sameChip(chip, c) ? "all" : c);
  const activeGroupId = typeof chip === "object" && "group" in chip ? chip.group : null;
  // The window title names the chosen list (a group, an address book, a network, Favourites).
  const chipBook = typeof chip === "object" && "source" in chip ? books.find((b) => b.id === chip.source) : undefined;
  useWindowPlace(
    "contacts",
    chip === "all"
      ? null
      : chip === "favorites"
        ? t("favorites")
        : "group" in chip
          ? groups.find((g) => g.id === chip.group)?.name
          : "network" in chip
            ? networkName(chip.network)
            : chip.source === "rave"
              ? "Rave"
              : chipBook && bookLabel(chipBook),
  );

  const members = useGroupsMembers(useMemo(() => groupsNeeded(chip, search, groups), [chip, search, groups]));
  // A group chosen whose members have not come yet: a spinner, not "no contacts in this group".
  const membersLoading = activeGroupId !== null && !members.has(activeGroupId);
  const filterContext: ContactFilterContext = useMemo(() => ({ books, groups, networks: networksOf, members }), [books, groups, networksOf, members]);
  const rows = useMemo(() => applyContactFilter(indexed, chip, search, filterContext), [indexed, chip, search, filterContext]);
  // The search help: an operator clicked goes after what is typed.
  const insertFilter = useCallback((example: string) => {
    setSearch((q) => (q.trim() ? `${q.trimEnd()} ${example}` : example));
    searchRef.current?.focus();
  }, []);
  const filterHelp = useContactFilterHelp({ onInsert: insertFilter, chat: networks.length > 0, id: useId() });
  const contacts = useMemo(() => rows.map((r) => r.contact), [rows]);
  const letterOf = useMemo(() => rows.map((r) => r.letter), [rows]);

  // The selected contact from the live data (a linked person's other contact
  // leads to the one it is shown as), so edits show without selecting it
  // again; gone once it is deleted (here or in its address book). It stays
  // selected while a search or group hides it.
  const liveSelectedContact = useMemo(() => (contactId ? (byId.get(contactId) ?? null) : null), [byId, contactId]);

  // The list: virtual rows, an index letter per row, the A–Ö rail.
  const listRef = useRef<HTMLDivElement>(null);
  const presentLetters = useMemo(() => new Set(letterOf), [letterOf]);
  const firstIndexOf = useMemo(() => {
    const m = new Map<string, number>();
    letterOf.forEach((l, i) => { if (!m.has(l)) m.set(l, i); });
    return m;
  }, [letterOf]);
  // eslint-disable-next-line react-hooks/incompatible-library -- useVirtualizer is designed for this usage
  const virtualizer = useVirtualizer({
    count: contacts.length,
    getScrollElement: () => listRef.current,
    estimateSize: () => 56,
    overscan: 8,
  });
  // A new search or group starts at the top of its list.
  useEffect(() => {
    listRef.current?.scrollTo?.({ top: 0 });
  }, [search, chip]);
  const [bubble, setBubble] = useState<string | null>(null);
  const bubbleTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const flash = useCallback((l: string) => {
    setBubble(l);
    if (bubbleTimer.current) clearTimeout(bubbleTimer.current);
    bubbleTimer.current = setTimeout(() => setBubble(null), 700);
  }, []);
  const jumpTo = useCallback(
    (l: string) => {
      const i = firstIndexOf.get(l);
      if (i === undefined) return;
      virtualizer.scrollToIndex(i, { align: "start" });
      flash(l);
    },
    [firstIndexOf, virtualizer, flash],
  );
  // The letter at the top while scrolling fast.
  const lastScroll = useRef({ top: 0, t: 0 });
  useEffect(() => {
    const el = listRef.current;
    if (!el) return;
    const onScroll = () => {
      const now = performance.now();
      const speed = Math.abs(el.scrollTop - lastScroll.current.top) / Math.max(1, now - lastScroll.current.t);
      lastScroll.current = { top: el.scrollTop, t: now };
      if (speed > 2) {
        const first = virtualizer.getVirtualItems().find((v) => v.end > el.scrollTop);
        if (first) flash(letterOf[first.index]);
      }
    };
    el.addEventListener("scroll", onScroll, { passive: true });
    return () => el.removeEventListener("scroll", onScroll);
  }, [virtualizer, letterOf, flash]);
  // The cards on the right start at the list's first row in view.
  const topIndex = virtualizer.range?.startIndex ?? 0;
  const topLetter = letterOf[topIndex] ?? null;

  const handleCreate = useCallback(
    (formData: {
      name: string;
      email: string;
      company?: string;
      notes?: string;
    }) => {
      createContact.mutate(
        { ...formData },
        {
          onSuccess: () => {
            setDialogOpen(false);
          },
        },
      );
    },
    [createContact],
  );

  // New contact from the command palette, from any view (lib/crossView).
  useViewActions({ "contacts.new": () => setDialogOpen(true) });

  const handleDelete = useCallback(
    (id: string) => {
      deleteContact.mutate(id, {
        onSuccess: () => {
          const open = useUiStore.getState().contactId;
          if (open && byId.get(open)?.id === byId.get(id)?.id) setContact(null);
        },
      });
    },
    [deleteContact, byId, setContact],
  );

  const handleCreateGroup = useCallback(
    (name: string) => {
      createGroup.mutate(name, {
        onSuccess: () => setGroupDialogOpen(false),
      });
    },
    [createGroup],
  );

  const handleUpdateGroup = useCallback(
    (name: string) => {
      if (!editingGroup) return;
      updateGroup.mutate(
        { id: editingGroup.id, name },
        {
          onSuccess: () => setEditingGroup(null),
        },
      );
    },
    [updateGroup, editingGroup],
  );

  // The public demo refuses imports: the button is shown disabled with why.
  const demo = useServerCapability("demo", false);
  const handleImport = useCallback(() => {
    fileInputRef.current?.click();
  }, []);

  // A CSV file of a layout Rave does not know: the mapping step, then the
  // same file again with the mapping chosen.
  const [csvMapping, setCsvMapping] = useState<{ file: File; needed: CsvMappingNeeded } | null>(null);
  const handleFileChange = useCallback(
    (e: React.ChangeEvent<HTMLInputElement>) => {
      const file = e.target.files?.[0];
      if (file) {
        importContacts.mutate(
          { file },
          {
            onSuccess: (r) => {
              if ("needs_mapping" in r) setCsvMapping({ file, needed: r });
            },
          },
        );
        e.target.value = "";
      }
    },
    [importContacts],
  );
  const importMapped = useCallback(
    (mapping: CsvMapping) => {
      if (!csvMapping) return;
      importContacts.mutate({ file: csvMapping.file, mapping }, { onSuccess: () => setCsvMapping(null) });
    },
    [importContacts, csvMapping],
  );

  // Contacts → Duplicates: shown in place of the list and the cards.
  const [showDuplicates, setShowDuplicates] = useState(false);

  // Merging two contacts the user chose: one dragged onto another in the
  // list (that one kept), or Merge with… in a contact's menu (right-click,
  // press and hold, the card's button) and the contact picked.
  const [mergePair, setMergePair] = useState<{ survivor: string; other: string } | null>(null);
  const [pickFor, setPickFor] = useState<Contact | null>(null);
  const [menu, setMenu] = useState<{ contact: Contact; x: number; y: number } | null>(null);
  const [dragId, setDragId] = useState<string | null>(null);
  const [dropId, setDropId] = useState<string | null>(null);
  // Dragging an address book's contact: another of the same book is no target (said why on it).
  const [dragBook, setDragBook] = useState<number | null>(null);
  const sameBook = (c: Contact) => dragBook !== null && c.book_id === dragBook;
  const [blockedId, setBlockedId] = useState<string | null>(null);
  const pressTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const pressed = useRef(false);
  const endDrag = useCallback(() => {
    setDragId(null);
    setDropId(null);
    setBlockedId(null);
  }, []);
  const cancelPress = useCallback(() => {
    if (pressTimer.current) clearTimeout(pressTimer.current);
    pressTimer.current = null;
  }, []);
  useEffect(() => {
    if (!dragId) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") endDrag();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [dragId, endDrag]);
  const closeMerge = useCallback(() => setMergePair(null), []);
  const closePicker = useCallback(() => setPickFor(null), []);
  const closeMenu = useCallback(() => setMenu(null), []);
  const { data: dupCount } = useDuplicateCount();
  const duplicates = (dupCount?.likely ?? 0) + (dupCount?.possible ?? 0) + (dupCount?.chat ?? 0);

  const sharedOpen = useUiStore((s) => s.sharedContacts !== null);
  const showList = !isMobile || !liveSelectedContact;
  const showDetail = !isMobile || !!liveSelectedContact;

  return (
    <AnimatedDiv
      data-testid="contacts-panel-transition"
      variants={panelTransition}
      initial={panelTransition.initial}
      animate={panelTransition.animate}
      exit={panelTransition.exit}
      className="flex h-full min-w-0 flex-1"
    >
      {showDuplicates && <DuplicatesView onBack={() => setShowDuplicates(false)} />}
      {mergePair && <ManualMerge key={`${mergePair.survivor}|${mergePair.other}`} survivor={mergePair.survivor} other={mergePair.other} onClose={closeMerge} />}
      {pickFor && (
        <MergeWithPicker
          contact={pickFor}
          onPick={(other) => {
            setPickFor(null);
            // The contact whose menu it was goes into the one picked (as if dragged onto it).
            setMergePair({ survivor: other.id, other: pickFor.id });
          }}
          onClose={closePicker}
        />
      )}
      {menu && <ContactMenu contact={menu.contact} x={menu.x} y={menu.y} onMergeWith={() => setPickFor(menu.contact)} onClose={closeMenu} />}

      {/* Contact list */}
      {!showDuplicates && showList && <div className="flex w-full shrink-0 flex-col border-r border-border md:w-[360px] md:shrink-0">
        {/* Header */}
        {/* A container: the buttons' labels show only where the title still fits beside them. */}
        <div className="@container/contacts-header flex items-center justify-between gap-2 border-b border-border px-4 py-3" data-testid="contacts-header">
          <div className="flex min-w-0 items-center gap-2">
            {/* Where the nav rail is hidden the ☰ takes the icon's place. */}
            <TabDrawer title={t("title")} className="-my-2 -ml-3" />
            {/* The icon only where the header has room beside New contact. */}
            <Users className="hidden size-5 shrink-0 text-primary 2xl:block" />
            <h1 className="truncate text-base font-semibold text-foreground">{t("title")}</h1>
          </div>
          <div className="flex shrink-0 items-center gap-1">
            {duplicates > 0 && (
              <Button
                variant="ghost"
                size="icon-sm"
                onClick={() => setShowDuplicates(true)}
                title={t("duplicates.button", { count: duplicates })}
                aria-label={t("duplicates.button", { count: duplicates })}
                className="relative"
              >
                <GitMerge className="size-4" />
                <span aria-hidden="true" className="absolute -right-0.5 -top-0.5 min-w-4 rounded-full bg-primary px-1 text-[10px] font-semibold leading-4 text-primary-foreground">
                  {duplicates > 99 ? "99+" : duplicates}
                </span>
              </Button>
            )}
            {demo ? (
              <DemoLocked reason="lockedUploads" note="popover" align="start">
                {(locked) => (
                  <Button variant="ghost" size="icon-sm" aria-label={t("importFile")} className={LOCKED_CLASS} {...locked}>
                    <Upload className="size-4" />
                  </Button>
                )}
              </DemoLocked>
            ) : (
              <Button
                variant="ghost"
                size="icon-sm"
                onClick={handleImport}
                title={t("importFile")}
                aria-label={t("importFile")}
                disabled={importContacts.isPending}
              >
                <Upload className="size-4" />
              </Button>
            )}
            <ExportMenu group={groups.find((g) => g.id === activeGroupId)} />
            <Button
              variant="ghost"
              size="icon-sm"
              onClick={() => setGroupDialogOpen(true)}
              title={t("newGroup")}
              aria-label={t("newGroup")}
            >
              <FolderPlus className="size-4" />
            </Button>
            {/* Phones: the round ＋ at the bottom instead. */}
            {!isMobile && (
              // In the list column (360 px) the title goes first: the icon
              // alone, named by its tooltip; the label where there is room.
              <Button
                size="sm"
                onClick={() => setDialogOpen(true)}
                className="w-8 has-[>svg]:px-0 @[26rem]/contacts-header:w-auto @[26rem]/contacts-header:has-[>svg]:px-2.5"
                title={t("newContact")}
                aria-label={t("newContact")}
                data-testid="contacts-new"
              >
                <UserPlus className="size-4" />
                <span className="hidden @[26rem]/contacts-header:inline" data-testid="contacts-new-label">{t("newContact")}</span>
              </Button>
            )}
          </div>
        </div>

        {/* Hidden file input for import */}
        <input
          ref={fileInputRef}
          type="file"
          accept=".vcf,.vcard,text/vcard,.csv,text/csv"
          className="hidden"
          onChange={handleFileChange}
        />

        {/* Import status */}
        {csvMapping && (
          <CsvMappingDialog
            needed={csvMapping.needed}
            fileName={csvMapping.file.name}
            pending={importContacts.isPending}
            onImport={importMapped}
            onClose={() => setCsvMapping(null)}
          />
        )}
        {importContacts.isError && (
          <div role="alert" className="border-b border-border bg-destructive/10 px-4 py-2 text-xs text-destructive">
            {t("importFailed", { error: errorMessage(importContacts.error) })}
          </div>
        )}
        {importContacts.isSuccess && !("needs_mapping" in importContacts.data) && (
          <div className="border-b border-border bg-emerald-500/10 px-4 py-2 text-xs text-emerald-600 dark:text-emerald-400">
            {t("imported", {
              created: importContacts.data.created,
              updated: importContacts.data.updated,
              skipped: importContacts.data.skipped,
            })}
          </div>
        )}

        {/* The filter: one chip of All, Favourites (while any are starred), the
            sources (with address books), the chat networks (of linked people)
            and the groups. One line that scrolls sideways (the mouse wheel scrolls it too). */}
        {(books.length > 0 || counts.favorites > 0 || networks.length > 0 || groups.length > 0) && (
          <div
            role="group"
            aria-label={t("filters")}
            data-testid="contacts-filter"
            className="flex items-center gap-1 overflow-x-auto border-b border-border px-3 py-2 [scrollbar-width:thin] max-md:[scrollbar-width:none] [&>*]:shrink-0"
            onWheel={(e) => {
              if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) e.currentTarget.scrollLeft += e.deltaY;
            }}
          >
            <Chip variant="muted" onClick={() => chooseChip("all")} active={chip === "all"}>
              {totalCount > 0 ? t.rich("allCount", { count: totalCount, dim: (c) => <span className="opacity-60">{c}</span> }) : tc("all")}
            </Chip>
            {counts.favorites > 0 && (
              <Chip
                variant="muted"
                onClick={() => toggleChip("favorites")}
                active={chip === "favorites"}
                icon={<Star className={chip === "favorites" ? "size-3 shrink-0 fill-current" : "size-3 shrink-0 fill-amber-400 text-amber-400"} aria-hidden="true" />}
              >
                {t.rich("favoritesCount", { count: counts.favorites, dim: (c) => <span className="opacity-60">{c}</span> })}
              </Chip>
            )}
            {books.length > 0 && (
              <>
                <Chip variant="muted" onClick={() => toggleChip({ source: "rave" })} active={sameChip(chip, { source: "rave" })}>
                  <span title={t("source.raveHint")}>Rave</span>
                  <span className="opacity-60 shrink-0">({counts.sources.get("rave") ?? 0})</span>
                </Chip>
                {books.map((b) => (
                  <Chip
                    key={b.id}
                    variant="muted"
                    onClick={() => toggleChip({ source: b.id })}
                    active={sameChip(chip, { source: b.id })}
                    icon={<BookIcon book={b} className="size-3 text-current" />}
                  >
                    <span className="max-w-[160px] truncate" title={bookTitle(b)}>{bookLabel(b)}</span>
                    <span className="opacity-60 shrink-0">({counts.sources.get(b.id) ?? 0})</span>
                  </Chip>
                ))}
              </>
            )}
            {networks.map((n) => (
              <Chip
                key={n}
                variant="muted"
                onClick={() => toggleChip({ network: n })}
                active={sameChip(chip, { network: n })}
                icon={<NetworkIcon network={n} className="size-3.5" />}
              >
                <span title={t("networkHint", { network: networkName(n) })}>{networkName(n)}</span>
                <span className="opacity-60 shrink-0">({counts.networks.get(n) ?? 0})</span>
              </Chip>
            ))}
            {groups.map((g) => (
              <div key={g.id} className="group relative flex items-center">
                <Chip variant="muted" onClick={() => toggleChip({ group: g.id })} active={activeGroupId === g.id}>
                  <span className="max-w-[120px] truncate">{g.name}</span>
                  <span className="opacity-60 shrink-0">({g.member_count})</span>
                </Chip>
                <div className="ml-0.5 hidden items-center gap-0.5 group-hover:flex">
                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      setEditingGroup({ id: g.id, name: g.name });
                    }}
                    className="rounded p-0.5 text-muted-foreground hover:text-foreground"
                    title={t("renameGroup")}
                    aria-label={t("renameGroup")}
                  >
                    <Pencil className="size-3" />
                  </button>
                  <button
                    type="button"
                    onClick={(e) => {
                      e.stopPropagation();
                      if (activeGroupId === g.id) chooseChip("all");
                      deleteGroup.mutate(g.id);
                    }}
                    className="rounded p-0.5 text-muted-foreground hover:text-destructive"
                    title={t("deleteGroup")}
                    aria-label={t("deleteGroup")}
                  >
                    <Trash2 className="size-3" />
                  </button>
                </div>
              </div>
            ))}
          </div>
        )}

        {/* Search */}
        <div className="border-b border-border px-3 py-2">
          <div className="relative">
            <Search className="pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" />
            <input
              ref={searchRef}
              type="text"
              placeholder={t("searchPlaceholder")}
              aria-label={t("searchPlaceholder")}
              value={search}
              onChange={(e) => setSearch(e.target.value)}
              onKeyDown={(e) => {
                // Escape clears the search; handled here so the app's Escape shortcut does not run too.
                if (e.key === "Escape" && search) {
                  e.preventDefault();
                  e.stopPropagation();
                  setSearch("");
                }
              }}
              className="h-8 w-full rounded-md border border-input bg-transparent pl-8 pr-14 text-sm placeholder:text-muted-foreground focus-visible:border-ring focus-visible:ring-ring/50 focus-visible:ring-[3px] outline-none dark:bg-input/30"
            />
            <div className="absolute right-2.5 top-1/2 flex -translate-y-1/2 items-center gap-1.5">
              {search && (
                <button
                  type="button"
                  onClick={() => {
                    setSearch("");
                    searchRef.current?.focus();
                  }}
                  aria-label={ts("clear")}
                  title={ts("clear")}
                  className="touch-expand flex size-4 items-center justify-center rounded-sm text-muted-foreground hover:text-foreground"
                >
                  <X className="size-3.5" />
                </button>
              )}
              {filterHelp.helpButton}
            </div>
            {filterHelp.panel}
          </div>
        </div>

        {/* Contact list */}
        <div className="relative min-h-0 flex-1">
        {contacts.length > 0 && <LetterRail letters={INDEX_LETTERS} present={presentLetters} onLetter={jumpTo} />}
        <LetterBubble letter={bubble} />
        {topLetter && contacts.length > 0 && (
          <div aria-hidden="true" className="pointer-events-none absolute left-0 right-5 top-0 z-10 bg-muted/90 px-4 py-1 text-xs font-semibold text-muted-foreground backdrop-blur-sm">
            {topLetter}
          </div>
        )}
        <div ref={listRef} data-testid="contacts-list" className="h-full overflow-y-auto">
          {(isLoading || membersLoading) && (
            <div className="flex items-center justify-center py-12">
              <Loader2 className="size-5 animate-spin text-muted-foreground" />
            </div>
          )}

          {error && (
            <div className="px-4 py-8 text-center text-sm text-destructive">
              {t("loadFailed")}
            </div>
          )}

          {!isLoading && !membersLoading && !error && contacts.length === 0 && (
            <div className="flex flex-col items-center justify-center gap-2 px-4 py-12">
              <Users className="size-10 text-muted-foreground/40" />
              <p className="text-sm text-muted-foreground">
                {activeGroupId && !search
                  ? t("emptyGroup")
                  : search || chip !== "all"
                    ? t("noResults")
                    : t("empty")}
              </p>
              {!search && chip === "all" && (
                <Button
                  variant="outline"
                  size="sm"
                  onClick={() => setDialogOpen(true)}
                  className="mt-2 gap-1.5"
                >
                  <UserPlus className="size-4" />
                  {t("addFirst")}
                </Button>
              )}
            </div>
          )}

          <div style={{ height: virtualizer.getTotalSize() + (isMobile ? 88 : 0), position: "relative" }}>
            {virtualizer.getVirtualItems().map((item) => {
              const contact = contacts[item.index];
              const first = item.index === 0 || letterOf[item.index] !== letterOf[item.index - 1];
              return (
                <div
                  key={contact.id}
                  data-index={item.index}
                  ref={virtualizer.measureElement}
                  style={{ position: "absolute", top: 0, left: 0, width: "100%", transform: `translateY(${item.start}px)` }}
                >
                  {first && (
                    <div className="bg-muted/50 px-4 py-1 text-xs font-semibold text-muted-foreground">
                      {letterOf[item.index]}
                    </div>
                  )}
                  <button
                    type="button"
                    data-testid="contact-row"
                    onClick={() => {
                      // A press and hold opened the menu: not a selection.
                      if (pressed.current) {
                        pressed.current = false;
                        return;
                      }
                      setContact(contact.id);
                    }}
                    onContextMenu={(e) => {
                      e.preventDefault();
                      cancelPress();
                      setMenu({ contact, x: e.clientX, y: e.clientY });
                    }}
                    onTouchStart={(e) => {
                      pressed.current = false;
                      const { clientX: x, clientY: y } = e.touches[0];
                      pressTimer.current = setTimeout(() => {
                        pressed.current = true;
                        setMenu({ contact, x, y });
                      }, 500);
                    }}
                    onTouchMove={cancelPress}
                    onTouchEnd={cancelPress}
                    // Drag a contact onto another to merge them (Rave's own into an address
                    // book's contact whichever way), or to link two of different address books
                    // as one person; two of one book not yet.
                    draggable
                    onDragStart={(e) => {
                      e.dataTransfer.setData("application/x-rave-contact", contact.id);
                      e.dataTransfer.effectAllowed = "move";
                      setDragId(contact.id);
                      setDragBook(isCard(contact) ? (contact.book_id ?? null) : null);
                    }}
                    onDragEnd={endDrag}
                    onDragOver={(e) => {
                      if (!dragId || dragId === contact.id) return;
                      if (sameBook(contact)) {
                        if (blockedId !== contact.id) setBlockedId(contact.id);
                        return;
                      }
                      if (blockedId) setBlockedId(null);
                      e.preventDefault();
                      e.dataTransfer.dropEffect = "move";
                      if (dropId !== contact.id) setDropId(contact.id);
                    }}
                    onDragLeave={(e) => {
                      if (dropId === contact.id && !e.currentTarget.contains(e.relatedTarget as Node | null)) setDropId(null);
                    }}
                    onDrop={(e) => {
                      e.preventDefault();
                      const from = dragId;
                      endDrag();
                      if (from && from !== contact.id && !sameBook(contact)) setMergePair({ survivor: contact.id, other: from });
                    }}
                    aria-dropeffect={dragId && dragId !== contact.id && !sameBook(contact) ? "move" : undefined}
                    className={`flex w-full items-center gap-3 py-2.5 pl-4 pr-7 text-left transition-colors hover:bg-accent ${
                      liveSelectedContact?.id === contact.id ? "bg-primary/15 shadow-[inset_3px_0_0_var(--primary)]" : ""
                    } ${dropId === contact.id ? "bg-primary/10 ring-2 ring-inset ring-primary" : ""} ${dragId === contact.id ? "opacity-50" : ""}`}
                  >
                    <InitialsAvatar name={displayName(contact)} email={contact.email} size="sm" photo={photoOf(contact)} />
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-1.5">
                        <span className="truncate text-sm font-medium text-foreground">{displayName(contact)}</span>
                        {contact.is_favorite && <Star className="size-3 shrink-0 fill-amber-400 text-amber-400" />}
                      </div>
                      {secondLine(contact) && <div className="truncate text-xs text-muted-foreground">{secondLine(contact)}</div>}
                      {blockedId === contact.id && <div role="status" className="text-xs text-destructive">{t("mergeWith.notOwn")}</div>}
                    </div>
                    {contact.book_id != null && bookById.has(contact.book_id) && <SourceBadge book={bookById.get(contact.book_id)!} />}
                  </button>
                </div>
              );
            })}
          </div>
        </div>
        </div>
      </div>}

      {/* Detail pane */}
      {!showDuplicates && showDetail && <div className="flex min-w-0 flex-1 flex-col">
        {/* Mobile back button */}
        {isMobile && liveSelectedContact && (
          <div className="flex shrink-0 items-center gap-2 border-b border-border px-2 py-2">
            <button
              type="button"
              aria-label={t("backToContacts")}
              onClick={() => setContact(null)}
              className="flex size-8 items-center justify-center rounded-md text-muted-foreground hover:bg-accent hover:text-foreground"
            >
              <ChevronLeft className="size-5" />
            </button>
            <span className="truncate text-sm font-semibold">{displayName(liveSelectedContact)}</span>
          </div>
        )}
        {!isMobile ? (
          <div className="min-h-0 flex-1">
            <ContactMasonry
              contacts={contacts}
              start={topIndex}
              selectedId={liveSelectedContact?.id ?? null}
              onSelect={(c) => {
                setContact(c.id);
                const i = contacts.findIndex((x) => x.id === c.id);
                if (i >= 0) virtualizer.scrollToIndex(i, { align: "auto" });
              }}
              onDelete={handleDelete}
              isDeleting={deleteContact.isPending}
              groups={groups}
              onMergeWith={setPickFor}
              books={bookById}
              animationMode={effectiveAnimationMode}
            />
          </div>
        ) : (
        <div className="flex min-w-0 flex-1 items-center justify-center overflow-y-auto">
          {/* On a phone the detail is shown only with a contact selected. */}
          {liveSelectedContact && (
            <AnimatedDiv
              key={`contact-detail-${liveSelectedContact.id}`}
              data-testid="contacts-detail-transition"
              variants={panelTransition}
              initial={panelTransition.initial}
              animate={panelTransition.animate}
              exit={panelTransition.exit}
              className="w-full max-w-lg p-6"
            >
              <ContactCard
                contact={liveSelectedContact}
                onDelete={handleDelete}
                isDeleting={deleteContact.isPending}
                groups={groups}
                onMergeWith={setPickFor}
              />
            </AnimatedDiv>
          )}
        </div>
        )}
      </div>}

      {/* Create contact dialog */}
      <ContactDialog
        open={dialogOpen}
        onClose={() => setDialogOpen(false)}
        onSubmit={handleCreate}
        isPending={createContact.isPending}
      />

      {/* Create group dialog */}
      <GroupDialog
        open={groupDialogOpen}
        onClose={() => setGroupDialogOpen(false)}
        onSubmit={handleCreateGroup}
        isPending={createGroup.isPending}
        title={t("newGroup")}
      />

      {/* Rename group dialog */}
      <GroupDialog
        open={editingGroup !== null}
        onClose={() => setEditingGroup(null)}
        onSubmit={handleUpdateGroup}
        isPending={updateGroup.isPending}
        initialName={editingGroup?.name ?? ""}
        title={t("renameGroup")}
      />

      {/* A contact (or several) shared to Rave from another app. */}
      <SharedContactsDialog />

      <AddFab
        label={t("newContact")}
        onClick={() => setDialogOpen(true)}
        covered={!!liveSelectedContact || showDuplicates || dialogOpen || groupDialogOpen || editingGroup !== null || !!mergePair || !!pickFor || !!menu || sharedOpen}
        testId="contacts-fab"
        clearRail
      />
    </AnimatedDiv>
  );
}

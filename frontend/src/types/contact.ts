/** What kind of phone number or address an entry is: vCard types Rave knows
 * ("home", "work", "cell", "main", "fax", "pager", in that order) and a label
 * of the user's own, shown instead. */
export type EntryKind = {
  types: string[];
  label?: string;
};

/** A phone number or an address, with its kind. */
export type ContactEntry = EntryKind & { value: string };

/** A postal address (its lines in `street`), with its kind. */
export type PostalAddress = EntryKind & {
  street: string;
  city: string;
  region: string;
  postal_code: string;
  country: string;
};

/** A contact stored in the user's address book. */
export type Contact = {
  id: string;
  email: string;
  name: string;
  company: string;
  notes: string;
  is_favorite: boolean;
  last_contacted: string | null;
  contact_count: number;
  /** Where it came from: "manual" (the form, an AI agent), "imported" (a vCard file), "carddav" (an
   * address book, Google's too), or the account it was kept from ("google", an account's name);
   * old databases may have "auto". */
  source: string;
  created_at: string;
  updated_at: string;
  /** The address book (of a calendar & contacts account) it is kept in; null: in Rave only. */
  book_id?: number | null;
  /** What kind of address `email` is. */
  email_kind?: EntryKind;
  phones?: ContactEntry[];
  /** Addresses after `email`. */
  emails?: ContactEntry[];
  /** The version of its photo (from its vCard); absent: none. */
  photo?: string;
  /** `YYYY-MM-DD`, or `--MM-DD` without the year; absent: none. */
  birthday?: string;
  addresses?: PostalAddress[];
  /** Of an address book's contact: those of its entries kept in Rave only (brought by contacts of
   * Rave's own merged into it), never written to its card. */
  local_extra?: { emails?: ContactEntry[]; phones?: ContactEntry[]; addresses?: PostalAddress[] };
  /** Linked with contacts of other address books as one person (nothing written to the books):
   * its id, and whether this is the contact the person is shown as. */
  person?: { id: string; primary: boolean };
  /** Not from the server: on the contact a person is shown as, the person's other contacts (see
   * collapsePeople). */
  linked?: Contact[];
};

/** An address book contacts come from (GET /api/contacts/books). */
export type ContactBook = {
  id: number;
  name: string;
  /** The account's name. */
  account: string;
  /** The server lets you change it: new contacts can be created in it. */
  can_write: boolean;
  /** A calendar & contacts account's book, or a Google account's contacts. */
  kind?: "carddav" | "google";
};

/** What the contact form saves. */
export type ContactInput = {
  name: string;
  email: string;
  company?: string;
  notes?: string;
  email_kind?: EntryKind;
  phones?: ContactEntry[];
  emails?: ContactEntry[];
  birthday?: string;
  addresses?: PostalAddress[];
  /** A new contact: the address book to create it in. */
  book_id?: number | null;
};

/** Response from GET /api/contacts. */
export type ContactsResponse = {
  contacts: Contact[];
  total_count: number;
};

/** A contact group (mailing list / label). */
export type ContactGroup = {
  id: string;
  name: string;
  member_count: number;
  created_at: string;
  updated_at: string;
};

/** Why contacts look like duplicates. */
export type DuplicateReason = "same_email" | "same_phone" | "same_photo" | "same_name" | "similar_name" | "same_birthday";

/** The merged contact: the fields the user chose (the main address first). */
export type MergeFields = {
  name: string;
  emails: ContactEntry[];
  phones: ContactEntry[];
  company: string;
  birthday: string;
  notes: string;
  addresses: PostalAddress[];
  /** The member whose photo it keeps; "": none. */
  photo_from: string;
};

/** A pair or group of contacts that look like one person (GET /api/contacts/duplicates). */
export type DuplicateGroup = {
  /** The suggested one to keep first. */
  members: Contact[];
  score: number;
  likely: boolean;
  reasons: DuplicateReason[];
  /** The members as they are now; a merge with an older token is refused. */
  token: string;
  /** Can be merged: all Rave's own, or one address book's contact and contacts of Rave's own. */
  mergeable: boolean;
  /** The first member is an address book's contact the others are folded into: the card stays as
   * it is, what they bring is kept on it in Rave only. */
  into_card?: boolean;
  /** Why it cannot be merged in Rave yet: two contacts of one address book, or of different ones. */
  blocked?: "same_book" | "books";
  /** Contacts of different address books (`blocked` "books"): linked as one person instead, nothing
   * written to the books; the first member is the one suggested to show it as. */
  linkable?: boolean;
  defaults: MergeFields;
  /** Fields where the members disagree: "name", "company", "birthday", "photo". */
  conflicts: string[];
};

export type PhoneCountry = { chosen: string | null; guessed: string | null };

export type DuplicatesView = {
  groups: DuplicateGroup[];
  /** Pairs the user said are not duplicates. */
  dismissed: { members: Contact[]; created_at: number }[];
  phone_country: PhoneCountry;
};

/** A merge in the log (GET /api/contacts/merges). */
export type ContactMerge = {
  id: number;
  created_at: number;
  batch: string | null;
  /** "link": contacts of different address books linked as one person (`survivor` is the one it
   * is shown as, `removed` the others, still there). */
  kind?: "merge" | "link";
  state: "done" | "undone";
  survivor: { id: string; name: string; email: string };
  removed: { id: string; name: string; email: string }[];
  can_undo: boolean;
};

/** A person of a direct chat (Contacts → Duplicates, people in chats). */
export type ChatPerson = {
  user_id: string;
  /** Their name in chat (the network's). */
  name: string;
  /** `whatsapp`, `signal`, `telegram`, `slack`, ... or `matrix`. */
  network: string;
  /** `/chat/avatar?…` under /api. */
  avatar?: string;
};

export type ChatContactRef = { id: string; name: string; email: string; photo?: string };

/** A chat person and a contact they may be. */
export type ChatSuggestion = {
  person: ChatPerson;
  contact: ChatContactRef;
  score: number;
  /** Linked by *Link all certain*. */
  certain: boolean;
  reasons: DuplicateReason[];
};

/** A chat link made from a suggestion (Recent links, Undo). */
export type ChatLinkLog = {
  id: number;
  created_at: number;
  batch: string | null;
  user_id: string;
  name: string;
  contact: ChatContactRef | null;
  state: "done" | "undone";
  can_undo: boolean;
};

/** GET /api/contacts/chat-suggestions. */
export type ChatSuggestionsView = {
  /** Chat is on and an account is connected. */
  available: boolean;
  suggestions: ChatSuggestion[];
  dismissed: { user_id: string; name: string; contact_id: string; contact: ChatContactRef | null; created_at: number }[];
  links: ChatLinkLog[];
};

/** What `POST /api/contacts/import` did. */
export type ImportResult = { created: number; updated: number; skipped: number };

/** What a column of a CSV file holds, as the import's mapping step chooses it. */
export type CsvField = "ignore" | "name" | "first_name" | "last_name" | "email" | "phone" | "company" | "notes" | "groups" | "birthday";

/** How to read a CSV file Rave does not know: a field per column, and whether the first row is a header. */
export type CsvMapping = { columns: CsvField[]; header: boolean };

/** The import's answer for a CSV file of a layout Rave does not know: nothing imported yet. */
export type CsvMappingNeeded = {
  needs_mapping: true;
  columns: string[];
  preview: string[][];
  rows: number;
  suggested: CsvMapping;
};

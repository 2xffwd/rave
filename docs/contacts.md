# Contacts

The address book in Rave: your own contacts, address books of calendar & contacts
(CardDAV) accounts and Google Contacts, both ways, with import, export, filters and merging
of duplicates.

<p align="center">
  <img src="screenshots/contacts-desktop.webp" alt="Contacts on the desktop in the dark theme: the contact list with letter sections and the A–Ö rail, the All and Favourites chips above it, and the contacts as cards with Ada Wren's card open, showing her email, company, title, when she was last contacted and how many times" width="100%">
</p>

## The contact list

- Contacts: the whole address book in one list, sorted # A–Z Å Ä Ö with a letter per section and
  an A–Ö rail to jump with (press, drag or the keyboard); the search filters as you type by name,
  address, company, phone, postal address or notes. On a wider screen the cards of the contacts in
  view fill the right side, the selected one in full. The star on a card makes a contact a
  favourite (any contact, also one of a read-only address book; Google's starred contacts both
  ways). The open contact is part of the address (`#/contacts/<id>`), so Back (Android's back,
  the swipe or the browser's) returns to the list and a link opens the contact. *New contact* in
  the header adds one; on a phone the round **＋** at the bottom right does. A contact shared to
  Rave from the phone's contacts app (vCard) opens the form filled in; several open a list to
  pick from and the address book to save them in (all into Rave go through the vCard import,
  which finds contacts already there).
- Contacts import and export, in the header: *Import* takes vCard (`.vcf`) and CSV (`.csv`)
  files, *Export* gives all contacts, or the group whose chip is chosen, as vCard or as CSV in
  Google Contacts' layout (it goes straight back into Gmail or a spreadsheet). CSV files from
  Google Contacts, Outlook and plain ones (`name,email,phone`) are recognised by their header
  row; for another layout a mapping step shows the first rows and asks which column is the name,
  first or last name, email, phone, company, notes, groups or birthday. UTF-8 (with or without a
  byte-order mark), UTF-16 and Windows-1252 (older Outlook), comma, semicolon or tab between
  values, quoted values with commas and line breaks; several addresses and phone numbers go to
  Google's numbered columns (`E-mail 1 - Value`, ...) and Outlook's (`Business Phone`, ...) with
  their kinds. Google's *Labels*, Outlook's *Categories* and a vCard's `CATEGORIES` become groups
  (made when there is none of the name, any case), and vCard and CSV exports write them back. A
  contact already here (the same address; without one, the same name and phone number) only
  gets what it lacks, so importing a file again changes nothing; the result counts added,
  updated and skipped contacts.
- Contact filters: one row of chips above the list, one chosen at a time and remembered on the
  device: *All*, *★ Favourites*, Rave and each address book (with address books), each chat
  network with contacts linked to someone in chat (with chat on; the network of the direct chat
  with the linked person), and the groups. The row scrolls sideways (the mouse wheel scrolls it
  too). The search also takes operators, combined with words and each other (the *?* in the field lists them):

  | Operator | Keeps |
  |---|---|
  | `is:favourite` (`is:starred`) | starred contacts |
  | `in:rave`, `in:google`, `in:<book>` | contacts kept in Rave, at Google, or in an address book (its name or account) |
  | `network:<network>` (`net:`) | contacts linked to someone in chat on that network (`whatsapp`, `signal`, `telegram`, `gmessages`, `slack`…; the name works too) |
  | `group:<name>` | members of a group (exact name first, else a part of it) |
  | `has:phone`, `has:email`, `has:address`, `has:birthday`, `has:notes`, `has:photo`, `has:chat` | contacts with one |
  | `-<operator>` | leaves out what it matches (`-has:email`) |

  Quotes keep spaces in a value (`group:"Book club"`). Different operators must all hold; the
  same one twice means either (`in:rave in:google`), except `is:` and `has:`, which each have to
  hold. Operators are the same in every language.
- Duplicate contacts: **Contacts → Duplicates** (the button with a count, shown when there are
  any) lists contacts that look like one person: the same address (Gmail's dots and `+tags`
  understood), phone number (however written; the country code for numbers without one is guessed
  from your contacts or set in Settings → Contacts), photo or name (with or without accents,
  "Last, First"), each with why. Family members and colleagues sharing an address or a number are
  not suggested: different first names, or a value three or more contacts share, never count.
  *Review and merge* shows the merged contact field by field to choose from; groups, favourite
  (not onto a Google contact, whose star is Google's), counts and people in chats linked to them
  follow the one that stays. After a merge the next
  group opens (*Next duplicate (2 of 66)*); *Skip* leaves one as it is, *Done* stops. *Merge all likely* merges
  those with nothing to choose, each on its own; or tick groups (possible ones too, *Select all* /
  *None* per section) and *Merge selected*, each with the suggested values. *Not duplicates* is
  remembered. Every merge is listed under *Recent merges* and can be undone on its own for 30 days.
  An address book's contact (Google, CardDAV) and contacts of Rave's own merge into the address
  book's one: it is not changed in the address book; the others' addresses, phone numbers and
  postal addresses are kept on it in Rave only (*In Rave only* on its card; taking one out in the
  form removes it, nothing is written to the address book for it), also after a sync and when the
  address book is switched off and on. Contacts of two different address books (Google and a
  CardDAV account, two CardDAV accounts, a read-only shared book) are *linked as one person*
  instead (*Review and link*, or in *Merge all likely* / *Merge selected*): nothing is written to or
  deleted from either book; the list shows the person once (its search and filters look at every
  contact in it) and its card the other contacts with their book, *Show as this* to choose the one
  whose name and photo it shows, *Unlink*, and editing each where it is kept. Senders' photos go
  by the person's. Links are listed under *Recent merges* with Undo (a later link or merge of the
  same contacts is undone first), and outlive a book switched off and on. Two contacts of one address book are listed with why and merged there in a later
  release. The same view suggests links for people in
  chats who look like a contact (a WhatsApp number that is a contact's, or a similar name): *Link*,
  *Link all certain* (each undoable on its own) and *Not the same* (see [chat](chat.md)).
- Merge any two contacts yourself: drag one onto another in the contact list (the one you drop on
  stays by default; Escape cancels), or **Merge with…** in a contact's menu (right-click, press and
  hold, or the button on its card) and pick the other with a search. The same merge dialog opens,
  whether or not the two were suggested, and the merge is listed under *Recent merges* with Undo.
  With an address book's contact, the other goes into it whichever way it was dragged; contacts of
  two different address books are linked as one person instead; two of one address book are not
  merged yet.

## Address books

- Calendar & contacts accounts (CalDAV and CardDAV: iCloud, Fastmail, Nextcloud, Radicale, Baïkal
  ...): their calendars, their address books or both, with one app password; each calendar and
  each address book can be switched on or off. Contacts from an address book are synced both
  ways, with phone numbers, email addresses and postal addresses by kind, birthdays and photos.
  Contacts without an email address (a phone number, a name or a company is enough) come in from
  address books, Google and vCard files too; they are never matched to another contact, and
  are not offered as recipients.
  The setup: [Contacts (CardDAV)](calendar.md#contacts-carddav).

## Google Contacts

- Google Contacts (*Sync contacts* on a Google account): its My Contacts as an address book, both
  ways, with photos; your own contacts with the same address are linked, not doubled, and stay
  yours if you switch it off (below).

- The account's **My Contacts** become an address book named *My Contacts*, both ways (Other
  contacts are not synced). Names, email addresses, phone numbers and postal addresses with their
  kinds, company, notes, birthdays and photos (fetched from Google's photo hosts only, never
  Google's placeholder) are read; changes made in Rave go back with only the changed fields,
  new contacts can be saved into it, and deleting a contact deletes it at Google.
- A contact of Rave's own with any of a Google contact's email addresses is **linked** to it
  instead of doubled: it shows the Google contact's details while linked (keeping its favourite
  mark and counts) and gets its own back if the link ends. When one Google contact matches
  several of your contacts, the one with its earliest address in Google's order is linked; the
  others stay as they are. The first sync's result ("1,840 linked to your contacts, 312 added")
  is shown on the account's card until dismissed.
- If Google changed a contact meanwhile, Rave applies your change on top of Google's copy; when
  you both changed the same field, Google's version is kept and Rave says so.
- Switching *Sync contacts* off, or removing the account, asks whether its contacts stay in
  Rave as Rave's own (the default, with their photos) or leave Rave. Nothing is ever deleted at
  Google by that.
- Synced with the calendars (and when the Contacts view opens, at most once a minute), with
  Google's sync tokens; at most 20,000 contacts and 50 MB per account, stored in batches.
- **Contacts without an email address** (a phone number, a name or a company is enough) are
  synced both ways like the others, each as a contact of its own (found by the Google contact,
  never matched to another contact); they are not offered as recipients.
- **Favourites** are Google's *starred* contacts (the favourites of Google Contacts and Android's
  contacts app), both ways: a contact starred at Google is starred in Rave, and the star on a
  contact's card in Rave adds it to or removes it from Google's starred contacts at once (the
  same Contacts permission covers it). A star changed at Google since the last sync wins at the
  next one. A star Rave had before (a contact of yours linked to a Google contact, or one starred
  in Rave before favourites were synced) stays until the star is changed at Google; the first
  sync after the update reads the whole address book once to pick up stars made at Google before.
  Otherwise Google's star is the one that counts: contacts merged into a Google contact do not
  star it in Rave, and Google's contacts switched off and on come back with Google's stars.

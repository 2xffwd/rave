# Features

<p align="center">
  <img src="screenshots/desktop-inbox.webp" alt="Rave on the desktop in the dark theme: the Inbox expanded into its accounts, quick filters (Unread, Starred, Attachments) above the message list, and an open message" width="100%">
</p>

<sub>Screenshots are from the [public demo](https://demo.rave.sensnology.se): a made-up mailbox
with made-up people, reset every hour.</sub>

## Why Rave

Many people use Gmail as the one place for all their mail: it fetches the work address and the old
ISP account, and *Send mail as* answers from the right address. According to
[Gmail Help](https://support.google.com/mail/answer/17101213) (as of December 2026), Gmail on the
web removes POP fetching from other accounts, Gmailify and *Send mail as* through other providers
in January 2027. Google suggests the Gmail mobile app, each provider's own app, or a mail client
that connects to every account over IMAP and SMTP. Rave is the third, in the browser and on your
own server:

- **One inbox for every address.** Rave fetches your Gmail, Outlook.com and work accounts into a
  mailbox you own and replies through the account each message belongs to.
- **Search as you type** over the whole archive, including words inside attachments.
- **An app on phone and desktop** with push notifications for new mail.

Already run a mail server (Dovecot, mailcow, Mailu)? Rave also works on its own in front of it,
in place of Roundcube or SnappyMail. It is not a mail platform: it connects to the server you have.

## What it does

### Connected accounts

More in [other accounts](other-accounts.md).

- Fetch from any IMAP account: *Sign in with Google* or *Microsoft* (your own OAuth app), or a password.
- Spam both ways: the source's spam folder is fetched into Junk, and marking junk (or not junk)
  is reported back to the account the message came from.
- Fetched mail goes through your Sieve filters (in the stack, or with `LMTP_HOST`), or into a
  folder per account.
- The inbox per account: under Inbox in the folder list, your mailbox's own address and each
  account that delivers into the inbox, with their unread counts; each opens the inbox showing
  only that account's mail. A message belongs to the account it was sent to: its address or one of
  its identities' in To or Cc (the first that matches, in header order), else in `Delivered-To` /
  `X-Original-To` (Bcc, lists); when the account that fetched it is among them, that one. So mail a
  work address forwards to Gmail counts as the work account's. Without a matching address it is the
  fetching account's, and the rest is your own address's (case-insensitive; Gmail addresses also
  without dots and `+suffix`). *Settings → Reading → Show the inbox by account* switches the
  entries off.
- With those entries switched off, each message in the inbox shows the account it belongs to
  instead (by the same rule): its icon beside the date in the message list, with the account's
  name in the tooltip, and *via* and the account at the right end of the From line in the reading
  pane. So does mail in a folder an account delivers into ("Deliver to folder"), which counts as
  that account's even when no address matches. Mail of your own address, and mail in other
  folders, shows none; only a connected account is ever named (an `X-Rave-Fetched-From` header in
  mail delivered directly is ignored unless it names one).
- Each address sends through its own account's SMTP server, or one you choose.
- Import a whole account once: Gmail's All Mail with labels as tags, or every folder of any
  other IMAP account (you pick the folders; Trash and Junk only when ticked), in the background
  within a daily download limit, with an estimate first, progress on the card, Stop and Resume.
- Optional cleanup at the source after N days, off by default and with a preview first.

<p align="center">
  <img src="screenshots/desktop-accounts.webp" alt="Settings, Accounts: the addresses, the mailbox card, and two connected accounts, Gmail and Lumen &amp; Pine" width="100%">
</p>

### Search

More in [attachment search](attachment-search.md).

- **Global search**: Ctrl+K (⌘K), `/` or the search button at the top of the side rail (the
  *Search* tab on phones) searches mail, chats, files, contacts, calendar events and tasks at once.
  The best few hits of each are grouped by product, with *Show all in …* to go on in that
  product's own search with the same words; each product's search syntax works in its group
  (mail operators for mail, `type:` for files, `label:` for tasks). Chats and folders whose names
  match show as quick jumps above the hits; commands such as *New mail* are in the command
  palette, which *Commands* at the bottom of the search opens. The arrow keys move through everything, Enter opens, Ctrl+Enter (⌘Enter) opens in a new window,
  Esc closes. A product that takes too long is left out with a note; the others still show.
  Tasks covers every task list and shared board: card titles, notes and the comments Rave keeps
  itself (a shared board's comments live in its chat room and are not searched), each hit with
  its list or board, done cards after open ones.
- **Command palette**: Ctrl+P (⌘P) lists commands by name and runs them from any view: *New mail*,
  *New event*, *New task*, *New contact*, *New chat*, a new document, spreadsheet or presentation
  and *Upload files* in Files, *Search mail*, *Search everything*, *Mark all mail as read*, dark
  mode, the shortcut list, *Go to* each product and mail folder, and each Settings section by
  name (*Settings › Accounts*, shown once you type). A command for another product goes there
  first (*Search mail* from the calendar opens Mail with the cursor in its search field). Each
  shows its key in your shortcut set; commands your server or account does not have (Files,
  chat, the demo's locked ones) are left out. Words in your language or in English find them.
- Results as you type, ranked, across all folders, from Rave's own index (Tantivy).
- Words inside PDF, Word, Excel, PowerPoint, OpenDocument, RTF and text attachments (read by Rave
  itself), and in scanned PDFs, faxes
  and photographed images (Rave's built-in OCR); a result says which attachment matched. The
  same goes for your [files](#files): Files' search and global search find words inside them.
- The search terms are marked in the results (subject, sender, the text around a body match,
  the attachment's text) and in the message opened from them.
- The search stays while you move around a conversation in the thread view: a message of it that
  is not a hit itself shows up under the hit you came from, with the rest of the conversation
  (the messages that are not hits subdued).
- `from:`, `to:`, `cc:`, `subject:`, `has:attachment`, `filename:`, `has:invite`, `is:starred`,
  `is:unread`, `is:read`, `after:`/`before:`, `-word` to exclude, `"a phrase"`, `word*`. Saved
  searches sit in the folder list.
- Chat: messages in all your chats and chat accounts, encrypted
  chats and the text of files posted in them included, from a search field over the chat list
  and in global search; a hit opens the chat at that message. Mail search finds mail only. Rave reads older
  history into the index in the background (Settings → Chat shows how far). The index is kept on
  the server like the mail index, so it holds the text of encrypted chats too; it goes when you
  disconnect.

<p align="center">
  <img src="screenshots/desktop-search.webp" alt="Search results for invoice across all folders, with the folder of each hit and the attachment that matched" width="100%">
</p>

### Reading and writing

- Conversations as a tree: the replies of a thread in order, with the open message marked.
- In conversation view the message list has one row per conversation; its count badge expands it
  into its messages (newest first, those in other folders such as Sent marked with the folder),
  as in Outlook. Opening an older message of a conversation expands its row by itself and marks
  the message there; another conversation opened folds it away again, unless you expanded it.
  A selected conversation row stands for all of its messages in the folder (as many as its count
  says, within the list's filters): delete, archive, move, junk, mark as read/unread, snooze and
  export take them all; star and tags mark the row's own message.
- Compose in a window you can move and enlarge; recipients complete from your contacts and the
  people you write to most recently (or A–Z). Templates, *Send later*, undo send, a
  reminder when the text mentions an attachment that is not there, and in-browser PGP.
- Attachment previews: images, and PDFs drawn with pdf.js (page counter, zoom, pinch on phones).
  A picture zooms (the buttons, `+`/`-`, `0` to fit, `1` for 100 %, the wheel, a pinch), pans
  when zoomed, and its view turns a quarter with `R`/`Shift+R` for a photo lying on its side;
  *Quick edit* rotates, flips, resizes (*For mail*, 50 % or a long side in pixels) or crops it
  on the server, previewed first, and saves the result to Files as a copy.
  Word, PowerPoint, OpenDocument text and RTF files open as PDF too when the server converts them
  ([rave-office](../deploy/stack/README.md#office-previews)'s converter, `OFFICE_CLI_URL`), and
  spreadsheets and OpenDocument presentations when it also has the optional Gotenberg
  (`OFFICE_CONVERTER_URL`); otherwise they download.
- Print a message from the toolbar's *⋯* menu, also on phones and in the Android app (Android's
  print service, or *Save as PDF*).
- Save mail as files: *Download (.eml)* in the *⋯* menu saves one message; *Export conversation
  (mbox)* next to it saves the whole conversation, across folders and oldest first, as one `.mbox`
  file named after its subject. *Export as mbox* in the selection's actions (on phones in its
  *More* menu) does the same for the selected messages, also search results from several folders,
  and *Export folder (mbox)* in a folder's menu (right-click or press and hold) for every message
  in it. The file is mboxrd, the format Thunderbird, Apple Mail, mutt and Python's `mailbox`
  read: each message exactly as the mail server holds it, attachments included, with LF line ends
  and `From ` lines in the text quoted as `>From `. It is made while it downloads, one message at
  a time, so a large folder needs no memory on the server and the browser's download can be
  cancelled at any point. Not in the public demo.
- The reading pane's buttons fit on one line: Reply, Reply all and Forward with their text, the
  rest as icons whose tooltips name the action and its shortcut, and Snooze, Mute, the follow-up
  reminder, Print and *Make task* in the *⋯* menu. *Settings → Appearance → Reading pane buttons* puts text on all of them or on
  none; *Automatic* drops the text of the reply buttons too when the pane is narrow.
- Quick filters above the message list: *Unread*, *Starred* and *Attachments*, alone or together,
  in any folder, year of the archive or account's inbox. Over search results the same chips add
  or take out their search operator (`is:unread`, `is:starred`, `has:attachment`) in the search
  field; each chip's tooltip names its operator. Settings → Reading → *Quick filters* hides the
  row or chooses which chips it has (saved with your account); a filter that is on, say from a
  link, still shows its chip so it can be cleared.
- The Mail icon (the left rail, or the bottom bar on a phone) shows the unread count of every
  subscribed folder except Junk, Trash, Drafts and Sent, as the tab title does. Right-click it,
  long-press it or press Shift+F10 on it for *Mark all as read*, which asks first and leaves those
  folders as they are.
  With unread mail, a tap on it opens the oldest unread message in those folders, so tapping
  again and again works through them oldest first.
- Stars, snooze, undo, and several accounts side by side.
- [Mute a conversation, and follow-up reminders](#mute-and-follow-up-reminders).
- Selecting messages: a checkbox at each row's left edge (or a click on the sender's circle),
  Shift-click for the range from the last one; the selection's actions take the place of the
  list's header (on phones, of the top bar) so the list does not move. On a phone the circle
  flips round to a check. The selection can be archived, deleted, moved, marked read or unread,
  starred, snoozed, marked as junk, and tagged or untagged (the minus next to a tag in the tag
  menu).
- *Select all N matching*, as in Gmail: once every loaded row of a folder (with its year, account
  and quick filters) or of a search (operators included) is selected and there are more, a line
  above the list offers to select all of them. The selection's actions (all but snooze) then run
  on the server over the whole set, in batches of 500, as a background job: a card above the list
  shows how far it got and has *Stop* (it stops after the batch it is on; what is done stays
  done), and the list follows as it goes. A job cut short by a restart or a lost connection goes
  on where it was (or *Resume*). When it ends a notice says how many were done; a move (archive,
  move, trash, junk) offers *Undo*, which moves them back. Undo takes back the messages whose new
  place the server reported (UIDPLUS); when it did not report all of them the notice says how
  many of them it can move back, and when none, that the move cannot be undone. Marking, starring
  and tags have no undo, as for a single message. *Export as mbox* saves the whole set as one
  file. Delete moves to the trash; only the trash itself (the folder the server marks as trash,
  or one named *Trash* when none is marked; not a subfolder that happens to be called *Trash*),
  or an account without one, is deleted for good, after a confirmation that names the number.
  The job acts on the set whose number you saw: when mail came or went in the meantime, Rave
  says so with the new number and asks again. When the server renumbers a folder's messages
  (its UIDVALIDITY changes) the job stops with an error rather than act on other messages, and
  Undo is refused for the same reason. A server that offers neither MOVE nor UIDPLUS cannot be
  moved on safely: nothing is moved there. For a search, the set is what Rave's own index finds:
  when the server's full-text search added hits of its own to the results, *Select all N
  matching* is not offered. A job takes up to 100,000 messages; one job runs at a time (tag jobs
  included). Not in the demo.
- *Empty Trash and Junk automatically* (Settings → Accounts, the mailbox card): a period for each
  folder, Off (the default), 7, 14, 30, 60 or 90 days. Once a day, messages that have been in the
  folder longer than that are deleted for good, on any IMAP server. The age counts from when the
  message was put in the folder where the server records that (Dovecot's save date, `SAVEDATE`),
  else from its received date: there an old message moved to the Trash today can go at the next
  run, and Settings says so. Only the folder the server marks as Trash or Junk, or the one with a
  common whole name (*Trash*, *Junk*, *Spam*, ...) when none is marked; with none or more than one
  that folder is skipped, never another one (never the Inbox). Only the messages found are
  removed, by UID: other mail marked deleted in the folder stays (a server without UIDPLUS gets the
  folder skipped while any is). Before a folder is turned on or its period shortened, Settings
  counts the messages that would go right away, per folder (zero too), and saving asks first when
  any would; turning it off or lengthening needs no count. The server takes a folder turned on or
  shortened only after that count, and a change from a page showing old settings (another window)
  is refused and the page shows the current ones. By received date a message stays a day longer
  (servers compare that date in the message's own time zone). A removal that fails after
  marking the messages takes the marks off again, and a server clock far ahead of the last run
  and of the newest mail deletes nothing. Under the setting, the last run's
  outcome per folder; a folder that failed is tried again within the hour. With no Rave window
  open it runs as long as Rave keeps your login for work in the background (the same as for push
  and scheduled mail), otherwise at your next sign-in. For [connected accounts](other-accounts.md),
  mail expiring from the Trash counts as deleted on purpose, as when you empty the Trash, so
  cleanup and *Delete at the source too* follow it (with their usual exceptions); mail expiring
  from Junk does not, so a message wrongly in Junk never takes its original at the source with it.
  Not in the demo.
- A long subject in the reading pane is cut at two lines; a click or tap unfolds it.
- After Delete or Junk the reader opens the next message, or with Settings → Reading → *After
  Delete or Junk* set to *Return to message list*, goes back to the list with nothing open (also
  for keyboard shortcuts and deleting for good from Trash). Undo works either way.
- [Keyboard shortcuts](keyboard-shortcuts.md) in three sets, like Outlook on the web offers:
  Gmail's (the default), Outlook's or Thunderbird's, or none. `?` shows the keys of the set in use.
- Light and dark themes in seven colour palettes (Rave, Nordic, Forest, Ocean, Rosé, Graphite and
  High contrast), or a custom one from your own accent colour and a warm, neutral or cool tone.

<p align="center">
  <img src="screenshots/desktop-thread.webp" alt="A conversation of five messages shown as a tree above the open message" width="49%">
  <img src="screenshots/desktop-compose.webp" alt="A new message with the recipient field completing an address" width="49%">
</p>

<p align="center">
  <img src="screenshots/desktop-pdf-preview.webp" alt="A PDF invoice opened in the attachment preview" width="70%">
</p>

### Mute and follow-up reminders

- **Mute a conversation** you no longer want to hear about: *Mute conversation* in the reading
  pane's *⋯* menu, the bell in the selection bar, or `m` (Gmail set; `k` in the Thunderbird set,
  like Thunderbird's *Ignore thread*). In the inbox the conversation is archived (and marked read)
  at once, with Undo. From then on every new reply in it skips the inbox: it goes to the archive
  marked read, and gives no notification, no push and no `message.received`
  [webhook](webhooks.md); in another folder (where a filter put it) it stays but is quiet. Rave
  knows a reply by its References and In-Reply-To headers, also when a client kept only
  In-Reply-To. This covers mail [fetched from other accounts](other-accounts.md), also those
  delivered into a folder of their own, and mail the server's Sieve filters leave in the inbox.
  Muted rows show a crossed-out bell, and the open message says it is muted, with *Unmute*;
  *Unmute* is also in the *⋯* menu and the selection bar. Without an archive folder, Rave makes
  one named *Archive*. Only new replies leave: what you move back into the inbox yourself (also
  with Undo, in Rave or another mail app), a snoozed message that wakes, a follow-up reminder's
  message, and mail that arrived before you muted the conversation stay there. Muted mail is
  marked read once it is in the archive; when it cannot be moved it stays unread.
- **Follow-up reminders:** *Remind me if no reply…* in the *⋯* menu of a message you sent (from
  your address or one of your identities), or the bell beside *Send* while writing, picks 1, 2,
  3, 5, 7 or 14 days. If nobody else has written in the conversation by then, the sent message
  comes back to the top of the inbox, unread, with a note (*No reply in 3 days*) and a
  notification (*No reply: subject*), like a [snooze](#reading-and-writing). A reply cancels the
  reminder, as does *Cancel reminder* (in the menu, or on the note above the open message); the
  note of a message that came back goes away with *Dismiss*, a reply, or after 30 days. Chosen
  while writing, the days count from when the message is sent (after undo send or *Send later*);
  set later, from then. A waiting reminder shows as a bell on the row in Sent. The message comes
  back as a copy in the inbox; the one in Sent stays. The reminder is about that one message:
  the one you set it on, or the copy Rave put in Sent; if that is gone, only a copy in Sent from
  one of your addresses, never someone else's mail that carries the same Message-ID. A message
  you deleted (only in the trash) ends the reminder; trash and junk get none. Replies count by
  when they arrived, and only from others: your login, identities and connected accounts are you. Like snooze, it comes back while Rave is
  open or the background watch has your login (with notifications on, or other accounts).

### Tags and the archive

- Tags are IMAP keywords, so other mail programs see them. They sit as a tree in the folder list
  ("/" in a name makes a branch), with a colour and, like a folder, a count of its unread
  messages. A tag can show messages from several folders. Open messages or select them and use bulk actions directly from the tag list.
- Comfortable lists and search results show up to six tag names below the subject.
  Compact lists show tags beside the subject and use coloured dots in narrow lists.
  A count such as `+2` shows how many names are hidden when chips are shown. Hover over the chips
  or dots to see every tag name.
- Settings → Tags lists every tag with its total message count, and renames, recolours, merges and
  hides them in the sidebar.
- A folder tree can be archived as tags: the messages are tagged with the folder's path, moved
  to the archive folder and the empty folders deleted; each tag can be restored as a folder.
- A big archive folder by year: the years sit under it in the folder list with their counts, and
  each opens the archive's list for that year.

<p align="center">
  <img src="screenshots/desktop-tags-settings.webp" alt="Settings, Tags: a Clients branch with three tags, two more tags, message counts and sidebar switches" width="80%">
</p>

### Calendar

More in [calendar](calendar.md).

- Rave's own calendar and the Google calendars of your connected accounts in one month, week or
  day view, editable both ways.
- Invitations in mail with *Accept*, *Maybe* and *Decline*.
- Reminders as notifications in the browser, the installed app and the Android app.
- A dot on the Calendar icon (the left rail, the phone's bottom bar) while a meeting is in
  progress (filled) or starts within 15 minutes (a ring); its tooltip names the meeting. All-day,
  cancelled and declined events don't count. Right-click or long-press the icon to open the
  meeting, or join it when it has a meeting link.
- Calendar & contacts accounts (CalDAV and CardDAV: iCloud, Fastmail, Nextcloud, Radicale, Baïkal
  ...): their calendars, their address books or both, with one app password; each calendar and
  each address book can be switched on or off. Contacts from an address book are synced both
  ways, with phone numbers, email addresses and postal addresses by kind, birthdays and photos.
  Contacts without an email address (a phone number, a name or a company is enough) come in from
  address books, Google and vCard files too; they are never matched to another contact, and
  are not offered as recipients.
- Google Contacts (*Sync contacts* on a Google account): its My Contacts as an address book, both
  ways, with photos; your own contacts with the same address are linked, not doubled, and stay
  yours if you switch it off ([google-calendar.md](google-calendar.md)).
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

<p align="center">
  <img src="screenshots/desktop-calendar-week.webp" alt="The calendar's week view with the week's events" width="100%">
</p>

### Tasks

More in [tasks](tasks.md).

- A Tasks view of its own: lists of Rave's own, the task lists (VTODO) of your CalDAV accounts and
  your Google Tasks, both ways.
- Title, notes, due date or time, priority, subtasks and reminders; tasks with a due date show in
  the calendar, where they can be ticked off.
- *Make task* from an email (Shift+T), with a link back to the mail.
- Any list as a Kanban board: status columns and columns of your own, drag and drop or the
  keyboard, one column at a time on a phone; moves set the task's status on its server.
- Shared boards with other people over chat (Matrix): invitations, roles (owner, manager, member,
  viewer), changes merged per field, short change notes in the board's room; leaving keeps the
  cards.
- Tasks are never lost when a list or account goes away: they stay in Rave as a list of its own.

### Files

Off unless the administrator turns it on (`FILES_ENABLED`, see
[configuration](configuration.md)); then *Files* is in the side rail, and can be one of the tabs
at the bottom on phones (Settings → Mobile). Its sidebar has *My files* (a tree of your folders),
*Recent* and *Trash*, then *Mail attachments* and, when chat is set up, *Chat files*.

- **Upload** with the Upload button (files, or a whole folder), by dragging files and folders
  from your computer onto the list, onto a folder in the list or in the tree, or by pasting
  files. One file goes up at a time; the upload tray shows each one's progress, can cancel or
  retry it, and says why one failed (quota, too large, a name that cannot be used). When names
  are taken it asks once per upload: keep both (a number is added), a new version of the file
  that is there, or skip them.
- **The list**: folders first, sorted by name, change date, size or type; a click on a name
  opens a folder or previews a file (images, PDFs, text; office files when the server converts
  them, `OFFICE_CONVERTER_URL` or `OFFICE_CLI_URL`); other files download. Select rows with their box, Ctrl/⌘ or
  Shift to download, move (a folder picker), tag or delete several at once; the ⋯ of a row has
  rename and move too. On a desktop, drag a row (or the selected rows, when you drag one of
  them) onto a folder in the list, a folder in the tree, *My files* or a folder of the path
  above the list to move it there. A right-click on a row (or Shift+F10) opens its ⋯ actions
  at the pointer, or those of the selection when the row is one of several selected. Delete puts things in the trash (Undo in the toast); the trash restores
  them, or deletes some or all forever after asking. *Details* (the ⓘ) shows a file's dates,
  where it is, its tags, the mail it came from (a link to the message) and its versions.
- **List or grid**: the *List* / *Grid* switch in the header shows a place as tiles, folders
  first, pictures with a thumbnail (made by the server on first view) and other files with their
  type's icon. Selecting, the arrow keys, Enter, Delete, the menus and dragging work as in the
  list. The browser remembers the choice; the list is the default. *Mail attachments* and *Chat
  files* have the switch too, each remembered on its own: their tiles stay under the message's
  or the chat's heading (or run on in *One list*), a tile opens the preview and its ⋯ is the
  row's menu.
- **Thumbnails** (the grid, and the rows and tiles of *Mail attachments*): pictures, HEIC photos
  and the first page of PDFs everywhere. Office documents
  (Word, Excel, PowerPoint, OpenDocument, RTF: what the preview converts) show their first page
  when an office converter is configured (`OFFICE_CLI_URL` or `OFFICE_CONVERTER_URL`): the
  document goes to PDF through the preview's converter and cache (a document already previewed
  is not converted again, nor is one previewed after its thumbnail was made), at most one per
  user and two at a time. Videos (MP4, QuickTime, WebM, Matroska) show a frame about a tenth in
  when ffmpeg is installed (the all-in-one image has it; the plain image does not, and videos
  then keep their icon). ffmpeg runs as a separate process under the OCR worker's limits, reads
  only the file it is given (no network, no playlists), and is never part of the server. The
  tile shows the icon until the thumbnail is ready; a file the converter or ffmpeg cannot read,
  or that fails twice, keeps it.
- **Photoshop files (PSD/PSB)**: shown in the grid and the preview as the composite image
  Photoshop stores (no browser shows PSD), converted to JPEG by the OCR's worker process with its
  limits, the layers left out first. A file saved without *Maximize compatibility* has no
  composite and keeps its icon; *Edit* opens it in PhotoCraft.
- **JPEG 2000 files (JP2, J2K)**: shown in the grid and the preview as JPEG (browsers no longer
  show JPEG 2000), converted by the OCR's worker process with its limits, in every build.
- **Pictures**: the preview zooms and turns the view as for attachments, and *Quick edit*
  rotates, flips, resizes or crops a JPEG, PNG, WebP, TIFF or GIF on the server (EXIF
  orientation applied first, up to 50 megapixels), shown first, with Undo for each step. Save
  makes a new version of the same format (JPEG at quality 90; the earlier one stays in the
  versions); a GIF is saved as a PNG beside it. Heavier editing is PhotoCraft's (*Edit*).
- **iPhone photos (HEIC/HEIF)**: browsers other than Safari cannot show them, so the server
  converts them to JPEG for the preview (at most 4096 px on the long side) and for the grid
  view's thumbnails, here and for mail attachments. The conversion runs in the OCR's worker
  process with its limits (see [attachment search](attachment-search.md#heic-photos)), in the
  published image and the release tarballs. Quick edit does not take them; *Download* gives the
  original.
- **Drag out to your computer** ([#123](https://github.com/henrikekblad/rave/issues/123)): on a
  desktop, drag a file (a row or tile of Files, *Mail attachments* or *Chat files*, an
  attachment chip of a message, a file card in a chat) out of the browser onto the desktop, a
  file manager or another app to save it there. One file per drag: the one dragged, even with
  several selected; folders are not dragged out. The same drag still moves things within Files.
  It works in Chromium browsers (Chrome, Edge, Brave, Opera); Firefox and Safari do not support
  it (nothing happens). On Linux it depends on the file manager taking Chrome's drop (XDS), which
  not every one does.
- **Phones**: a tap opens the preview, the ⋯ opens the actions in a sheet (including Select),
  the places are in the ☰ drawer, and Upload is the round button.

- **My files**: folders and files of your own, uploaded one by one or as whole folder trees (the
  folders come along), renamed and moved freely. Names are unique per folder whatever their
  case, and names other systems cannot store (`CON`, `a:b`, a trailing dot) or that show as
  something else (invisible and text-direction characters) are refused. Folders go 128 levels
  deep at most.
- **Versions**: every save is kept for a day, then one a day for 30 days, then the last 20;
  pinned versions stay. An older version can be downloaded or made current again (as a new
  version, so nothing is lost). A save based on an older version than the current one (another
  device saved in between) is kept as a *conflict* version beside it and never overwrites it;
  conflict versions are never pruned.
- **Trash**: deleted files and folders (with what is in them) stay 30 days and can be restored
  where they were, or emptied at once. Deleting a folder for good leaves what was deleted from
  it before: that keeps its own entry in the trash.
- **Tags**: the same tags as mail, one list for both. *Save to Files* from a mail attachment
  (the folder button beside each attachment of a message, in its preview, and in *Mail
  attachments*) copies the message's tags and keeps a link back to the message; the default
  folder is *Saved from mail* (*Saved from chat* for a file from *Chat files*). *Attach from Files* (the folder button in the composer) attaches
  files from My files to the message.
- **Pictures in a message and in chat**: right-click a picture in a mail's text (a long press
  on a phone, or Shift+F10 / the menu key on a picture that has the focus) for *Save to Files…*,
  *Save as…*, *Copy image* and *Open in preview*. An inline picture is saved as the attachment it
  is; a remote one (shown once the message's images are allowed) is fetched again through the
  server's image proxy, with its limits (public addresses only, pictures up to 10 MB), and only
  for the user it was shown to; a picture written into the mail (`data:`) is saved from its bytes
  (not SVG). A remote picture loaded straight from the sender (the image proxy off) keeps the
  browser's own menu. In chat, the ⋯ menu (a right-click or Shift+F10 on a picture, a long press
  on a phone) of a picture or file has *Save to Files…*, *Save as…* and, for pictures, *Copy
  image*; an opened picture has *Save to Files* beside *Download*. *Copy image* needs https.
- **Search** (the field above the list; operators show as chips) in the mail syntax: `tag:`, `-tag:`, `type:docs|sheets|slides|pdf|images|other`,
  `name:`, `content:`, `in:Projects/Specs` (or `in:trash`), `larger:10M`, `smaller:500k`, `before:` and
  `after:` dates as in mail search, and words in the name or inside the file: the text of PDFs,
  Word, Excel, PowerPoint, OpenDocument, RTF and text files, and of scans and photos with the
  built-in OCR, read as for [attachments](attachment-search.md#files). Name matches come first,
  then text matches with the words around the match marked; `content:` searches the text only,
  `name:` the name only. Files you already had are read in the background after the upgrade
  (Settings → Status shows how many wait, and then how many have text that search finds).
- **Mail attachments** as a place of their own: every attachment of the mail Rave has cached,
  newest first, by message (a row that opens) or as one list, filtered by type, sender, date and
  connected account, with the message's tags shown as inherited, *Show message* and *Save to
  Files*;
  invitations, contact cards, signatures and delivery reports are left out. Nothing is copied:
  they follow the mail. Pictures (HEIC photos too) and PDFs show a thumbnail in place of their
  icon, made by the server from the attachment on first view as the grid's are and kept for
  that message; an attachment it cannot read keeps its icon, and an encrypted message's
  attachments (decrypted in your browser) never get one.
- **Chat files** (when chat is set up): the pictures, documents, videos and audio files posted in
  your chats, of every network and both accounts, older history and encrypted chats included,
  newest first. By chat, the chat's first three files show at once with *Show N more* (on a
  phone a chat folds to its newest file's name and how many more), or as one list that names
  each file's chat. Pictures, and videos whose sender attached a thumbnail, show it in place of
  their icon (never fetched from the original). Filter by type, sender, chat, network and date, or with the search above the
  list (`type:`, `from:`, `in:` with a chat's name, `larger:`/`smaller:`, dates and words in the
  name). Each file can be previewed (office files through the converter, as mail attachments),
  downloaded, saved to My files (*Saved from chat* unless you pick a folder; the file keeps a
  link back to its message, under *Details*) or followed to its message with *Show in chat*.
  Stickers and voice messages are left out, and so is what you removed from your history (a
  message, or a conversation's history, [chat](chat.md)) or what was deleted in the chat.
  Nothing is copied: the files come from the chat when opened. They are found through the chat
  search index, so a chat's files show once its history has been read.
- **Storage**: the same bytes are stored once per user (a file saved twice, or a version that
  goes back to earlier content, takes no more room). A quota per user (5 GB by default) counts
  versions and the trash. Uploads stream to disk, so large files need no memory. Downloads are
  always served as files to save, never shown as a page from Rave's address.
- Files are part of a user's export (with a manifest of paths, tags and versions) and are
  removed when the user is deleted.
- **Import from Google Drive** (*Import* in the sidebar, or *Google Drive* on a Google account's
  card in Settings → Accounts). Everything lands in one new folder, *Google Drive (imported
  YYYY-MM-DD)*, with Drive's folder tree, so nothing mixes with what is here until you move it.
  - **With the Google account** (when the server has Google sign-in set up and the account is
    connected with its calendar): Rave asks Google once for read-only access to Drive (*Approve
    access at Google*) and brings My Drive in the background, with progress on the card, Stop
    and Resume (also after a restart). Google Docs, Sheets, Slides and Drawings become docx,
    xlsx, pptx and png; Google exports at most 10 MB, larger ones are skipped and listed. A file
    Google keeps in several folders lands in the first. Shortcuts, forms, sites and maps are
    skipped and listed; files over the upload limit (`FILES_MAX_UPLOAD_MB`) too. *Shared with
    me* comes only when ticked, into a folder of its own; shared drives are not imported.
    Comments, suggestions, version history and sharing are not imported. Modification times are
    kept. When Google limits the requests the import waits (a minute and longer, or what Google
    says) and goes on by itself. *Import again* brings only what is new or changed at Google
    since: a changed file becomes a new version of its file here only when you have not changed
    that one here (otherwise it is skipped with a note), and nothing else is downloaded again.
  - **With a Google Takeout archive** (no Google sign-in): export Drive at takeout.google.com as
    .zip, with a file size up to the upload limit, and upload each part under *Google Takeout
    archive*. Parts uploaded the same day go into the same folder, and a file one archive
    brought is not brought again by another. Archives are checked before anything is unpacked
    (entries, sizes and how much they unpack to, against zip bombs), paths that would leave the
    folder are refused and listed, and names go through the same rules as uploads. The archive
    is removed once it is imported. Archives do not count against the quota, so the one of a
    stopped or failed import is kept for *Resume* only for 7 days, and only until the next
    archive is uploaded; after that, upload it again (what it brought stays, and only what is
    missing comes).
  - When it is done, a summary stays: files imported, how much, and what was not imported and
    why. One import runs at a time.

#### Editing (beta)

When the administrator has set up the editors (`OFFICE_EDITOR_URL`, the
[rave-office](../deploy/office/README.md) image, on an address of its own such as
`office.example.com`: [setting up the address](../deploy/office/README.md#the-editors-address);
the address of its own keeps the editors and the documents they open walled off from your Rave
session, see [why](../deploy/stack/README.md#document-editors-beta)),
*Edit* is in the ⋯ of a file and in its preview:
Word and OpenDocument text (`.docx`, `.docm`, `.dotx`, `.dotm`, `.doc`, `.dot`, `.odt`, `.ott`,
`.fodt`, `.rtf`) in WordCraft, spreadsheets (`.xlsx`, `.xlsm`, `.xltx`, `.xltm`, `.xls`, `.xlt`,
`.xlsb`, `.ods`, `.slk`, `.csv`, `.tsv`) in GridCraft, PowerPoint (`.pptx`, `.potx`, `.ppsx`,
`.ppt`, `.pot`, `.pps`) in DeckCraft, PDF in PdfCraft, all from
[ArtCraft](https://github.com/storytold), and pictures in PhotoCraft: Photoshop (`.psd`,
`.psb`), PNG, JPEG, WebP, GIF, HEIC, TIFF, OpenEXR, camera raw files, GIMP, Krita, Paint.NET,
OpenRaster and the other formats it reads ([the full list](../deploy/office/README.md#formats)). The editors are labelled **beta**, picture
editing **experimental**; *Download* is always there, in the editor too, and the preview works
without them.

- **Where**: on a desktop the editor takes the content area beside the side rail (switching to
  another view keeps it open in the background); on a phone it is full screen, and the first
  time each editor is opened Rave asks first, as the browser downloads it once (WordCraft about
  44 MB, GridCraft and DeckCraft 14 MB, PhotoCraft 35 MB). PDFs open in the preview on phones,
  where PdfCraft's layout does not work yet.
- **New documents**: *New* beside *Upload* in a folder of My files (on a phone the round ＋,
  which then also offers *Upload files*) creates an empty Word document, Excel workbook or
  PowerPoint presentation there, named *Untitled document* and so on unless you type a name (a
  number is added when the name is taken), and opens it in its editor. The empty files are
  ordinary `.docx`, `.xlsx` and `.pptx` files (A4 page, one sheet, one 16:9 title slide) that
  Microsoft Office and LibreOffice open too, and count against the quota like an upload. Not in
  the public demo.
- **Saving**: Save (or Cmd/Ctrl+S, also the editor's own Save) stores a new version of the file.
  Unsaved changes are saved every 30 seconds and when you close the editor; these automatic
  saves take each other's place, so an afternoon of editing leaves one version of it in the
  history (plus one for each time you saved yourself) rather than one every 30 seconds against
  your quota. Opening another file while one is open saves the open one first (or asks, for a
  mail attachment's copy). The editor itself never sees your session: it runs from its own
  address, gets only the bytes of the one file, and Rave refuses its pages the live connection
  (its API answers them nothing they can read or change).
- **Conflicts**: each save says which version it was made from. When the file was saved
  elsewhere in between (another device, another tab), your save is kept as a *conflict* version
  in its history, nothing is overwritten, and the editor asks: *Open the current version*, or
  *Make mine current* (the other one stays in the history).
- **Formats**: a file is saved in its own format whenever the editor can write it (also
  `.odt`, `.rtf`, `.csv`, `.xlsm` with its macros, and a Photoshop `.psd` with its layers).
  Formats it only reads are saved in another, as a new file next to the original (a number is
  added when the name is taken), which then takes the later saves: `.doc`, `.xls`, `.ods` or
  `.ppt` as `.docx`, `.xlsx` or `.pptx`; GIF, HEIC and other flat pictures as PNG; TIFF, `.psb`,
  OpenEXR, camera raw and other layered or deep pictures as `.psd`, layers kept. The editor's
  status line says so before you save (*saves as Report.docx, next to the original*). The
  original is never overwritten with another format. A CSV keeps only the sheet that is shown.
  Affinity files open read-only (PhotoCraft cannot write them).
- **Mail attachments** (from *Mail attachments* and a message's attachment preview) open as a
  copy: Save asks where it goes, *Save to Files* (the folder picker, *Saved from mail* first;
  later saves are versions of that file) or *Attach to new draft*. Closing a copy with changes
  asks first.
- **Picture editing** has no proper link to PhotoCraft yet (it is driven like a user would), so
  it cannot tell Rave about unsaved changes: save before you close (closing asks). PNG, JPEG and
  WebP come back in their own format (flattened, as those formats are), a `.psd` as a `.psd`.
- **Fonts**: the editors bring free fonts that measure like Arial, Times New Roman, Courier
  New, Calibri and Cambria (Liberation, Carlito, Caladea) and Noto Sans and Serif, so Word and
  PowerPoint files keep their line breaks in WordCraft and DeckCraft, in every browser and
  without asking you anything ([bundled fonts](../deploy/office/README.md#bundled-fonts)).
  WordCraft's font box lists them next to its own fonts (the image carries WordCraft 0.21.0
  rebuilt with a fix for its font box until a WordCraft release has it,
  [known issues](../deploy/office/README.md#known-issues-beta)).
- **Previews from the same image**: with `OFFICE_CLI_URL` (rave-office's converter) Word,
  OpenDocument text, RTF and PowerPoint previews come from ArtCraft's command-line tools, many
  times faster than LibreOffice; spreadsheets and `.odp` stay on Gotenberg (`OFFICE_CONVERTER_URL`), which also
  takes over when the tools cannot read a file.

### Phone and desktop

More in [browser, PWA and app](apps.md).

- Installable as an app (Chrome and Edge on desktop, Chrome on Android; Safari's home-screen and
  Dock web apps should work but are not yet tested), plus a native Android app.
- Push notifications, also with no window open; new mail within a second through IMAP IDLE and
  NOTIFY. Notifications can be turned off on one device only (Settings → Notifications → *On
  this device*), so the phone keeps them while the desktop is quiet. A notification that more
  mail arrives into says how many came since you last looked (*3 new emails*), with the latest
  under it; the icon badge keeps the total unread count.
- A phone layout with a folder drawer, swipe actions (each side chosen in Settings → Mobile) and
  pull to refresh; a three-pane desktop.
- A bottom tab bar on phones: Mail first (then Chat), and the other products you pick in
  Settings → Mobile (Calendar, Contacts, Tasks, Files, Search, Compose) in the order you set
  there. Up to five tabs fit; with more, the first four stay on the bar and the fifth place is
  *More* (⋯), a sheet with the rest, *Search everything* and Settings. More carries the unread
  counts of what is inside it (or the Calendar dot), and is highlighted while one of them is open.
- Share to Rave from other apps on Android: links, text and files open a new message (files as
  attachments).
- `mailto:` links open Rave; the unread count on the app icon (on Linux with
  [contrib/linux-badge](../contrib/linux-badge), through a read-only app token and the
  [badge API](badge-api.md)).
- AI agents: Claude Desktop, Claude Code and other MCP clients can search your mail, read
  threads, write drafts for you to review, organise mail, use the calendar, tasks and contacts, and
  read your vacation reply, filters and tags, and make filters that file and tag mail, with a token
  whose permissions you choose and an activity log ([MCP](mcp.md)).
- Webhooks: tell Home Assistant, n8n or your own script when new mail or a chat message arrives
  (signed, retried and never with the content; the receiver reads the message through MCP), or
  when a task or board card is added, changed, done or deleted
  ([webhooks](webhooks.md), example in [contrib/webhook-mcp-mail](../contrib/webhook-mcp-mail/)).
- 12 languages: English, Swedish, Danish, German, Spanish, Finnish, French, Italian, Norwegian
  (bokmål), Dutch, Brazilian Portuguese and Russian. Automatic follows the browser, or choose one under
  Settings → Appearance ([translations welcome](translating.md)).

<p align="center">
  <img src="screenshots/phone-list.webp" alt="The message list on a phone, with the quick filters on top" width="25%">
  <img src="screenshots/phone-swipe.webp" alt="Swiping a message to archive it on a phone" width="25%">
</p>

<p align="center">
  <img src="screenshots/phone-drawer.webp" alt="The folder drawer on a phone, with the Inbox expanded into its accounts" width="25%">
  <img src="screenshots/phone-message.webp" alt="Reading a message on a phone" width="25%">
</p>

### Chat

Your chats next to your mail, in the same app. The full guide: [Chat](chat.md).

<p align="center">
  <img src="screenshots/chat-desktop.webp" alt="Rave's chat on the desktop in the dark theme: the chat list with People, Groups and network filters, and an open group chat with reactions, a thread reply and the composer's formatting bar" width="73%">
  <img src="screenshots/chat-phone.webp" alt="The chat list on a phone in the dark theme: chats from several networks with their icons, unread counts and the latest message of each" width="22%">
</p>

- **Networks:** WhatsApp, Signal, Telegram, Slack, Google Messages (SMS and RCS), Messenger,
  Instagram, LinkedIn, Bluesky and X through [mautrix](https://docs.mau.fi/bridges/) bridges on
  an internal Matrix homeserver (the Docker stack's `chat` profile, `rave-admin chat enable` on the
  LXC install, or chat in the all-in-one image), and your own Matrix
  account on any homeserver (every install, with `MATRIX_EXTERNAL=on`), with emoji verification
  and the recovery key for end-to-end encryption. In the published images, off until the
  administrator sets it up; see the [known limits](chat.md#known-limits).
- **Signing in** from Settings → Chat: QR codes and pairing codes for the phone networks, phone
  number and code for Telegram, a request copied from the browser for Slack's token and cookie and
  the other website sign-ins. Settings lists the networks the server has not set up, with what
  the administrator does to add them.
- **The chat list:** People, Groups, one filter per network (and per account when you have two)
  and Saved messages; filters in the search field (`is:unread`, `network:`, ...) with a help list,
  and saved filters. Pictures, network icons and unread counts. The Chat icon counts unread chats;
  a tap opens the one waiting longest.
- **New chats:** start a chat with someone on a network, or join a Matrix room by its address or
  a matrix.to link. A person in chat can be linked to one of your contacts, so the contact's name
  shows.
- **Messages:** reactions, replies, threads, edits, deletions, forwarding to a chat or as mail,
  saved messages, *Remind me* as a task, link previews, polls and contact cards, bots with their
  own names, call lines, bubbles or a compact layout. *typing…* where the network passes it on.
  Optionally keep messages others delete (Settings → Chat), greyed and marked.
- **Writing:** a composer with a formatting bar (**Aa**), @-mentions, emoji, files, camera, voice
  messages; share to chat from Android and the installed app.
- **Pictures and files** through Rave, with a zoomable viewer (pinch, wheel, drag) and the files'
  own names.
- **Your own messages show as yours** (double puppeting), with your name and picture on each
  network.
- **History** from the networks when a chat is made (1,000 messages by default, adjustable per
  bridge); WhatsApp sends about three months from the phone; Signal's history transfer is
  untested.
- Search and notifications: below and under [Search](#search).

### Chat notifications

- Each chat notifies for **all messages**, **mentions and replies only** (for busy groups) or
  **not at all**: from its menu in the chat list (right-click, long press or the ⋮ button) or the
  bell in its header. The level is kept in your Matrix push rules, so Element and other Matrix
  apps follow the same choice.
- **Mute for a while**: 1 hour, 8 hours, until tomorrow 08:00 or a week; the menu shows until
  when, and the chat goes back to its level by itself (also after a server restart).
- A chat that is off or muted for a while sends no push and is left out of the Chat icon's count;
  its row keeps its own unread number, greyed, with a crossed-out bell. A chat set to mentions
  counts and notifies only for mentions of you and replies to your messages.
- Settings → Chat turns notifications off per network (WhatsApp, Signal, ...) and per connected
  account on a network (two WhatsApp numbers, two Slack workspaces), and lists the muted chats
  with a button to unmute each.

### Filters and vacation

- Filters are your server-side Sieve script, so they run when Rave is closed
  (`SIEVE_HOST` and `SIEVE_SCRIPT`, set in the stack): conditions on sender, recipients, subject,
  body, subject or body, size or attachments; actions move, tag, star, mark read, forward or delete.
- *Create filter* in the search bar (and under the search tips) opens the filter editor with the
  search's operators as conditions: `from:`, `to:`, `cc:` and `subject:` become "contains" (negated,
  "does not contain"), `has:attachment` the attachment check, and free text "subject or body
  contains" per word (a condition Rave's own filters check, on the subject and the preview); folders, dates, read state, tags, attachment names and invitations have no filter
  equivalent and are listed as not used. *Filter messages like this* in a message's ⋯ menu starts
  with its sender, or anyone at the sender's domain. Such a rule (and one from a filter
  suggestion) is named after what it does
  (*From @example.com → tag Receipts*) until you type a name, goes before the other rules (in a
  server-side Sieve script after *Spam senders*), and stops further rules when it moves or deletes
  (unless you untick it). The editor warns when a rule above already moves the same messages or
  stops further rules for them. *Also apply to the N messages that match now*
  runs the new rule over the mail already there as a job with progress, Stop and Undo for the move
  (forwarding only for new mail). It takes only what the filter would have seen on arrival: mail in
  the inbox (and in the folder the search names with `in:`), never Sent, Drafts, Archive or other
  folders, and never mail from your own addresses. "From contains" looks at the sender's name as
  well as the address, so a filter from `from:"Alice Smith"` files Alice's later mail; "is",
  "starts with" and "ends with" compare the address. When your filters also run on the mail
  server (ManageSieve), the editor warns when a rule the server runs would file the mail before a
  rule only Rave can run sees it, wherever that rule is in the list; with *Stop processing further
  rules* ticked it says when a rule below forwards or answers mail. Filters made first go below
  the *Spam senders* rule and spam tests at the top of a server-side script. If the mail server
  does not take the filters (ManageSieve down or refusing the script), Rave runs all of them on new
  mail until it does. A rule that deletes moves the mail to the Trash, also in a server-side Sieve
  script (it was discarded there); a filter's folder with non-ASCII letters (*Räkningar*) is
  written as such for the server. When the server-side script has changed since Settings listed
  it (another tab, Roundcube), changing or deleting a rule there says so instead of hitting
  another rule. A rule Sieve cannot hold (body, subject-or-body or regex conditions, tags) says
  in the editor that it runs only in Rave, while Rave is connected.
- *Filter suggestions*: when you keep moving mail from the same sender to the same folder (or
  giving it the same tag), a note after the move asks "You often move mail from X to Y. Create a
  filter?" *Create filter* opens the editor with the sender (or its domain) and the move or tag,
  and *Also apply to existing messages* on offer; *Not for this sender* and *Never ask* turn it
  down. It takes at least 3 times to the same place within 30 days, and that place at least 80 % of
  where that sender's mail went (folders and tags are counted apart). A whole domain is suggested
  when at least 2 of its senders go there, never for webmail domains (gmail.com, outlook.com,
  hotmail, yahoo, icloud.com, proton.me, gmx, web.de, …). Not when a filter with that sender or
  domain and that action exists, and at most once a week per sender. Only your own moves into your
  own folders and the tags you add count: not Archive, Delete, Junk or the Inbox, not mail from
  your own addresses or moved out of Sent or Drafts (and never anyone at your own domain), not filters,
  *Select all N matching* jobs or AI agents. The counts stay in your own database, per sender, for
  90 days. Settings → Filters has the *Suggest filters* switch (off forgets the counts) and the
  senders and domains you turned down, each with Undo.
- Filters an AI agent made are marked *agent* in the list; agents can make filters that only file
  and tag, and change or delete only those ([MCP](mcp.md#filters)).
- A vacation reply with a subject, a message, optional dates and how often one sender gets it.

<p align="center">
  <img src="screenshots/desktop-filters.webp" alt="Settings, Filters: a new filter rule with a condition and a move-to-folder action" width="55%">
</p>

### Privacy and security

- Remote images through Rave's proxy, so senders never see your IP; tracking pixels dropped (on
  in the provided configurations).
- Settings → Reading → Privacy → *Remote images* chooses when a message's images load by
  themselves: *Load through the image proxy* (the default when the server has the proxy),
  *Only from contacts and allowed senders* (any of a contact's addresses, and addresses or whole
  domains such as `@example.com`, which also covers its subdomains, on your own list) or *Never
  automatically*. Without the proxy images would come straight from the sender's server, so they
  wait unless the sender is allowed. *Show images* on a message always loads them (through the
  proxy when it is on); in *Only from contacts and allowed senders* the banner also offers *Always
  show images from this sender*. Mail whose images wait is not prefetched, so no server hears of
  it before you let it.
- **Sender check** ([details](#sender-check)): a small shield on the From line shows whether the
  receiving mail server verified the sender (DKIM, SPF, DMARC), with the details on a click, and a
  warning above the message when the sender looks forged: DMARC failed, the display name borrows a
  contact's name, another address or one of your own domains, or the domain only looks like one
  you know (`paypa1.com`, `exarnple.org`, international letters). Never blocks anything.
- Chat search: Rave holds the keys of your chat accounts on the
  server and decrypts messages there, so its chat search index (`DATA_DIR/<user>/tantivy-chat/`,
  next to the mail index) holds the plain text of encrypted chats and of files posted in them,
  as the mail index holds your mail. Whoever can read the data directory can read it. It is
  deleted when you disconnect a chat account (the whole index once none is left) and with the
  user.
- Rave keeps a few local usage counters per user: how many messages were sent, received,
  imported or deleted (and their total size), chat messages per network, tasks created and
  done, and similar, per month, plus sent mail and chat messages by weekday and hour. Only counts
  and sizes from a fixed list: no content, subjects, names or addresses. They stay in your own
  database, are never sent anywhere, are part of a user export and are deleted with the user.
  `INTERNAL_STATS=false` turns counting off for the whole server.
- In-browser PGP, passkeys and TOTP. Passwords and tokens of connected accounts are stored
  encrypted (AES-256-GCM) under keys in the data volume and never sent to the browser.
- Several users: an administrator page to add users, reset passwords, disable, export a
  mailbox (Maildir) and delete with a 30-day grace period (in the stack).

#### Sender check

The shield next to the sender in the reading pane:

| Mark | Meaning |
|---|---|
| Green shield with a tick | A trusted server checked the message and DMARC passed (or, without DMARC, a DKIM signature of the From domain). |
| Grey shield | A trusted server checked it, but nothing proves the sender (no DMARC, or a signature of another domain). |
| Grey shield with a question mark | Not checked: no results from a server Rave trusts. |
| Amber shield, and a note above the message | A warning (below). |

A click shows DMARC, each DKIM signature and SPF with their results and domains, which server
checked them and why Rave trusts it. Mail you sent yourself (in Sent or Drafts, or with a copy
there) has no shield; mail that only claims to come from your address (a classic of extortion
spam) is checked like any other, so a failed DMARC or "not checked" shows on it.

**Where the results come from.** Mail servers write what they found into an
`Authentication-Results` header (RFC 8601). Anyone can write such a header into the mail they
send, so Rave reads only the newest one (the topmost: each server adds its headers above the
ones already there), and only when it was written by a server Rave trusts:

- *Mail that arrives in your mailbox directly*: the server your administrator named in
  `TRUSTED_AUTHSERV_IDS` (see [configuration](configuration.md)), or one you trusted yourself. A
  message that is not checked shows which server wrote its newest header, with *Trust
  &lt;server&gt;*: do that only if it is the server that receives your mail. A server that writes
  no header of its own leaves the topmost one to the sender, which is why nothing is trusted
  until you or the administrator say so. A server that writes one header per check (OpenDKIM,
  OpenDMARC and an SPF milter each add one) has them read together: the headers right below the
  newest with the same server name, up to the first other header; a check already found is never
  replaced by one further down. Such a server should remove headers with its own name from
  incoming mail, as RFC 8601 asks (else a sender could add a check it did not write).
- *Mail fetched from another account* ([connected accounts](other-accounts.md)): Rave puts an
  `X-Rave-Fetched-From` line above each message it fetches, and right below it
  `X-Rave-Fetch-Token`, a random value made for that delivery and kept in the account's fetch
  record. The headers below them are the ones the account's own server wrote when the mail
  reached it there; the newest of those is read: Gmail's (`mx.google.com`) and Microsoft's (see
  below) are trusted without asking; for other providers *Trust &lt;server&gt;* applies to that
  account only. The message must be in that account's fetch record by its Message-ID *and* carry
  that delivery's token: a sender can write both lines into mail sent straight to you (and get
  the Message-ID into the record by sending the same message to your Gmail first), but cannot
  know the token. The results are the source's: what Google or Microsoft found when the message
  reached them, not a new check.

**Limits of the providers' results.**

- *Mail fetched by an earlier version of Rave* carries no token and shows as not checked.
- *Microsoft* (Outlook.com, Microsoft 365) writes its header without a server name, so it cannot
  be told from one a sender wrote by its name. Rave believes it only for a verified fetched
  message that also carries `X-MS-Exchange-Organization-AuthAs: Anonymous`: Exchange removes
  `X-MS-Exchange-Organization-*` headers from incoming mail, so only Exchange wrote it, and it
  marks mail from outside the organization, which Exchange always gives a header of its own.
  Mail from inside your organization, or from a server that drops these headers, shows as not
  checked. A header without a server name is never believed for mail that arrives directly.
- *Only the provider's newest header* is read for fetched mail, never several together.

A trusted server matches by name or by domain (`mx1.example.com` and `mx2.example.com`). *Stop
trusting* in the details takes it back. Rave does not verify DKIM itself when no header can be
used: the signing key would be looked up in the sender's DNS when you open the message, which
tells them when it was read, and keys are replaced over time, so older mail would fail. Such
mail shows as not checked.

**Warnings** (an amber note above the message; it still opens as usual):

- *DMARC failed* at a trusted server: the From domain's owner does not vouch for the message.
- *The name shows another address*: the display name holds an email address on another domain
  than the sender's (`"bob@example.org" <x@example.net>`; `"support@example.org"
  <noreply@example.org>` is fine).
- *The name is a contact's*: the display name is a contact's name but the address is none of
  that contact's, and not one you have written to.
- *The name mentions your domain*: one of your own domains (from your identities) appears in the
  name while the address is elsewhere (`"example.com IT support"`).
- *A look-alike domain*: the sender's domain is not one you correspond with but looks like one
  (your own domains, the domains of people you have written to and of your contacts) or like a
  short list of brands that phishing copies (PayPal, Apple, Google, Microsoft, Amazon and a few
  more): the same letters in another alphabet or with digits (`paypa1.com`, Cyrillic `а`,
  `rn` for `m`), one letter added, left out, changed or swapped in a name of five letters or
  more (`exampel.com`), or a brand under another ending (`paypal.co`). A known company's other
  country domain (`example.de` for `example.se`) is not flagged, nor is a sender on a brand or a
  well-known mail provider (`ymail.com` and `email.com` are not `gmail.com`). Letter pairs that
  look like one letter (`rn`, `vv`, `cl`) count only in names of six letters or more. Letters of
  two alphabets mixed in one name are flagged on their own.

The results are worked out each time a message is opened, from its stored headers, so they
follow your contacts and trusted servers as they change (the domains you correspond with are
kept in memory between messages and read again when your contacts or the addresses you write to
change). An `Authentication-Results` header is read up to its first 16 KB.

#### Sender images

The message list (on phones, and on wider screens if you choose), the conversation and the
reading pane show a picture for each sender, from the first of these sources that has one
(Settings → Reading → Senders):

1. **Your contacts' photos** (on). Looked up in your browser from your own contacts; nothing is
   asked of anyone else.
2. **Brand logos (BIMI)** (on). The SVG logo a domain publishes at `default._bimi.<domain>`
   (`v=BIMI1; l=https://...`). Only for domains whose DMARC policy is enforcing (`p=quarantine` or
   `p=reject`, at 100 %; a subdomain without a record of its own follows its organisational
   domain's `sp=`), never for freemail domains (gmail.com, outlook.com, hotmail.*, yahoo.*,
   icloud.com, proton.me, gmx.*, ... where anyone can have an address).
3. **Gravatar and Libravatar** (off). The SHA-256 of the address: the domain's own Libravatar
   server when it announces one (DNS SRV `_avatars-sec._tcp`, asked on port 443 only, and only
   for new mail, see below), else Gravatar, else Libravatar, always with `d=404`.
4. **Website icons** (off). `/apple-touch-icon.png`, then `/favicon.ico` (the largest PNG inside
   it), then the icon the home page declares, on the address's domain and then its registrable
   domain; never for freemail domains.
5. Otherwise the coloured letter, as before.

**Relay senders.** Services that mail on someone's behalf from one shared address, with the
person's name as the display name ("Alex Doe <notifications@github.com>", "Sam Lee via
LinkedIn", "J. Smith (Jira)"), show the person's coloured letter (the colour from the name, the
suffixes "(via ...)", "(Google Docs)", "via ..." taken off) with the service's image, whatever the
address finds above, as a small badge in the corner. An address is a relay when it is one of the
known services (GitHub, GitLab, Atlassian, Bitbucket, Slack, Google Docs, Drive and Calendar,
Microsoft Teams and SharePoint, LinkedIn, Facebook, Discord, Figma, Notion, Trello, Asana, Linear;
`frontend/src/lib/relaySenders.ts`), or when your own mail has it with three or more clearly
different display names (no word in common; worked out on the server from the message index
and kept an hour, `GET /api/relay-senders`). Mail whose name is the service's own ("GitHub",
"github-actions[bot]", "LinkedIn Messages", the address) keeps the big logo. No contact photo is
looked for, as there is no address of the person's to match.

**When lookups happen, and what the outside learns.** Your browser only ever loads these images
from Rave. Rave's server does the lookups (through the same guarded client as the image proxy:
public addresses only, https on port 443 only on every redirect, no cookies or Referer, three
redirects at most) at two moments:

- **When new mail arrives** (synced from the last `IMAGE_PREFETCH_DAYS`, like the image proxy's
  prefetch), for its sender, in the background. This may ask the sender's own domain, a
  subdomain too: `_dmarc` and `default._bimi` TXT records, the BIMI logo, the Libravatar SRV
  record and server, the site's icons. The sender learns that the mail reached your server, at
  the time it arrived, not whether or when you read it.
- **When a row is shown** whose sender is not in the cache yet (older mail, another choice of
  sources, an entry that expired). Then only the **registrable domain** is asked (`example.com`
  for `news@u8f3a.mail.example.com`: its DMARC `sp=` policy, its BIMI record, its icons), never
  the subdomain, and Gravatar and Libravatar's own server, never the domain's Libravatar server
  (it would get the address's hash). A subdomain's own logo or icon is used only when it was
  found when mail from it arrived. What is still visible: the registrable domain's DNS servers
  (often only through your resolver's cache) and web server can see that the domain was looked
  up at that time, and Gravatar and Libravatar see the address's hash. A sender that
  gives every recipient its own domain can still tell from that when you looked at its mail,
  but not from a per-recipient subdomain or address of a shared domain.
- **When the Contacts view shows a contact without a photo of its own**: each of its addresses
  is looked up as for a row shown (registrable domain only), so with Gravatar and Libravatar on,
  the hash of **every address in your contacts** you scroll past goes to them, not only those of
  people who wrote to you.

Results are kept per user under the image cache: an image for 30 days, "none" for 7 days (1 hour
when a lookup failed). BIMI logos and site icons are kept once per domain, for every address
there; Gravatar per address. The cache is kept under 32 MB per user (the oldest entries go).
Lookups are limited: one at a time per domain over the server (other addresses wait for its
answer), six at a time over the server and two per user, and 2,000 new ones per user and hour
(rows, the conversation and the Contacts view together; as many again for new mail). A row whose lookup cannot start within a few seconds, or whose
user's hourly lookups are used up, shows the letter, nothing is remembered and it is asked
again on a later view. Gravatar and website icons tell those services about every sender you
look at, which is why they are off by default. `AVATARS_ENABLED=false` turns the lookups off for
the whole server; the public demo never makes them (contact photos only).

**Safety.** Only PNG, JPEG, GIF and WebP (recognised by their bytes, not the sender's
Content-Type) and BIMI's SVG are kept, at most 256 KB, served with `nosniff`, `no-referrer` and
`Content-Security-Policy: sandbox`. SVG logos are not passed through: they are parsed (no DTD or
entities) and written out again from an allow-list close to BIMI's SVG Tiny PS profile (shapes,
paths, gradients, text, plain styles). Scripts, event attributes, `foreignObject`, `image`,
animation, links to other documents, every `url()` except `#fragment`, CSS image functions
(`image-set()`, `image()`, `src()`, `element()`, `cross-fade()`) and anything with `://` are
dropped; a logo with more than 200 `<use>` is refused, and a `<use>` of a part holding a `<use>`
(copies of copies) is dropped. The pages only ever show them through `<img>`, where browsers run
no script anyway. Logos are not
rasterised: that would need an SVG renderer in the server for little gain once they are rebuilt
this way.

**Caveat (spoofing).** Rave does not yet read `Authentication-Results`, so the logo is chosen by
the From address alone, not by whether that message passed DMARC. Requiring an enforcing DMARC
policy means a forged message from such a domain is rejected or sent to spam by a receiving server
that checks DMARC; if yours does not, a forgery that reaches the inbox would show the real
domain's logo. Verified Mark Certificates (`a=`) are not checked either, so a logo only says what
the domain's owner chose to publish, like a website's icon: a look-alike domain can publish a
look-alike logo.

#### Two-step verification and passkeys

Settings → My account → Security offers three ways to protect the Rave sign-in. They protect
Rave only: mail apps that connect over IMAP and SMTP are not affected.

- **Authenticator app (TOTP)**: after the password, a six-digit code from an app such as
  Google Authenticator or Aegis.
- **Passkeys for two-step verification**: after the password, confirm with a passkey instead of
  (or besides) the code. Any passkey provider works: password managers such as Bitwarden and
  1Password, the device's own passkeys (Touch ID, Face ID, Windows Hello, Android) and security
  keys. User verification (PIN or biometric) is *preferred*, not required: the password is the
  other factor. Each passkey has a name and is listed and removed one by one.
- **Passwordless passkeys**: sign in with the passkey alone, without the password. Rave signs in
  to your mailbox over IMAP with your mail password, which it does not keep in usable form: at
  enrolment it encrypts the password with a key only the passkey can produce, through the
  WebAuthn **PRF extension**, and a passwordless sign-in decrypts it with the same output. So a
  passwordless passkey needs a provider and browser that support PRF (most built-in
  authenticators and FIDO2 security keys do; some password managers do not, and some save the
  passkey anyway, leaving an unusable entry you can delete there). Where the browser reports
  through `PublicKeyCredential.getClientCapabilities()` that it has no PRF, Rave says so before
  starting and suggests a passkey for two-step verification instead. A password change removes
  passwordless passkeys (they wrap the old password); passkeys for two-step verification stay.
  *Passkey-only sign-in* turns password sign-in off for the account.

With both TOTP and passkeys for two-step verification, sign-in asks for the passkey first and
offers the code instead. A second factor is asked for before the password is checked, so the
question does not tell whether the password was right. What that question does tell, to anyone
who types the address: whether the account has two-step verification, which kinds
(`mfa_methods`), and, with a passkey for two-step verification, the passkeys' credential ids in
the challenge (the browser needs them to find the passkey). A login without two-step
verification, or one Rave does not know, gets no challenge: its answer is the one a wrong
password gets. Two more answers come before the password is checked and are kept on purpose:
`409 ACCOUNT_NEEDS_ADMIN` when two data directories could be the login's (an administrator must
look; see `LOGIN_CASE` in [configuration.md](configuration.md)), and `503` when the two-step
settings or the user directory cannot be read (sign-in fails closed). Both tell that the login is
known to Rave, nothing about the password.

Two-step verification belongs to the person, not to a spelling of their login: sign-in finds
the same data directory whatever case is typed (see `LOGIN_CASE` in
[configuration.md](configuration.md)), with a user directory only the logins it lists sign in,
and a login on another mail server (`ALLOW_CUSTOM_MAIL_SERVERS`; another host, port or TLS
setting than the configured one) never reaches the configured server's data. That guarantee
needs a user directory, or a mail server that accepts one spelling of each user apart from case:
one that also takes `erik` for `erik@example.com` makes `erik` another person to Rave, with its
own data and without the second factor. Set `LOGIN_REQUIRE_ADDRESS=true` for such a server
([configuration.md](configuration.md#one-data-directory-per-person)). If the two-step settings cannot be read, sign-in is refused (503) rather than let
through with the password alone.

Wrong answers are counted per source (an IPv4 address, or an IPv6 /64; behind a reverse proxy
the address the proxy saw, see [reverse-proxy.md](reverse-proxy.md#the-clients-address)): five
wrong passwords, codes or passkey answers in a row from one source lock that source out of the
account for 15 minutes, so a stranger sending wrong passwords cannot lock the owner out. Five
wrong codes after the *right* password lock the account itself for 15 minutes, from anywhere:
whoever does that knows the password. Codes sent side by side are checked one after the other,
each seeing the failures before it, so no more than five are ever compared before the lock. Each
lock of the account in a row lasts twice as long as the one before (15 minutes, 30, 60 ... up to
a day) until a sign-in succeeds; a source's lock is always 15 minutes, as a source may be shared
(a NAT, an office) and a growing lock would let anyone there keep the owner out. A lock that runs
out starts the count over; an answer to a challenge that was
never made for the account, and a mail server that cannot be reached, are not counted.
Sign-in, re-authentication and starting a passkey ceremony are rate-limited per source too. Each
passkey challenge works once, for the account and purpose (sign-in or re-authentication) it was
made for, within five minutes; at most five wait per account, purpose and source, a new one
replacing that source's oldest, so nobody can throw out the challenge someone else is answering.
One source keeps at most 20 waiting across all accounts (its oldest replaced), and a made-up
challenge for an unknown address is not kept at all. When too many wait altogether (20 000),
new ones are refused for a while (503) rather than others' evicted.

Adding or removing a factor (the authenticator app, either kind of passkey) and turning
passkey-only on or off ask for the password again, and the second factor when one is enrolled,
unless that was done in the last ten minutes. A taken-over session alone cannot change how the
account signs in. A new authenticator app replaces the old one only after the old one was
removed.

Rave has no recovery codes: a user who lost every second factor asks an administrator to reset
their two-step verification (Administration → Users → *Reset two-step*), which removes the
authenticator app and all their passkeys and signs them out everywhere (their app tokens too).
Passkeys need `WEBAUTHN_RP_ID` and `WEBAUTHN_RP_ORIGIN` ([configuration.md](configuration.md)).
The public demo turns the Security settings off.

## How fast is search?

A search request takes **about 40 ms** on the server, measured on a mailbox of 82,000 messages
(median of 7 runs per query, warm cache, from the request to the JSON with the matching headers).
The search engine alone, on a 124,634-message archive with bodies and attachment text indexed
(169 MB index):

| Query | Median (30 runs, warm) |
|---|---|
| One word | 0.04–0.1 ms |
| Two words | 0.1 ms |
| A phrase | 1.2 ms |
| A very common word (49,036 hits, 39 % of all mail) | 0.3 ms |

Both return the top 50 results and the total count. Measured December 2026 on an AMD Ryzen AI 9
HX PRO 370 with mail and index on ZFS (spinning disks, data in RAM cache). The first indexing of
a large mailbox fetches every message over IMAP and takes a while; progress is shown under
Settings → Server → Status.

## Compared with Roundcube

As of Roundcube 1.6 (December 2026); plugins can add more.

| | Rave | Roundcube |
|---|---|---|
| Search | as you type, Rave's own index | on Enter, the IMAP server's search |
| Words inside attachments | yes | if the mail server's full-text search indexes them |
| Fetch mail from other accounts | yes | not in core |
| Send through other providers' SMTP | yes, per address | not in core (third-party plugins) |
| Push notifications with no window open | yes | not in core |
| Installable app | yes | not in core |
| Contacts from CardDAV and Google, both ways | yes | not in core (third-party plugins) |
| Tasks (own, CalDAV, Google Tasks) | yes | not in core (third-party plugins) |

More: [what Rave adds to Rav](changes.md) · [roadmap](https://rave.sensnology.se/roadmap) · [changelog](../CHANGELOG.md)

# Mail

Reading and writing mail in Rave: conversations, compose, previews, mute and follow-up
reminders, tags and the archive, and the filters and vacation reply that run on the server.

## Folder sidebar

Choose **Unread & pinned** above the folder list to show folders with unread mail and folders you pin, plus Drafts while it holds a draft and the folder you have open.
Inbox, Sent and Trash are always pinned, so they always show.
Right-click a folder or tap its **⋯** menu and choose **Always show**. Choose **Unpin** to remove the pin.
A pinned folder shows a small pin in its folder icon; Inbox, Drafts, Sent, Spam and Trash keep their own icons.
The open folder stays visible until you leave it. Nested folders appear with their parents.
Choose **All folders** to restore your full tree. Search, move and copy always use the full folder list.
The view and pins follow your mailbox across browsers and the Android app.

## Reading and writing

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
- Pictures in the message body (inline images): *Insert image* in the editor's toolbar, or paste
  or drop one. A large picture (over 1600 px or 500 KB) is shrunk first to the size you pick
  (small 640 px, medium 1280 px, large 1920 px, or the original; the choice can be remembered),
  and goes in the mail as an inline image. With [Files](files.md) on, *Insert image* opens a
  menu: *From your computer*, *From Files* and, with an [Immich](files.md#immich) server
  connected, *From Immich*. Those pick one or more pictures (PNG, JPEG, GIF, WebP; HEIC and
  Photoshop files as their JPEG preview); a photo from Immich goes in as Immich's preview
  (about 1440 px), not the original. Each is then shrunk and inserted as one from the computer.
- Attachment previews: images, and PDFs drawn with pdf.js (page counter, zoom, pinch on phones).
  A picture zooms (the buttons, `+`/`-`, `0` to fit, `1` for 100 %, the wheel, a pinch), pans
  when zoomed, and its view turns a quarter with `R`/`Shift+R` for a photo lying on its side;
  *Quick edit* rotates, flips, resizes (*For mail*, 50 % or a long side in pixels), crops or
  draws on it (pen, arrow, circle, rectangle, text, a pixelated box to hide personal details;
  see [Files](files.md)), previewed first, and saves the result to Files as a copy.
  Word, PowerPoint, Excel, OpenDocument text and spreadsheet, and RTF files open as PDF too when
  the server converts them ([rave-office](../deploy/stack/README.md#office-previews)'s converter,
  `OFFICE_CLI_URL`; a spreadsheet shows every sheet as it prints); otherwise they download. Old
  Excel files (`.xls`) and OpenDocument presentations need an older-formats converter
  (`OFFICE_CONVERTER_URL`, [configuration](configuration.md)).
- Print a message from the toolbar's *⋯* menu, also on phones and in the Android app (Android's
  print service, or *Save as PDF*).
- Save mail as files: *Download (.eml)* in the *⋯* menu saves one message; *Export conversation
  (mbox)* next to it saves the whole conversation, across folders and oldest first, as one `.mbox`
  file named after its subject. *Export as mbox* in the selection's actions (on phones in its
  *More* menu) does the same for the selected messages, also search results from several folders
  (with conversations on, each selected row's whole conversation, as *Export conversation* has it),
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
  From another view a tap on it shows Mail as you left it; with Mail shown and unread mail, a
  tap opens the oldest unread message in those folders, so tapping again and again works
  through them oldest first (as the Chat and Tasks icons do with their unread chats and boards).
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

## Mute and follow-up reminders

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

## Tags and the archive

- Tags are IMAP keywords, so other mail programs see them. They sit as a tree in the folder list
  ("/" in a name makes a branch), with a colour and, like a folder, a count of its unread
  messages. A tag can show messages from several folders. Open messages or select them and use bulk actions directly from the tag list.
- Tags sit beside the subject in every list, so a tagged row is no taller: up to six names in
  comfortable lists and search results, and coloured dots in narrow compact lists. On a phone they
  follow the preview, cut short.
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

## Filters and vacation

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

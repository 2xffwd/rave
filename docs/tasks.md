# Tasks

Rave has a **Tasks** view next to Mail, Contacts and Calendar: to-do lists of Rave's own, the
task lists of your calendar & contacts accounts (CalDAV: Nextcloud, Radicale, Baïkal, Fastmail,
iCloud...) and your Google Tasks, in one place. Tasks with a due date show in the calendar too.
On a wider screen the lists column and the open task can be dragged wider or narrower at their
edge, as mail's panes can.

<p align="center">
  <img src="screenshots/tasks-board-desktop.webp" alt="A board on the desktop in the dark theme: the Website relaunch list as Backlog, Design and In progress columns of cards with numbers, labels, milestones, due dates and checklist counts, and a task open in the panel beside it with its status, assignee, label, priority, notes with a checklist and comments" width="73%">
  <img src="screenshots/tasks-phone.webp" alt="The same board on a phone in the dark theme: the columns as chips along the top, Backlog chosen, and its cards below" width="22%">
</p>

## What a task has

- A **title** and **notes**. Notes are Markdown text: the task panel shows them formatted and
  edits them that way (bold, italic, bulleted and numbered lists, checklists, links and code, from
  the small toolbar or by typing Markdown such as `**`, `- ` or `[ ] `), and *Markdown* above them
  switches to the text itself (remembered in the browser). With the cursor in a link, a bar
  under the notes shows its address to open in a new tab or change (Ctrl+click opens it too).
  Other apps see the same text (Nextcloud Tasks shows it formatted). Pasted web pages become
  Markdown, and pasted text is read as Markdown. A note opened and left alone is not rewritten;
  HTML in notes is shown as text, and links open in a new tab (web pages and mail addresses only).
- A **checklist** in the notes: lines `- [ ]` and `- [x]` show as tick boxes, and ticking one
  saves the task at once. The list row and the board card show how many are done (*2/5*).
- A **due date**, all day or at a time (with the time zone it was set in).
- A **priority**: high, medium or low (iCalendar `PRIORITY` 1, 5 and 9; other values are read as
  the nearest of the three).
- **Done**, and when it was done.
- **Subtasks**: a task can be made a subtask of another in the same list. The view shows one
  level; deeper ones from other apps are kept as they are and shown under their nearest shown
  parent.
- A **reminder**, some time before the due time (for an all-day task: on the day, or the day
  before, at 09:00). It comes as the calendar's reminders do: a notification in the browser, the
  installed app and the Android app; tapping it opens the task. At most 20 reminders (events and
  tasks together) are pushed per minute; the rest are summed up in one notification ("And N more
  reminders").
- The **mail it was made from**, with *Open email* (found again by its Message-ID if it was moved
  since).

## The task panel

A task opens in a panel beside the list or board (on a phone, full screen with the same parts).

- **Header:** the card number (*#12*, on a board), a status button and *⋯*. The status button
  shows the card's column ("○ In progress ▾") and moves it to another column of the board,
  *Done* included; on a list shown as a list it is *Open* or *Completed*. A card blocked by one
  that is not done shows the red *Blocked* mark here, and moving it to *Done* asks first. A card
  whose notes have a line `GitHub: [#12](https://github.com/…)` (as an import from GitHub
  writes) has a GitHub button that opens that issue; the line stays in the notes.
- **To read first.** An existing task opens to read: its title large, its notes formatted. A
  click on the title changes it in place (Enter or clicking away saves, Escape cancels). *Edit*
  above the notes (or a double-click on them, or `e`) opens the notes editor, saved with *Done*
  (*Cancel* drops the changes). A checklist ticks while reading, saved at once. A subtask shows
  *Subtask of …* above the title, opening its parent.
- **Properties as chips** under the title: who it is assigned to, its labels, priority, due date
  (with a bell when it has a reminder), milestone and links (*blocks #42*), and *Open email* for a
  task made from an email. A click on a chip changes it: people, labels and milestones are picked
  in a list with a search field (type to narrow it, arrow keys and Enter to pick), which keeps
  large boards usable; a board's managers (on lists of your own: you) can also make a new label
  there. The due date opens a date, a time and the reminder. Properties the task does not have are
  not shown; **+ Add** lists them (*Assign to me* or *Assigned to*, *Due date*, *Priority*,
  *Labels*, *Milestone*, *Links*), so a simple task stays simple.
- **Saved at once.** Each change is saved when it is made, and *Saved* shows briefly; a notice
  offers *Undo* for the title, notes, due date, priority, labels, assignees, milestone, status and
  archiving (for a picker, one *Undo* for all its picks once it closes). *Undo* leaves a field
  alone once someone (or another app) changed it again since, and says so, rather than bring back
  an old value over theirs. Labels and links are saved as what you added and took away, so a
  label or link someone else set on the card meanwhile stays. If the task was changed
  elsewhere at the same moment, the panel says so and shows the latest version.
- **⋯ menu:** *Move to another list…*, *Make subtask of…* (a task of the same list, or none),
  *Copy link* (a link that opens the task in Rave), *Archive* (on a board) and *Delete* (after a
  question).
- **Comments** below the notes, with *Comments | All* on a shared board (*All* puts the card's
  history between the comments). The box to write a comment stays at the bottom of the panel.
- **A new task with details:** **New task** above the list or board (on a phone the round **＋**
  at the bottom right) opens an empty task in the panel, with title, notes, due date and
  priority (and on a board the column), made with *Create*; it then opens as any task.
- **Keys** while the panel has the focus and you are not typing: `e` edit the notes, `c` write a
  comment, `a` assignees (on a list of your own: assign to yourself or not), `l` labels,
  `m` milestone, `d` due date, Esc close. The `?` overlay lists them in the Tasks view; the
  shortcut set *Off* turns them off.
- **Read-only** tasks show the same chips without anything to change.

## Making a task from an email

In the reading pane, **Make task** (in the action bar; on a phone in the *…* menu), or the
keyboard shortcut **Shift+T** (all three shortcut sets: Gmail's own key for it, and free in the
Outlook and Thunderbird sets). A small form opens with the subject as the title: choose the
list and a due date and save. The task links back to the mail.

## Lists

- **Rave's own lists** (a list called *Tasks* is always there): kept in Rave only. Add, rename,
  recolour and delete them in the Tasks view: *Rename list* and *Delete list* are in the **settings
  menu** (the gear beside the list's name, *List settings* or *Board settings*).
- **CalDAV task lists**: open the account's card in Settings → My account → Accounts and turn on **Sync tasks**
  (or tick *Tasks* when adding the account). Rave looks under the account's calendar home for
  collections whose `supported-calendar-component-set` includes `VTODO`: Nextcloud's *Tasks*
  app lists, Radicale's and Baïkal's task lists, iCloud's Reminders lists (older ones, as iCloud
  serves them over CalDAV), Fastmail's. A collection that holds events and tasks (Nextcloud's
  *Personal*, Radicale's default) is a calendar and a task list. A collection that does not say
  what it holds is not taken as a task list. Each list has its own switch on the card.
- **Google Tasks**: on the Google account (Settings → My account → Accounts), turn on **Sync
  tasks**. Google asks you once to allow Rave to see and change your tasks (*Approve access at
  Google*); your calendar access stays as it is. The server's administrator must have enabled the
  **Google Tasks API** and added the `https://www.googleapis.com/auth/tasks` scope to the consent
  screen first (see [Google calendars](calendar.md#google-calendars)); until the API is enabled, the card
  says so and links to the console page that enables it.

Creating new CalDAV or Google task lists from Rave is not there yet: make them in the server's
own app, and they appear at the next sync.

**Adding and finding tasks in a list.** *＋ Add task* at the bottom of a list is the quick way:
type a title and press Enter; the field stays open for the next one, Escape (or leaving it
empty) closes it. **New task** (the round **＋** on a phone) opens the full form instead (see
[the task panel](#the-task-panel)). The search field above the list or board searches only it,
as you type: words in the title or notes (all of them), `#12` for a card number, `label:name`
and `milestone:name` (`none`, or `open` for any open milestone; a name with spaces in quotes).
Done tasks that match are shown unfolded. The search in the lists column still searches all
lists.

## Both ways

Changes made in Rave are written to the server at once; changes made elsewhere come in with the
account's sync (every 15 minutes by default, or *Sync now*), and when you open the Tasks view
for Google.

- **Only what you changed** is written. Everything else in a task (categories, other apps' own
  fields, alarms you did not change, the parts of a repeating task) stays exactly as it was.
- **Changed elsewhere meanwhile**: Rave reads the task again. When the other change was to other
  fields (someone added notes while you renamed it), your change is made on top of theirs. When
  you both changed the same field, nothing is written: you see their version and are asked to
  check and try again.
- **A repeating task** (`RRULE`) shows as one task with its first due date; ticking it off marks
  the whole series done. Its repetition stays on the server as it was.
- **Read-only lists** (a list shared with you to read) are shown but cannot be changed.
- **The link to the mail** is stored in the task as `X-RAVE-MESSAGE` (the Message-ID, with the
  folder and UID as parameters), which other apps keep or ignore. If another app drops it, Rave
  keeps the link it had.

### What Google Tasks can hold

Google Tasks keeps a title, notes, a due **date** (no time of day), done, and subtasks. It has no
priority and no reminders. So for Google lists Rave offers no priority, time or reminder (the
form hides them, and the API refuses them); a task moved into a Google list loses them. The link
to the mail is kept in Rave only.

## Boards

Any list can be shown as a **board** (Kanban): the **List / Board** switch above the list. Rave
remembers per list which one it opens as.

- **Adding cards.** *＋ Add card* at the bottom of a column opens the new-task form with that
  column chosen; the card goes to the bottom of the column. **New task** (the round **＋** on a
  phone) opens it with the first column. A board has no quick-add field: a card always starts in
  the form.
- **Board settings.** The gear beside the board's name opens its menu: *Rename list*, **Edit
  columns**, *Labels & milestones* and *Delete list*, as far as they apply (a synced list is renamed
  and deleted on its account, a [shared board](#shared-boards) is never deleted and only its managers
  change its name, columns, labels and milestones; a member with none of these sees no gear). The
  row under it holds the board's search, first, and its filters.
- **Columns.** A new board has *To do*, *In progress* and *Done*. **Edit columns** renames,
  reorders, adds and removes them (at most 30). Each column can stand for a **status**: *To do*,
  *In progress*, *Done* or *Cancelled*, at most one column each; a column without a status
  needs a name.
- **Moving cards.** Drag a card to another column or to another place in its column. With the
  keyboard: focus a card, then **[** or **]** moves it to the top of the column before or after,
  **Alt+Up** / **Alt+Down** within its column. On a phone each card has a **⋯** menu instead
  (a long press on the card opens it too) with the other columns and *Archive*; the board shows
  one column at a time there, picked with the chips above it. Read-only lists show a board but its
  cards cannot be moved.
- **On a card:** its title with the priority flag beside it, the first two lines of its notes (one
  on a phone),
  the due date, a checklist count ("2/5"), a mark for a task made from a mail, and who it is
  assigned to (a circle each with their initial).
- **Assigned to me.** In any list a task can be assigned to you: *+ Add → Assign to me* in the
  open task (the *Assigned to me* chip takes it off again). This is kept in Rave only (not written to a CalDAV or Google server). On a
  [shared board](#shared-boards) cards are assigned to its members instead. *Assigned to me*
  above a board shows only your cards.
- **What a move changes in the task.** A card moved into a column with a status gets that status
  (iCalendar `STATUS`: `NEEDS-ACTION`, `IN-PROCESS`, `COMPLETED` with the time it was done,
  `CANCELLED`); into *Done* means ticked off. A column without a status keeps the task open and
  writes the column's id as `X-RAVE-COLUMN` into the task. For CalDAV lists this is written to the
  server like any change: only those properties, so everything else in the task stays, and a task
  changed elsewhere meanwhile is merged or reported as a conflict. Other apps see the status
  (Nextcloud Tasks shows *in progress*) and keep the X- property.
- **Google Tasks** keeps only done or not done: moving into *Done* (or *Cancelled*) ticks the
  task off at Google, out of it opens it again; which other column a card is in is kept in Rave
  only.
- **Changed elsewhere.** A status changed in another app (or with the tick box in the list view)
  wins: the card moves to that status's column at the next sync. A card whose column was removed
  shows in the column of its status. Done tasks on a board without a *Done* or *Cancelled* column
  are not shown on it.
- **Order** within a column is kept in Rave only. Cards never moved follow the list's own order
  (by due date) below the ones that were.
- **Archive** (the button on a card when the pointer is over it; on a phone in its ⋯ menu) takes a card off the board; it stays in the list, the
  calendar and search. *Archived* above the board lists them with *Restore*, grouped by
  [milestone](#labels-milestones-and-numbers); moving a card brings it back too.
- **On a phone** the filters above a board (*Assigned to me*, the label and milestone filters,
  *Changed*, *Archived*) are in the **Filters** sheet,
  the button beside the board's search; it counts the filters that are on, and *Clear filters*
  turns them all off. The board's settings menu is beside its name, as on a wide screen.

## Labels, milestones and numbers

Every board has them: Rave's own lists, CalDAV and Google lists, and shared boards.

- **Card numbers.** Each card has a number on its board, shown on the card and in the open task
  (*#12*). Numbers are given in the order cards are made and never given twice on a board (a
  deleted card's number stays used). Writing `#12` in a card's notes links to card 12 of the same
  board: on the card and under the notes (*Refers to*), a click opens it.
- **Labels.** *Labels & milestones* in the board's settings menu names the board's labels and gives each a
  colour (gray, blue, red, green, yellow, purple, pink, orange or teal), at most 50. The open task
  picks them from a list with a search (up to 20 on a card), saved at once; cards show them as
  coloured chips.
- **Milestones** are releases: a name, an optional date, and *Open* or *Released* (at most 50 per
  board). The open task picks one; the card shows it as a small tag.
- **Archive done as release…** above the *Done* column gives every card in it that has this
  milestone or none the milestone (one of the board's, or a new name) and archives them, and marks
  the milestone released on the date given (today by default). Cards in *Done* planned for another
  milestone stay there as they are; the dialog counts both. *Archived* then groups the archive by milestone, newest first:
  "0.14 (12 Dec, 14 cards)", each opening to its cards.
- **Filters** above the board: by label, and by milestone (one of them, *Open milestones* for
  everything planned, or *No milestone*). They combine with *Assigned to me*.
- **Search** (the search over all lists, and `q=` in the API) takes `label:bug`,
  `milestone:0.14` (`milestone:open` for any open milestone, `milestone:none` for none; a name
  with spaces in quotes: `milestone:"Release 1"`) and `#12`, with words or alone.
- **Where they are kept:**
  - **Rave's own and CalDAV lists:** a label is the task's category (`CATEGORIES`) of that name, so
    other apps (Nextcloud Tasks, Thunderbird) see it, and a category named as a label shows as that
    label. Setting labels changes only the categories that are labels; other categories stay. A
    label renamed in Rave renames the category in the list's tasks (on a CalDAV list, on the
    server; a task that cannot be written keeps the old name). A label removed from the board
    leaves the categories in the tasks as they are.
  - **Google lists** have no categories: Rave keeps their labels itself.
  - **Milestones and numbers** of lists that are not shared are Rave's own (never written to a
    CalDAV or Google server). A task moved to another list gets a number there and loses its
    milestone, and keeps its comments. A list kept into one kept earlier (the same list switched
    off and on again) gives tasks whose numbers are taken there new ones.
  - **Shared boards:** the labels and milestones are part of the board (managers change them, as
    columns), and each card carries its labels, milestone and number for everyone on it. Numbers
    are given by the Rave that makes the card; two members making a card at the same moment can
    pick the same number, and then the card whose change reached the chat server later gets a new
    one from its maker's Rave within seconds (by the server's time, not the time a member's app
    writes into the card). A number far above the board's others (more than 1 000 past them, as a
    faulty or hostile app might write) is shown but new cards are not numbered above it; once a
    board's numbers reach the top, new cards take the lowest free number. Cards made before numbers existed are numbered by their maker's Rave (or,
    for cards other apps made, a manager's). Sharing a list takes its labels, milestones and
    numbers along; leaving a board keeps them, the labels becoming the tasks' categories.

## Links between cards

A card can be linked to other cards of the same board by their [numbers](#labels-milestones-and-numbers):
it **is blocked by** another (it waits for it), it **blocks** another, or it is **related to**
another.

- **In the open task**, as chips (*blocked by #12*, *blocks #15*); a click opens them listed by
  kind, *#12* and its title, each opening that card, with an × to remove it. To add one, pick the kind, type the card's number (*12* or
  *#12*; the box suggests the board's cards) and *Add link*. Saved at once.
- **Both cards show it**: *#12 blocks #15* shows on #15 as *Blocked by #12*. A card is **blocked**
  while a card it is blocked by is not done: the card on the board and the row in the list show a
  red *Blocked* mark (its tooltip says by which cards).
- **Done while blocked.** Moving a blocked card to *Done* (dragging, the keys, *Move to…*) or
  ticking it off asks first, naming the open cards that block it; it can still be done.
- **At most 50 links** on a card. A card that was deleted or moved to another list drops out of
  the links that named it (a task moved to another list leaves its links behind).
- **Where they are kept.** A link is stored once, on one of its two cards (*A blocks B* is kept on
  B, as *B is blocked by A*); the other side is worked out when Rave shows the tasks.
  - **Rave's own and CalDAV lists:** as `RELATED-TO` lines that name the other task's UID:
    `RELTYPE=DEPENDS-ON` (RFC 9253) for *is blocked by*, so other apps that know it see it, and
    `RELTYPE=X-RAVE-RELATED` for *related to* (`X-RAVE-BLOCKS` for *blocks*, which Rave reads but
    does not write). Other `RELATED-TO` lines (a parent, a sibling) stay as they are. On a CalDAV
    list a link is written to the server like any change.
  - **Google lists** have nowhere to put them: Rave keeps them itself.
  - **Shared boards:** in the card, as `links: [{"type": "blocked_by", "card": 12}]` (`type`:
    `blocked_by`, `blocks` or `related`; `card`: the other card's number), so every member sees
    them. Sharing a list takes its links along, and leaving a board keeps them (as `RELATED-TO`
    in the list kept).
- **Search** finds a card by its number (`#12`); links are not searched.

## Shared boards

A **shared board** is a board several people work on together. It lives in a Matrix room, so it
needs [chat](chat.md) to be on: either the account of this server's chat or your own Matrix
account. Other Rave users (and Matrix users of other apps) on the board see the same cards,
columns and order.

- **Making one.** The people button above the lists (*New shared board*): a name, the chat account
  it goes on (when you have both), and the people to invite (search, or type a Matrix ID). The
  columns of the board open at the time can be taken along. On this server's chat you can only
  invite people of this server; your own Matrix account reaches anyone.
- **Sharing a list you have.** *Share…* above an open list you can change: the chat account, the
  people, and the board's name (the list's by default). Its open tasks become the cards, in the
  columns and order its board shows (the default columns if it was never shown as a board). Done
  tasks go along only when you tick *Include done tasks*, as archived cards.
  - **A list of Rave's own** becomes the shared board: the same list, the same tasks. Done tasks
    left out move to a list of your own, "*list* (done)". A card has no subtasks, does not repeat
    and carries only due dates every app reads, so when tasks of the list are subtasks (or
    parents) that become cards, repeat, or have a due date a card cannot carry, *Share…* says
    what would be lost and asks before going on; then the subtask links, the repeat rules and
    those due dates go (a subtask left in "*list* (done)" whose parent became a card stands on
    its own). Everything else the tasks held, such as their categories or a start date, stays
    with your copy in Rave but is not shared.
  - **A CalDAV or Google list** is copied: the board is new, and the list stays on its server as
    it is.
  - The cards go out at the chat server's pace (a busy server takes a while for a long list);
    *Sharing… 12 of 23* shows above the board until they are all there, and carries on after a
    reload or a restart. A card the server cannot take yet is tried again, as any change is.
  - A list with more than 2 000 tasks to share, or with a task over a card's limits (below), is
    refused before anything is made; shorten those tasks first.
- **Invitations** show above the lists, with *Join* and *Decline*. Joining adds the board to your
  lists, under the chat account. Board rooms don't show in Chat; find them under Tasks. The chat
  list has a line for a pending invitation that leads here, and a board you join (here, through
  its address in Chat, or by accepting it in another Matrix app) brings a notice, *"Garden" is
  now under Tasks*, with *Open*.
- **Working on it** is the same as on any board: add, change, move, archive and delete cards,
  rename the board and edit its columns. A change is shown at once and sent in the background; a
  small clock on a card means the chat server has not confirmed it yet (it is retried if the
  server is away). When two people change the same card at the same time, changes to different
  fields are both kept; when both changed the same field, the first one the server took wins and
  the other person is told. Two people moving the same card to different columns at the same
  time: the first move stays, and the other person is told who moved it and where it stays
  (*Anna moved "Fix login" at the same time; it stays in In progress*).
- **Assignees.** The open card's people chip opens the board's members (and anyone invited) to
  search and pick: who the card is assigned to, saved at once and shown on the card for everyone. Only Matrix IDs count as
  assignees; anything else another app wrote there is left out. *Assigned to me* above
  the board shows only yours. The change notice says who it was assigned to. A task of yours
  assigned to you in a list you share stays assigned to you on the board, and when you leave a
  board your cards stay assigned to you in the list kept.
- **Reminders and mail links** stay your own: they are not shared with the board.
- **Roles** follow the room's power levels: **Owner** (everything), **Manager** (rename, columns,
  invite, remove people, change notices), **Member** (cards), **Viewer** (read only). The people
  button above an open board lists who is on it, with their role; owners change roles there.
- **Change notices.** By default the board posts a short, grouped note to its room when cards are
  added, moved, done or deleted (at most one per board a minute), so people in other Matrix apps
  see what happened. Managers can switch them off in the board's people dialog.
- **Leaving** keeps the cards: they stay in Rave as a list of your own. The last owner of a board
  others are still on chooses: leave it without an owner, or close it (everyone else is removed).
- **Privacy.** Cards on a shared board are stored on the Matrix servers of everyone on the board
  and are **not** end-to-end encrypted (they are room state); the admins of those servers can read
  them. Don't put passwords or private details in cards. On this server's own chat, a board is
  shared only with people on this Rave server. Other Rave users who are not on a board cannot see
  it.
- **Limits:** 50 shared boards per user; 2 000 cards on a board (5 000 ever made, since a card id
  cannot be reused; cards other members' apps add past that are not shown); a card's title up to
  200 characters, its notes up to 8 000, 16 KB in all.
- **Agents (MCP)** with the task scopes work on shared boards as on any list: they read the
  cards and add, change, move, assign and delete them as the token's user, and `claim_task`
  takes a card only if no one has it yet (see [For agents](#for-agents-mcp)).
- **Labels, milestones and numbers** work as on any board (see
  [Labels, milestones and numbers](#labels-milestones-and-numbers)); only managers change the
  board's labels and milestones and use *Archive done as release…*. What other members' apps
  send is checked: label and milestone ids as column ids, names up to 60 characters without
  control characters, colours only from the palette (another colour shows as gray), at most 50
  labels and 50 milestones on a board and 20 labels on a card, numbers 1 to 1 000 000 000;
  anything else is left out. A card's [links](#links-between-cards) are checked the same way:
  only the three types and card numbers 1 to 1 000 000 000, each once, at most 50; anything else
  is left out and the card is shown without it.
- **Not yet:** the calendar filter, and a scope of its own for agents on shared boards. The board
  format is not published for other apps yet.

### Changes since you last looked

On a shared board, cards someone else changed since you last looked are marked:

- A dot and a short reason under the card's title: *New*, *Assigned to you*, *Moved from Next*,
  *2 new comments* or *Edited* (several when several happened); who did it shows when you point
  at it. The card has a coloured edge, and each column's header counts its changed cards (on a
  phone, a dot on the column's tab).
- **Changed (N)** above the board shows only the changed cards (with the other filters, like
  *Assigned to me*); clicking a column's count of changed cards turns it on too. When none are
  left (all opened or seen), it turns itself off.
- **Opening the card** takes its mark away. **Mark all as seen** above the board takes them all
  (on a phone, *N changed · Mark all read* above the cards: the count shows only the changed
  cards, *Mark all read* takes all the marks).
- The **Tasks icon** counts the changed cards on all your shared boards, like the unread count on
  Mail. It updates as changes come in; nothing is pushed to your devices for it. From mail or
  another view, clicking it (or tapping the Tasks tab on a phone) shows Tasks as you left it. Once
  you are in Tasks, with a count a click opens the next board with changes, as a board with
  **Changed** on; click again for the board after it. Without one it goes back to mail as before.
- **Right-click** the Tasks icon (long press on a phone) for **Mark all as seen**, which asks first
  and then marks every shared board as seen, and for each board with changes (*Open Garden (3)*).
- Rave keeps what you have seen on the server, so your phone and your computer agree.
- **Someone else** is another member, or an AI agent or script working with your own account
  (MCP): an agent's card changes carry `"via": "agent"` in the card's events and its comments
  `"se.sensnology.rave.via": "agent"`, and other members' Rave sees them as yours. Your own
  changes are never marked.
- *Edited* is a change of the title, notes, due date, priority, labels, milestone, links or other
  people's assignments; a card renumbered or getting its comment thread is not. A card moved back
  to the column you last saw it in is not marked as moved. Archived cards are not counted.
- Agents see the same in `list_tasks` (`change`; see [For agents](#for-agents-mcp)); reading it
  marks nothing as seen.

## Comments

The open task has **Comments** at the bottom of its panel, the newest last.

- **On a shared board** a card's comments are a conversation in the board's chat room, **end-to-end
  encrypted** like any message there (unlike the card itself). Everyone on the board reads and
  writes them, also from other Matrix apps:
  - In Element and other Matrix apps, a card's comments are an ordinary **thread** under a short
    note, *Comments on "Fix login"*, that Rave posts to the room at the card's first comment. A
    reply written in that thread shows on the card in Rave.
  - The composer is the chat's: formatting, emoji, **@mentions** of the board's members, files,
    pictures and voice clips (sent encrypted, as in chat). The files of a card's comments are listed
    under **Files**, where every member can open them.
  - **All** (beside *Comments*; off at first) puts who added, renamed, moved, assigned, archived or deleted
    the card, and when, between the comments. It is read from the room, where every change of a
    card is kept.
  - You can delete your own comments.
- **On any other list** comments are kept in Rave only (text, no files).
- **Counts.** A card on the board shows how many comments it has (💬 3) beside its checklist, and
  tasks in the API and for agents have `comment_count` and `last_comment_at`. On a shared board
  Rave counts the comments it has seen arrive in the room (deleted ones taken out) and recounts a
  card whenever its comments are read, so it never asks the chat server per card.
- **Notifications.** *Notifications* in the board's people dialog sets how much of each shared
  board you are told about, as a notice in the open Rave and a push to your devices (Settings →
  Notifications):
  - **Only me** (the default): when someone else assigns a card to you, comments on a card assigned
    to you or made by you, or @mentions you in a comment; once per change, never for your own
    changes or your agents', and at most one a minute per member and board (the rest of a burst is
    not told).
  - **Everything**: that, and also everyone else's changes on the board, bundled: at most one
    notification per board every 10 minutes, summing up who did what (*Alex moved 3 cards,
    commented on #42*). A card added, changed, moved to another column, archived, restored or
    deleted counts, and a comment; reordering within a column does not. Changes your agents make
    with your account count too (marked *(agent)*), your own direct changes never. The first change
    after a quiet time waits a minute for the rest of its burst. What you were already told on its
    own (assigned to you, a comment on your card, a mention) is left out; what the once-a-minute
    limit held back is in the bundle. The notice opens the card when the bundle is about one card,
    else the board. Bundles waiting when Rave restarts are not sent.
  - **Off**: nothing from that board.
- **Agents** read comments with `list_task_comments` and add them with `add_task_comment` (see
  [For agents](#for-agents-mcp)).

### Activity

**Activity** above a shared board opens its activity log: every card's history (as a card's *All*
shows it) and comments together, the newest first, each row with the card's title, who, what and
when. Older entries load as you scroll. Filter by kind (*New*, *Moved*, *Comments*,
*Assignments*, *Deleted*, *Edited*: title, notes, due date, priority or labels, *Archived*:
archived or restored) and by person; changes and comments an agent made for its user are marked
*agent*. A row opens its card; a card that is no longer on the board is shown but cannot be
opened. On a wide screen the log is the side panel (closing a card opened from it goes back to
it); on a phone it fills the screen. It is read from the board's room, a page at a time, so a
long history costs nothing until you scroll to it.

A line marks **since your last visit**: what came after the last time you had the board open, on
any of your devices, is above it. The visit is noted when you open the board (and again every
couple of minutes while it stays open), so the line stays put while you are on the board and
moves on the next time you come back; the first time you open a board there is none. A visit is
not *Mark all as seen*: the marks on the cards stay until you open them or mark them seen.

**How a card's thread is made** (for other Matrix apps and bots): the root is an `m.notice` with
`"se.sensnology.rave.card.thread": {"card": "<card id>"}`, and the card's state event
(`se.sensnology.rave.card`) gets the root's event id as `thread`. Comments are messages with
`"m.relates_to": {"rel_type": "m.thread", "event_id": "<root>"}`. An agent's comment carries
`"se.sensnology.rave.via": "agent"`. When two members start a card's thread at the same moment, the
card names one root and Rave shows the comments of both together. Rave takes a root notice only
from a member who may change cards, for a card the board has, and not one sent inside a thread;
a card keeps the root it names and at most two others.

## When a list goes away: tasks are kept

Tasks never just vanish from Rave because their source went away:

- **A list deleted on the server** (no longer listed, or answering 404/410), **a list switched
  off**, **Sync tasks switched off**, or **the account removed**: its tasks stay in Rave as a
  list of Rave's own named "*list* (from *account*)", fully editable. Nothing is deleted on the
  server.
- Switching off and removing the account ask once: **Keep the tasks in Rave** (the default) or
  **Remove them from Rave** (they stay on the server).
- A server that cannot be reached (*Couldn't reach the task server*), or that answers with an
  empty list of lists or a listing cut short at 100 lists, changes nothing.
- Turned on again, the list is synced afresh: the kept copy stays as it is, next to it. Kept
  again later (off with *Keep*, on, off again), the list joins that same copy instead of making a
  second one; tasks the copy already has (the same UID) stay as they are there.
- A kept copy is made only while there is room: 100 lists of Rave's own and 200 MB of kept tasks
  per user. Past that the list stays on the account, switched off with its tasks, and the card
  says why.

(Contacts from address books work differently: an address book switched off leaves Rave. Google
Contacts ask, as tasks do; see [Google calendars](contacts.md#google-contacts).)

## Limits

20 000 tasks per list, 50 MB of tasks per account, 1 MB per task; titles up to 1 000 characters,
notes up to 50 000; 100 task lists per account and 100 lists of Rave's own.

## In the demo

The demo has Rave's own lists (with a few example tasks), also as boards: *Website relaunch*
on columns of its own, with labels, a released milestone whose cards are in the archive, an open
one, links (one card blocked by two others), checklists, priorities and comments, and a small
*Garden project* on the default columns. Visitors can try all of it (labels, milestones,
*Archive done as release…*, links and comments included); like everything in the demo it is
shared by every visitor until the hourly reset. CalDAV and Google lists and shared boards are
not available there.

## For agents (MCP)

`list_tasks`, `get_task`, `create_task` (also from a message), `complete_task`, `update_task`,
`update_tasks`, `claim_task`, `delete_task`, `set_board_columns`, `set_board_labels`, `set_board_milestones`,
`release_board`, `list_task_comments` and `add_task_comment`, with the scopes `tasks.read` and `tasks.write`. Making a task from a message needs `mail.read` as well,
and a token without `mail.read` sees no mail link on tasks. `list_tasks` shows the first 1,000 characters of a task's notes (marked `notes_truncated`); `get_task` gives one task with its notes whole, and `update_task` refuses to write the cut part back over longer notes. See [AI agents](mcp.md).

Agents can work on [boards](#boards): `list_tasks` gives a board's columns (id, name, the status
they set) and each card's column and position in it, or that it is archived. `create_task` and
`update_task` take a `column` (its id or name) and a `position` (`top` or `bottom`) and move the
card as dragging it does, so the status, `X-RAVE-COLUMN` and the list's server change the same
way. `update_task` with `archived` archives a card or brings it back, as the board does.
`set_board_columns` adds, renames, reorders and removes columns as *Edit columns* does
(on a shared board, managers only). This works on shared boards too.

**Assignees and claiming.** `list_tasks` shows who each task is assigned to (`assignees`:
Matrix IDs on a shared board, `"me"` on other lists) and `assigned_to_me`. `update_task` sets
or clears them (`assignees`: Matrix IDs of the board's members or `"me"`; `[]` or `null` for no
one). `claim_task` is for agents that pick up work: it assigns the task to the token's user only
if no one has it yet (or they have it already), else it changes nothing and answers `taken`
with who has it; `start: true` (or a `column`) then moves the card to the in-progress column.
Claims on one Rave server are checked one at a time, also between different users of that
server, so two agents claiming the same card get one `claimed` and one `taken`. Across Matrix
servers a claim cannot be made conditional (the room takes the last write): the later writer's
Rave sees at the homeserver's echo that another claim came in between, puts it back and reports
the card as taken. `claim_task` waits for that echo (up to about ten seconds), then reads the
card from the user's homeserver before it answers `claimed`; it answers `unconfirmed` if the echo
has not come or the card could not be read. A claim through another server that has not reached
the user's homeserver yet can still win later, so `claimed` is not a lock. A token with `tasks.read` only cannot claim.

**Comments.** `list_task_comments` (`tasks.read`) gives a task's comments, oldest first: the
author (a Matrix ID on a shared board, `"me"` elsewhere), the time, the text, an attached file's
name, type and size, who it mentions and whether an agent wrote it. Other members wrote them, so
they come as untrusted data. `add_task_comment` (`tasks.write`) adds one as the user: on a shared
board into the card's thread, marked as an agent's (`mentions` notifies those members); elsewhere
in Rave only. `list_board_activity` (`tasks.read`) gives a shared board's [activity](#activity),
newest first, filtered by `kinds` and `person`, with a `cursor` for older entries; titles and
comments come as untrusted data.

**Labels, milestones and numbers.** `list_tasks` gives each task its `number`, its `labels` and
its `milestone` by name, and each list its labels (name, colour) and milestones (name, date,
`open` or `released`); it filters by `label`, `milestone` (`none`, or `open` for any open one)
and `number`, so an agent can list the cards of milestone `0.14` (with `status: all`) to draft
release notes. `create_task` and `update_task` take `labels` (names or ids; `[]` or `null`:
none) and `milestone` (a name or id; `null`: none). `set_board_labels` and
`set_board_milestones` set a board's definitions as *Labels & milestones* does, and
`release_board` does *Archive done as release…* (all three on a shared board for managers
only; it takes the Done cards of that milestone or none, as the app does).

**Board upkeep.** `update_task` takes `notes_append` to add a line to a card's notes without
reading them first (applied to the notes as they are then; on a shared board only the notes go
to the room). `update_tasks` makes up to 50 `update_task` changes in one call, counted once
against the token's rate limit, each reported on its own. `list_tasks` pages with `cursor` and
`next_cursor` (200 at a time, by list and card number) and filters `archived` (`include`, the
default, `exclude` or `only`). Names come from the board, written by its members: they are given to the agent inside the
untrusted block only.

**Links.** `list_tasks` gives each task its `links` to other cards (`type`, the other card's
number as `card`, and whether it is `done`) and `blocked`; `update_task` sets them (`links:
[{type, card}]`, all of them; `[]` or `null`: none), as the open task does. An agent moving a
blocked card to *Done* is not asked: it sees `blocked` first.

## Webhooks

Settings → Webhooks can tell another service (Home Assistant, n8n, a script) when a task is
added, changed, done or deleted, in your lists and on shared boards, also by other members of a
board. See [webhooks](webhooks.md#task-events).

## API

| | |
|---|---|
| `GET /api/tasks/lists` | the lists shown |
| `POST /api/tasks/lists`, `PUT`/`DELETE /api/tasks/lists/{id}` | Rave's own lists; `PUT` also `view: list\|board` for any list |
| `GET`/`PUT /api/tasks/lists/{id}/board` | the list as a board (columns, cards in order with `column`, `order_key`, `archived`); `PUT` sets the columns: `columns: [{id?, name, role?}]` in order, no id for a new one, `role`: `todo`, `in_progress`, `done` or `cancelled` |
| `PUT /api/tasks/lists/{id}/labels` | `labels: [{id?, name, color}]`, all of them in order (no id: a new one); returns the board (`labels`, `milestones`, cards with `number`, `labels`, `milestone`) |
| `PUT /api/tasks/lists/{id}/milestones` | `milestones: [{id?, name, date?, state?: open\|released}]`; returns the board |
| `POST /api/tasks/lists/{id}/release` | *Archive done as release…* (the Done cards of that milestone or none): `{milestone, date?}` (an id or name; a new name makes one) → `{board, archived}` |
| `PUT /api/tasks/{id}/place` | `column` with `after` or `before` (a card id; neither: the bottom) moves a card; `archived` takes it off the board or back; returns the board |
| `GET /api/tasks?list_id=&status=open\|completed\|all&due_from=&due_to=&q=&label=&milestone=&number=` | tasks (`q`: words in the title or notes, any case, and `label:`, `milestone:`, `#12`; all lists unless `list_id`; at most 200 hits; `label`, `milestone`, `number`: the same filters without the limit) |
| `POST /api/tasks`, `PATCH`/`DELETE /api/tasks/{id}` | create (`mail: {folder_id, uid}` to make it from a mail), change only the fields given (`list_id` moves it; `assignees`: Matrix IDs of a shared board's members or `"me"`, `[]`/`null` for no one; `labels`: ids or names, `[]`/`null` for none; `milestone`: an id or name, `null` for none; `links`: `[{type: blocks\|blocked_by\|related, card}]`, all of them, `[]`/`null` for none; or `labels_add`/`labels_remove` and `links_add`/`links_remove` to change them on what the task has then, keeping others' changes made meanwhile; `notes_append` adds a line to the notes as they are then, not with `notes`), delete; tasks have `assignees`, `assigned_to_me`, `number`, `labels` (ids), `milestone` (an id), `links` (`[{type, card, id, title, done}]`, both sides), `blocked`, `comment_count` (comments, deleted ones not counted) and `last_comment_at` (the newest one's time, RFC 3339 UTC, or `null`) |
| `GET /api/tasks/{id}/mail` | where its mail is now |
| `POST /api/tasks/boards` | a new shared board: `{name, account?: main\|external, people?: [Matrix IDs], columns_from?: list id}` → `{list}` |
| `POST /api/tasks/lists/{id}/share` | share a list as a board: `{name?, account?, people?, include_done?}` → `{list, copied}` (`copied`: a CalDAV or Google list, copied); `list.shared.sharing: {sent, total}` while its cards go out; 422 `BOARD_TOO_MANY` or `BOARD_TOO_LONG` past the limits |
| `GET /api/tasks/boards/invites`, `POST /api/tasks/boards/invites/{room}/join\|decline` | board invitations |
| `GET`/`POST /api/tasks/lists/{id}/members`, `PUT`/`DELETE /api/tasks/lists/{id}/members/{user}` | who is on a shared board; invite `{user}`; set `{role: owner\|manager\|member\|viewer}`; remove |
| `PUT /api/tasks/lists/{id}/sharing` | `{notices: bool}` |
| `GET`/`POST /api/tasks/{id}/comments`, `DELETE /api/tasks/{id}/comments/{comment}` | a task's comments `{shared, room, account, thread, comments}`, oldest first; add `{body, formatted?, plain?, mentions?}` (Markdown, at most 4 000 characters); delete one of a list that is not shared (a board's comment is deleted as a chat message) |
| `POST /api/tasks/{id}/comments/thread` | a card's thread root `{room, account, thread}`, started if it has none (files go through `POST /api/chat/rooms/{room}/attachments` with `thread`) |
| `GET /api/tasks/{id}/history` | a card's changes from the room `{history: [{sender, sender_name, ts, action, …}]}` |
| `GET /api/tasks/lists/{id}/activity` | a shared board's activity log, newest first: `?from=` (the `next` of the page before), `limit` (default 50, at most 100), `kinds` (comma-separated: `created, moved, comment, assigned, deleted, edited, archived`), `sender` (a Matrix ID) → `{entries: [{event_id, sender, sender_name, own, ts, action, kind, card, task_id, title, via, …}], next}`; `task_id` null for a card no longer on the board, `next` null at the board's start |
| `GET`/`PUT /api/tasks/lists/{id}/notify` | `{level}`: a shared board's notifications for you, `off`, `me` (the default) or `all` (`GET` also gives `enabled`; `PUT {enabled}` still works, on is `me`) |
| `POST /api/tasks/{id}/seen`, `POST /api/tasks/lists/{id}/seen` | a card's changes by others seen (`{seen}`: it had some), or the whole board's (*Mark all as seen*); tasks have `change` (`{new, assigned, moved_from, comments, edited, by, agent, at}`, or none) and shared lists `shared.changed` (cards changed by others since you last looked) |
| `POST /api/tasks/lists/{id}/visit` | you have the shared board open: the visit is noted → `{previous}`, the visit before (ms, from any of your devices; null: the first), where the activity log's *since your last visit* line goes |
| `POST /api/tasks/lists/{id}/leave` | `{mode?: leave\|close}` (the last owner: 409 `BOARD_LAST_OWNER` without it) → `{kept}` |
| `PUT /api/calendar/caldav/{id}/tasks`, `PUT /api/calendar/caldav/{id}/task-lists/{list}` | `{enabled, keep}` |
| `PUT /api/tasks/google/{account}`, `PUT /api/tasks/google/{account}/lists/{list}` | `{enabled, keep}` |
| `DELETE /api/calendar/caldav/{id}?tasks=remove`, `DELETE /api/calendar/google/accounts/{id}?tasks=remove` | remove the account and its tasks from Rave (default: keep them) |

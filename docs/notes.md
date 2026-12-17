# Notes

Notes is a notebook next to your mail, inspired by [Trilium](https://github.com/TriliumNext/Trilium):
a tree of notes at any depth, where every note can have notes below it and one note can sit in
several places at once. It is on unless the administrator turns it off (`NOTES_ENABLED`, see
[configuration](configuration.md)); the demo has no Notes.

<p align="center">
  <img src="screenshots/notes-phone.webp" alt="Notes on a phone in the dark theme: the Launch plan note with its tag, the formatting bar, a Mermaid flowchart and a checklist, and the path bar showing the note is in two places, above the bottom bar with Mail, Notes, Calendar, Tasks and Files" width="22%">
  &nbsp;
  <img src="screenshots/notes-desktop.webp" alt="Notes on the desktop in the dark theme: the tree with projects, meeting notes and the journal of day notes, three tabs, and today's day note with a checklist, a Mermaid flowchart and a table; beside it the day notes calendar and the day's agenda" width="73%">
</p>

## The Notes view

Open **Notes** in the navigation (on a phone, from the tab bar or *More*). On the left is the
tree, with *New note* (its ▾ makes a note from a [template](#templates)), *Today* and the
[jump box](#jump-to-a-note)'s compass above it and **Trash** (with a count) below the last note. On
the right is the side panel with the calendar of your day notes and the note's details; open or
close it with the panel button in the note's header (or *Day notes* under the tree). Drag the
edge of the tree or of the side panel to make it wider or narrower; the widths and whether the
side panel is open are remembered. On a narrower screen (below 1100 pixels, such as a tablet or
an unfolded phone) the side panel opens over the note instead of beside it. On a phone the tree
and the calendar are in the ☰ drawer and the ＋ button makes a new note.

- **The tree** loads one level at a time as you open branches. Drag a note onto another note to
  put it inside, or to the top or bottom edge of a note to put it before or after it. Each note's
  menu (⋯, or a right click) has *Open in new tab* (not on a phone), *New note inside*, *New
  note from template*, *Rename*, *Move to…*, *Also put in…* (a clone), *Prefix…*, *Set icon…* and
  *Remove icon*, *Use as template*, *Export as Markdown*, *Remove from here* (for a note in
  several places) and *Delete*. On a phone, where there is no dragging, use *Move to…*.
- **A note opens ready to edit.** Its title is at the top of the text (click it to rename; Enter
  goes on into the text). Opening a note never changes it. The toolbar has the text style
  (paragraph, headings), bold, italic, underline, text colour, highlight, *Remove colour*, *Remove
  formatting*, lists and checklists, links, pictures (pasted, dropped or picked, from Files or
  Immich too, saved as attachments of the note; see [Attachments](#attachments-and-pictures)),
  *Insert from Files*, tables (add or delete rows and columns, merge and split cells, header rows
  and cells), and undo and redo; strikethrough, inline code, indent, quotes, code blocks with
  their language and horizontal rules are beside them on a wide screen and under ⋯ on a narrow one
  (on a phone *Table*, *Remove colour* and *Insert from Files* are under ⋯ too). Typing `/` at the
  start of a line or after a space opens the **slash menu**: headings 1–3, bullet, numbered and
  check lists, a quote, a code block, a Mermaid diagram, a table, a horizontal line, *Link to a
  note* (pick it by title; it goes in as `[[Title]]`) and *Insert image*. Type after the `/` to
  narrow it, choose with ↑/↓ and Enter or the mouse; Escape closes it and leaves the `/`. Mermaid
  diagrams are drawn in the text (and drawn again in the new colours when Rave switches between
  light and dark); *Edit source* shows their code. A diagram never loads anything from another
  site: one with a picture node (`img:`) or a `url(…)` in its settings is shown as its code, and
  its links do nothing. In a code block the toolbar has a language
  dropdown (plain text, Mermaid and common languages; *Other language…* takes any name). When a
  note starts with a diagram, code block or table, ↑ from its top (or a click above it) adds an
  empty line above it to write in.
- **Links** open with Ctrl+click (⌘+click on a Mac) or a middle click, or with the *Open* button
  the toolbar shows when the cursor is in a link: a link to another note or a `[[Title]]` opens
  that note (Ctrl+click and a middle click in a new [tab](#tabs), *Open* in the tab shown), a link
  to an attachment or a file of My files opens it in the viewer, a link to the web opens in a new
  browser tab.
- **Markdown** (in the header) switches to the note's Markdown text. A note the editor cannot
  show exactly as it is (for example a picture from another site, a link with a title, a table
  column's alignment, or a link the editor does not keep) opens as Markdown text instead, and says
  so, so nothing in it is lost; so does a note open in the editor when a newer version like that
  arrives from elsewhere. Code notes are
  edited as text; notes of a type Rave does not show yet are read only.
- **Saving is automatic**, a moment after you stop typing and when you leave the note; the
  header says *Saved*, *Saving…* or *Not saved yet*. If the note was changed somewhere else in
  the meantime (another device, an agent), a notice says so: your text is already kept as a
  revision, and you can *Show the newer version* or *Keep my text as a new note* beside it (what
  you type while the notice shows is kept as a revision too). A save that fails (offline, the
  server away) is tried again, and at once when the device is back online. Closing the tab still
  saves; only when a very large change is not saved yet does the browser ask first.
- **Tags** are added and removed in the header.
- **The note's ⋯ menu** has *Find in note* (also Ctrl+F), *Attachments* and *Revisions* (in the
  details), *Export as Markdown*, *Print or save as PDF*, *Hidden from agents*, *Set icon…* (or
  *Change icon…*) and *Remove icon*, *Use as template* (and, for a template, *Template for day
  notes*) and *Delete*.
  Delete puts the note in the trash at once, with *Undo* in the message that follows.
- **The path bar** at the bottom shows where the note is (Home › … › note; click a part to go
  there). A note in several places has a *N paths* menu to pick another. On the right are when
  the note was made and last changed (point at a date for the full date and time; on a narrow
  window only the change, and on a phone neither), and the count of tags and attributes and ⓘ open the details.
- **Details** (ⓘ) shows the note's outline (its headings H1–H4, indented by level, when it has
  any: click one to scroll there; it follows as you type), its places, its attachments (add,
  download, delete), the notes that link here, and its revisions: open one beside the note to
  see it and copy from it, *Restore* it, or pin it to keep it.
- **Pasting** text copied from a code editor or a dark web page leaves out the editor theme's
  plain text and background colours (greys that are very light or very dark), which would make
  the text unreadable in the other light or dark mode; real colours stay.
- **Today** opens (or makes) today's day note. The days in the calendar that have a day note are
  marked; click one to open it. A note with no text of its own lists the notes inside it.
- **Search** above the tree searches all notes (see [Search](#search)); clear it to go back to
  the note you had open.
- **Trash** lists deleted notes with how many notes went with them: restore one, delete it for
  good, or empty the trash.

Import from Trilium and export of the whole notebook are in **Settings → Notes**.

## Tabs

The notes you open are tabs above the note, as in Trilium, so you can keep several open and go
back and forth:

- Opening a note from the tree, a link, search or the calendar shows it in the **tab you are
  in**, unless that tab is pinned, or the note is open in another tab already (that tab is shown).
- **Ctrl+click** (⌘+click on a Mac) or a **middle click** on a note in the tree, in search, among
  the notes inside a note, or on a link to a note opens it in a **new tab** behind the one shown;
  with Shift as well the new tab is shown at once. **＋** after the tabs opens an empty tab;
  the next note you open goes there.
- **Close** a tab with its ×, a middle click on it, or Alt+W. Drag tabs to put them in another
  order.
- **Right-click a tab** for *Pin tab* (pinned tabs are first, compact, and keep their note),
  *Close*, *Close other tabs*, *Close tabs to the right*, *Close all tabs* (these three leave the
  pinned tabs; close one of those on its own) and *Reopen last closed tab* (also Alt+Shift+T).
  Alt+← and Alt+→ go to the previous and next tab (see
  [keyboard shortcuts](keyboard-shortcuts.md#notes)).
- **Each tab keeps its place:** going to another tab and back finds the note as you left it,
  scrolled where you were, with what you were typing (it is saved as usual meanwhile).
- The tabs, their order, which are pinned and which is shown are remembered **on this device**
  (like the widths of the panes) and come back when you reload or open Notes again. The address
  in the browser is the shown note's, so a link to it or a reload opens that note; to have a note
  in another browser window, open its address there. A deleted note's tab closes; a moved note's
  tab stays.
- On a phone there are no tabs: a note opened replaces the one shown.

Links in a note go only to the web (`http`, `https`), mail (`mailto`), other notes and the note's
attachments; any other link (such as `javascript:`) is shown as plain text. Pictures from other
sites are not loaded (no tracking pixels): their description is shown instead.

## Jump to a note

**Ctrl+J** (⌘+J on a Mac) in Notes, the compass above the tree, or *Jump to note* in the command
palette opens the jump box, as in Trilium: type part of a title and the notes that match show
at once, best first (the title itself, then titles that start with it, words that start with
it, titles that hold it, and titles with its letters in order), the most recently changed first
among equals; with nothing typed it lists the notes changed last. Each one shows its icon and
where it is, to tell notes of the same title apart. ↑/↓ and **Enter** open the note in the tab
you are in, **Ctrl+Enter** (⌘+Enter) in a new tab; a click opens it too (Ctrl+click or a middle
click in a new tab behind). Ctrl+J again or Escape closes it.

<p align="center">
  <img src="screenshots/notes-jump-desktop.webp" alt="The jump box (Ctrl+J) over a day note: "de" typed, matching notes listed best first with their icons and where they are in the tree" width="100%">
</p>

## Notes and the tree

- A note has a title and a text in **Markdown** (headings, lists, `- [ ]` checklists, tables,
  code). A small set of HTML is kept where Markdown has no way to say it: text colour and
  background (`<span style="color:…">`), `<mark>`, `<sub>`, `<sup>`, `<u>`, and tables with merged
  cells. Any other HTML is saved as plain text, so nothing in a note can run. The editor writes
  the same Markdown and HTML, so what it shows is what is saved.
- A **code note** holds source code in a language instead of Markdown.
- Notes are ordered by hand below their parent; move them anywhere, as long as a note does not
  end up below itself.

## Icons

Give a note an emoji as its icon with *Set icon…* in its ⋯ menu or the tree's menu: it shows in
the tree, the tabs, the path bar, search and beside the title (click it there to pick another).
*Remove icon* goes back to the plain note icon. A note imported from Trilium with one of
Trilium's common icons (a folder, a book, a calendar, a star…) shows a matching emoji until you
pick another.

## Templates

Any note can be a template: tick *Use as template* in its ⋯ menu or the tree's menu (a small
template mark shows in the tree). Then *New note ▾* beside the search, or *New note from
template* in a note's tree menu (to make it inside that note), lists your templates; picking one
makes a new note with the template's text, icon, tags and a copy of every note below it, titled
after the template. The template stays a normal note: change it any time, and new notes follow
it (notes made before do not change). Templates imported from Trilium (its `#template` label)
work as they are.

A template can also be the **template for day notes** (in its ⋯ menu): *Today* then makes each
new day note from it, with the day's title. Only one note is the day notes' template at a time.

## One note in several places (clones)

Put a note in another place too and it is the *same* note there, not a copy: a change shows in
every place. Each place can have its own **prefix** shown before the title. *Remove from here*
takes the note out of one place; removing its last place puts it in the trash.

## Links and backlinks

Link to another note with `[text](note:<id>)` (what the editor writes) or `[[Title]]`; the slash
menu's *Link to a note* picks the note by title and writes `[[Title]]` (or `[[<id>|Title]]` when
another note has the same title). Every note
knows which notes link to it (its *backlinks*). Links inside code do not count.

## Tags

Notes use the same tags as mail and Files.

## Day notes (the journal)

Each day can have its own note, made on first use under *Journal → year → month* (for example
*Journal → 2026 → 12 - December → 16 - Wednesday*).

- **Agenda.** With a day note open, the side panel shows that day's calendar events under the
  calendar: all-day events first, then by time, each with its calendar colour. It is live: it is
  read from your calendars (and refreshed every minute, like the Calendar), not copied into the
  note, and it is left out on a day without events. Click an event to open it in the Calendar.
  *Insert agenda* puts the events into the note as a list at the cursor, when you do want them
  in the text. On a phone the agenda is in the ☰ drawer below the calendar.
- **Open in Calendar** in a day note's ⋯ menu shows its day in the Calendar.
- **From the Calendar:** days with a day note have a small note mark (next to the day's number
  in the month, at the corner of the day's header in the week); click it to open the note.
  Right-click a day, a week view's day header or a time slot and choose *Open day
  note* to open that day's note, which is made (from the day notes' template, if you have one)
  when it is not there yet.

## Revisions

While you edit, what the note said before is kept as a revision every ten minutes, when another
device or an agent changes it, when a save takes a lot away (more than 500 characters, or 30 %
of a note), and always before a revision is restored. An agent writing to a note several times
in a row makes one revision, not one per write. An empty note (a title only) and a text that is
the same as the newest revision are not kept again. Old revisions thin out like Files versions:
everything from the last day, one a day for 30 days, then the newest 20; pin one to keep it.
If a note changed elsewhere since you opened it, your save is not lost: it is kept as a revision
(once, when the same save is sent again) and you are told. These conflict revisions are kept for
30 days, the newest 20 of a note, unless you pin them.

The list shows each revision's size (or *empty*). The eye opens a revision in the details panel,
in place of the details, while the note stays open for typing beside it: select parts of the old
text and copy them over, or *Copy all* to put its Markdown on the clipboard. *Restore* (asked
first) replaces the note with it; it is not offered when the revision is the same as the note now.
The back arrow returns to the details. On a phone the revision opens in the details sheet.

## Trash

Deleting a note puts it in the trash with the notes below it, except those that also sit
somewhere else. *Restore* brings them back where they were (at the top when that place is gone), and a note that
sits below them too comes back with them even when another deleted note took it into the trash.
After 30 days the trash is emptied.

## Attachments and pictures

Pictures and files in a note are kept in the same store as Files and count in your Files storage
quota. Pictures are shown in the note; a link to another attached file is shown with a clip and
opens in the viewer (pictures, PDF, office documents, text; others are downloaded). Ctrl+click
(⌘+click on a Mac) or a middle click on it in a note you read opens it in a new browser tab.

- **Insert image** (in the toolbar) takes a picture from your computer, or, with Files on,
  **From Files**, and with an Immich server connected (Settings → Accounts), **From Immich**. A
  picture from Files becomes an attachment that shares the file's bytes: it is not copied and not
  counted twice in your quota, and the note keeps it if the file is later changed, moved or
  deleted. A photo from Immich is fetched by Rave (the original, or for a HEIC photo Immich's
  JPEG of it) and counts in your quota like an upload.
- **Insert from Files** (the folder button beside it) picks any files of My files, of any size.
  *Attach* makes each an attachment of the note in the same way (a picture is shown in the text,
  any other file is a link to it); *Link to the file* puts in a link to the file in Files
  instead, which opens the file as it is then, also after later changes (if the file is gone, the
  link says so). In the viewer a linked file has *Edit* when an editor takes it.
- A link to a file of My files works only for you, in Rave: the Markdown export keeps it as
  `files:<number>`. Attachments are exported with the note.

## Mail and shares in Notes

In a mail's **⋯** menu (on a phone, the menu at the top of the mail), **Save as note** makes a new
note in your **Inbox** note, and **Add to note…** adds the mail at the end of a note you pick, under
a heading with its subject. The note gets the mail's text with a short header: who it is from,
when it was sent (in your time zone) and **Open the email**, a link back to the mail that still
finds it after it has been moved (it goes by the mail's Message-ID). The pictures the mail carries
itself and its attached files become the note's attachments (counted in your Files quota);
pictures the mail loads from the web are left out (most are trackers), the tables newsletters
use for their layout are read as their content, and a Mermaid diagram in the mail stays code (it is
not drawn). A message then offers to *Open* the note.

The Inbox is a note at the top of the notebook, made the first time something is saved to it.
An inbox imported from Trilium (its `#inbox` label) is used instead. Rename or move it as you
like; it stays the Inbox (if it goes to the trash, the next save makes a new one).

Something shared to Rave from the phone (Android's share sheet or the installed web app) can be
kept in Notes too: beside *New mail* (and *Send in chat…*) there is **Save to Notes**, which puts
a note with the shared title, text and link in the Inbox, with the shared pictures and files
attached.

## Search

Notes are searched by title, text and tags: `title:word`, `tag:name` (or `#name`) and `-tag:name`
narrow it. Notes also appear in the global search.

## Export

A note with everything below it (or the whole notebook) downloads as a zip of Markdown files:
each note a `.md` file with its id, icon, tags, whether it is a template and its dates at the top, the notes below it in a folder of
the same name, attachments beside it, and links between notes rewritten as relative links.
The user export an administrator makes (Administration → Users) holds the same zip of the whole
notebook, `rave-data/notes/Notes.zip`, beside the database the notes are in.

## Importing from Trilium

In Trilium, *Export* a note *with all its descendants* as **HTML** (or Markdown) and import the
zip in **Settings → Notes → Import from Trilium**. The upload and then the import show their
progress; when it is done the list says what came in (notes, attachments, clones, day notes, and
notes that lost some formatting or are of a type not shown yet), with *Open* to go to it. Rave
brings:

- the tree, the order, clones (a second place), prefixes;
- text notes as Markdown with colours, highlights and merged table cells kept (but not the plain
  text and background colours of a code editor's theme, which Trilium keeps from pasted code;
  notes imported before Rave dropped them are cleaned once, each with its earlier text kept as a
  pinned *Colours* revision); a note whose
  formatting could not all be kept (font sizes, alignment) also keeps the original as a revision,
  and the import lists it;
- code notes with their language, verbatim; Mermaid diagrams (Mermaid notes, Mermaid code notes
  and Mermaid blocks in text notes) as ` ```mermaid ` blocks, exactly as written, and shown
  as diagrams;
- pictures and files;
- notes of types Rave does not show yet (canvas, mind map, relation map, note map, geo map, web
  view, render notes, collections, saved searches) as a note in the same place with a line saying
  what it was and its original content attached unchanged (a canvas as `<title>.excalidraw`, a
  mind map as `<title>.mindmap.json`), with its pictures; the type is kept so a later version can
  open it;
- links between the notes, pictures and attachments;
- labels without a value as tags; other labels and relations kept with the note; the day notes
  of Trilium's calendar as your journal; `#excludeFromLlm` as *hidden from agents*; `#template`
  as a [template](#templates); a note's icon (`#iconClass`) as an emoji when it is a common one.

Revisions are not in Trilium's export, so the history starts with the import.

An import unpacks at most 20 times the archive's size (at least 1 GB), and a file the export
names from more than one note is read once; a note longer than a note may be (2 MB) comes
without its text. What is left out is counted as *skipped* in the import's summary. An upload
that breaks off leaves no job behind.

## AI agents

With the `notes.read` and `notes.write` permissions on an agent token (see [MCP](mcp.md)), an AI
agent can list, search and read notes (with their icons), make new ones (also from a template),
change them and add to a day's note (today is the day in your calendar's time zone). Mark a
note *hidden from agents* and the agent never sees it, nor anything below it: a day note an agent
makes is not copied from a day template that is (or has notes) hidden from agents.

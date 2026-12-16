# Notes

> **In the making.** The server side of Notes is here; the web app's Notes (the tree, the editor,
> the journal beside your agenda) comes next. This page grows with it.

Notes is a notebook next to your mail, inspired by [Trilium](https://github.com/TriliumNext/Trilium):
a tree of notes at any depth, where every note can have notes below it and one note can sit in
several places at once. It is on unless the administrator turns it off (`NOTES_ENABLED`, see
[configuration](configuration.md)); the demo has no Notes.

## Notes and the tree

- A note has a title and a text in **Markdown** (headings, lists, `- [ ]` checklists, tables,
  code). A small set of HTML is kept where Markdown has no way to say it: text colour and
  background (`<span style="color:…">`), `<mark>`, `<sub>`, `<sup>`, `<u>`, and tables with merged
  cells. Any other HTML is saved as plain text, so nothing in a note can run.
- A **code note** holds source code in a language instead of Markdown.
- Notes are ordered by hand below their parent; move them anywhere, as long as a note does not
  end up below itself.

## One note in several places (clones)

Put a note in another place too and it is the *same* note there, not a copy: a change shows in
every place. Each place can have its own **prefix** shown before the title. *Remove from here*
takes the note out of one place; removing its last place puts it in the trash.

## Links and backlinks

Link to another note with `[text](note:<id>)` (what the editor writes) or `[[Title]]`. Every note
knows which notes link to it (its *backlinks*). Links inside code do not count.

## Tags

Notes use the same tags as mail and Files.

## Day notes (the journal)

Each day can have its own note, made on first use under *Journal → year → month* (for example
*Journal → 2026 → 12 - December → 16 - Wednesday*). Your agenda for the day will show beside it.

## Revisions

While you edit, what the note said before is kept as a revision every ten minutes, and always
before an agent changes it or a revision is restored. Old revisions thin out like Files versions:
everything from the last day, one a day for 30 days, then the newest 20; pin one to keep it.
If a note changed elsewhere since you opened it, your save is not lost: it is kept as a revision
and you are told.

## Trash

Deleting a note puts it in the trash with the notes below it, except those that also sit
somewhere else. *Restore* brings them back where they were (at the top when that place is gone).
After 30 days the trash is emptied.

## Attachments and pictures

Pictures and files in a note are kept in the same store as Files and count in your Files storage
quota. Pictures are shown in the note; other files are downloaded.

## Search

Notes are searched by title, text and tags: `title:word`, `tag:name` (or `#name`) and `-tag:name`
narrow it. Notes also appear in the global search.

## Export

A note with everything below it (or the whole notebook) downloads as a zip of Markdown files:
each note a `.md` file with its id, tags and dates at the top, the notes below it in a folder of
the same name, attachments beside it, and links between notes rewritten as relative links.

## Importing from Trilium

In Trilium, *Export* a note *with all its descendants* as **HTML** (or Markdown) and import the
zip into Notes. Rave brings:

- the tree, the order, clones (a second place), prefixes;
- text notes as Markdown with colours, highlights and merged table cells kept; a note whose
  formatting could not all be kept (font sizes, alignment) also keeps the original as a revision,
  and the import lists it;
- code notes with their language, verbatim; Mermaid diagrams (Mermaid notes, Mermaid code notes
  and Mermaid blocks in text notes) as ` ```mermaid ` blocks, exactly as written (shown as
  diagrams in a later version);
- pictures and files;
- notes of types Rave does not show yet (canvas, mind map, relation map, note map, geo map, web
  view, render notes, collections, saved searches) as a note in the same place with a line saying
  what it was and its original content attached unchanged (a canvas as `<title>.excalidraw`, a
  mind map as `<title>.mindmap.json`), with its pictures; the type is kept so a later version can
  open it;
- links between the notes, pictures and attachments;
- labels without a value as tags; other labels and relations kept with the note; the day notes
  of Trilium's calendar as your journal; `#excludeFromLlm` as *hidden from agents*.

Revisions are not in Trilium's export, so the history starts with the import.

## AI agents

With the `notes.read` and `notes.write` permissions on an agent token (see [MCP](mcp.md)), an AI
agent can list, search and read notes, make new ones, change them and add to a day's note. Mark a
note *hidden from agents* and the agent never sees it, nor anything below it.

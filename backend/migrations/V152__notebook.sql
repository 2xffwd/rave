-- Notes (the notebook, `crate::notebook`): a tree of notes at any depth with
-- Markdown bodies, where a note may sit in several places (clones), links
-- between notes, tags (the same as mail and Files), revisions, a trash,
-- attachments in the Files blob store and day notes (the journal).
-- Numbered V152 after V151 (Immich); renumber at merge if another branch
-- took it first.

-- One row per note, whatever the number of places it has.
CREATE TABLE notes (
    -- 12 random letters and digits (as links and exports name it).
    id           TEXT PRIMARY KEY,
    title        TEXT NOT NULL DEFAULT '',
    -- text: a Markdown body (with the small allowed HTML subset);
    -- code: the body is source code in `lang`.
    kind         TEXT NOT NULL DEFAULT 'text' CHECK (kind IN ('text', 'code')),
    lang         TEXT,
    body         TEXT NOT NULL DEFAULT '',
    created_at   INTEGER NOT NULL,
    modified_at  INTEGER NOT NULL,
    -- web, android, mcp:<token id>, import
    created_by   TEXT NOT NULL DEFAULT 'web',
    modified_by  TEXT NOT NULL DEFAULT 'web',
    -- Hidden from agents (MCP), and everything below it with it.
    hidden       INTEGER NOT NULL DEFAULT 0,
    -- Protected (encrypted in the browser): later. Such a note is never
    -- indexed nor shown to agents.
    protected    INTEGER NOT NULL DEFAULT 0,
    -- In the trash since; `trashed_by` the note the user put in the trash
    -- (itself, or the one above it that took it along).
    trashed_at   INTEGER,
    trashed_by   TEXT,
    -- Changes with every save of title or body (If-Match).
    etag         TEXT NOT NULL,
    -- web, mcp, import:trilium:<their note id>
    source       TEXT NOT NULL DEFAULT 'web',
    -- What the note was made as: text, code, or an imported Trilium type
    -- (mermaid, image, file, canvas, mindMap, relationMap, book, ...) that
    -- a later version may show; its original content is an attachment.
    source_type  TEXT NOT NULL DEFAULT 'text'
);

CREATE INDEX notes_trashed ON notes (trashed_by) WHERE trashed_by IS NOT NULL;

-- The places of notes: a note with two rows here is in two places (a clone).
-- parent_id NULL: at the top of the notebook.
CREATE TABLE note_tree (
    id         INTEGER PRIMARY KEY AUTOINCREMENT,
    note_id    TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    parent_id  TEXT REFERENCES notes(id) ON DELETE CASCADE,
    position   INTEGER NOT NULL DEFAULT 0,
    -- Shown before the title in this place only.
    prefix     TEXT,
    expanded   INTEGER NOT NULL DEFAULT 0
);

CREATE UNIQUE INDEX note_tree_place ON note_tree (COALESCE(parent_id, ''), note_id);
CREATE INDEX note_tree_parent ON note_tree (parent_id, position);
CREATE INDEX note_tree_note ON note_tree (note_id);

-- Links from a note's body to other notes (`[..](note:<id>)`, `[[<id>]]`,
-- `[[Title]]`), written again on every save: the backlinks. No reference on
-- to_note: a link may point at a note that is gone.
CREATE TABLE note_links (
    from_note TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    to_note   TEXT NOT NULL,
    PRIMARY KEY (from_note, to_note)
);

CREATE INDEX note_links_to ON note_links (to_note);

-- Tags on notes: the same tags as mail and Files.
CREATE TABLE note_tags (
    note_id TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    tag_id  TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (note_id, tag_id)
);

CREATE INDEX note_tags_tag ON note_tags (tag_id);

-- Labels and relations (Trilium's attributes) kept from an import; the app
-- shows them, editing them comes later.
CREATE TABLE note_attributes (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    note_id   TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    kind      TEXT NOT NULL CHECK (kind IN ('label', 'relation')),
    name      TEXT NOT NULL,
    value     TEXT NOT NULL DEFAULT '',
    position  INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX note_attributes_note ON note_attributes (note_id);

-- Earlier titles and bodies. Pruned as Files versions (a day of everything,
-- one a day for 30 days, then the newest 20), pinned ones stay.
CREATE TABLE note_revisions (
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    note_id     TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    title       TEXT NOT NULL,
    body        TEXT NOT NULL,
    -- markdown, or html: an imported note's original (kept to look at).
    format      TEXT NOT NULL DEFAULT 'markdown',
    created_at  INTEGER NOT NULL,
    created_by  TEXT NOT NULL,
    -- interval, restore, agent, conflict, import
    reason      TEXT NOT NULL DEFAULT 'interval',
    pinned      INTEGER NOT NULL DEFAULT 0
);

CREATE INDEX note_revisions_note ON note_revisions (note_id, created_at);

-- Pictures and files of a note: their bytes are blobs of the Files store
-- (`file_blobs`, so the quota counts them), referenced from the body as
-- `attachment:<id>`.
CREATE TABLE note_attachments (
    id          TEXT PRIMARY KEY,
    note_id     TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE,
    name        TEXT NOT NULL,
    mime        TEXT NOT NULL DEFAULT 'application/octet-stream',
    size        INTEGER NOT NULL,
    sha256      TEXT NOT NULL REFERENCES file_blobs(sha256),
    created_at  INTEGER NOT NULL,
    created_by  TEXT NOT NULL DEFAULT 'web'
);

CREATE INDEX note_attachments_note ON note_attachments (note_id);
CREATE INDEX note_attachments_sha ON note_attachments (sha256);

-- The journal: '2026' (year), '2026-12' (month) and '2026-12-16' (day) to
-- their notes under the journal's top note (`notebook_meta.journal_root`).
CREATE TABLE notebook_dates (
    key      TEXT PRIMARY KEY,
    note_id  TEXT NOT NULL REFERENCES notes(id) ON DELETE CASCADE
);

CREATE INDEX notebook_dates_note ON notebook_dates (note_id);

CREATE TABLE notebook_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
);

-- Imports (a Trilium export zip), run in the background.
CREATE TABLE notebook_imports (
    id            INTEGER PRIMARY KEY AUTOINCREMENT,
    kind          TEXT NOT NULL DEFAULT 'trilium',
    -- running | done | error
    state         TEXT NOT NULL,
    archive_name  TEXT NOT NULL,
    archive_size  INTEGER NOT NULL DEFAULT 0,
    -- The note it goes under (NULL: the top).
    parent_id     TEXT,
    -- The note made for the import (its top).
    root_id       TEXT,
    total         INTEGER NOT NULL DEFAULT 0,
    done          INTEGER NOT NULL DEFAULT 0,
    -- What it brought: JSON {notes, clones, attachments, tags, attributes, lossy, skipped, broken_links, ...}.
    summary       TEXT NOT NULL DEFAULT '{}',
    error         TEXT,
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL,
    finished_at   INTEGER
);

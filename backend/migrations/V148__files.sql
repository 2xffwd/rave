-- Files (issue #79): the user's own files and folders, their versions and
-- the content-addressed blobs under DATA_DIR/<user>/files/blobs.
-- Numbered V148 after V144 (#37), V145 (#89), V146 (#97) and V147 (#97, import_left_out).

-- Folders and files of "My files". parent_id NULL: at the top.
CREATE TABLE files (
    id                 INTEGER PRIMARY KEY AUTOINCREMENT,
    parent_id          INTEGER REFERENCES files(id) ON DELETE CASCADE,
    -- As shown (Unicode NFC).
    name               TEXT NOT NULL,
    -- Lower case of name: names are unique per folder whatever their case.
    name_key           TEXT NOT NULL,
    kind               TEXT NOT NULL CHECK (kind IN ('file', 'folder')),
    -- The current version's (0 for folders).
    size               INTEGER NOT NULL DEFAULT 0,
    mime               TEXT NOT NULL DEFAULT '',
    current_version_id INTEGER,
    created_at         INTEGER NOT NULL,
    modified_at        INTEGER NOT NULL,
    -- In the trash since (also set on everything inside a trashed folder).
    trashed_at         INTEGER,
    -- The item the user put in the trash (itself for that one, the folder
    -- for what was inside it): restoring it brings back the same set.
    trashed_by         INTEGER,
    -- upload, editor, import, attachment:<folder>/<uid>/<part>, gdrive:<id>.
    source             TEXT NOT NULL DEFAULT 'upload',
    -- Changes with every new current version (If-Match on saves).
    etag               TEXT NOT NULL DEFAULT ''
);

CREATE UNIQUE INDEX files_unique_name ON files (COALESCE(parent_id, 0), name_key) WHERE trashed_at IS NULL;
CREATE INDEX files_parent ON files (parent_id);
CREATE INDEX files_trashed ON files (trashed_by) WHERE trashed_by IS NOT NULL;

-- One row per stored content (sha256), shared by every version with the
-- same bytes. The quota counts these, so versions count and duplicates don't.
CREATE TABLE file_blobs (
    sha256     TEXT PRIMARY KEY,
    size       INTEGER NOT NULL,
    -- Versions that use it; the blob file goes when it reaches 0.
    refcount   INTEGER NOT NULL DEFAULT 0,
    created_at INTEGER NOT NULL
);

CREATE TABLE file_versions (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    file_id         INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    sha256          TEXT NOT NULL REFERENCES file_blobs(sha256),
    size            INTEGER NOT NULL,
    created_at      INTEGER NOT NULL,
    -- web, android, mcp:<token>, webdav, import
    created_by      TEXT NOT NULL,
    note            TEXT,
    -- Kept by the version pruning whatever its age.
    pinned          INTEGER NOT NULL DEFAULT 0,
    -- A save based on an older version than the current one: kept here,
    -- never made current by itself.
    conflict        INTEGER NOT NULL DEFAULT 0,
    -- The version the save was based on (If-Match), when known.
    base_version_id INTEGER
);

CREATE INDEX file_versions_file ON file_versions (file_id, created_at);
CREATE INDEX file_versions_sha ON file_versions (sha256);

-- Tags on files: the same tags as mail (one list per user).
CREATE TABLE file_tags (
    file_id INTEGER NOT NULL REFERENCES files(id) ON DELETE CASCADE,
    tag_id  TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
    PRIMARY KEY (file_id, tag_id)
);

CREATE INDEX file_tags_tag ON file_tags (tag_id);

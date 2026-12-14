-- Files (issue #79): importing a Google Drive (Drive API, with the Google
-- account's OAuth grant) or a Google Takeout archive into Files. Numbered
-- V149 after V148 (Files).

-- One import: a Google account's Drive (one job per account address, run
-- again to bring what is new or changed) or one uploaded Takeout archive.
CREATE TABLE files_import_jobs (
    id                INTEGER PRIMARY KEY AUTOINCREMENT,
    kind              TEXT NOT NULL CHECK (kind IN ('drive', 'takeout')),
    -- drive: 'gdrive:<address, lower case>'; takeout: 'takeout'.
    source            TEXT NOT NULL,
    -- drive: google_accounts.id when started (no reference: the summary stays
    -- when the account is disconnected) and its address.
    google_account_id INTEGER,
    account_email     TEXT,
    -- takeout: the uploaded file's name and size (the archive itself is
    -- DATA_DIR/<user>/files/import/<id>.zip until the import ends).
    archive_name      TEXT,
    archive_size      INTEGER,
    -- drive: also bring "Shared with me" (into a folder of its own).
    shared            INTEGER NOT NULL DEFAULT 0,
    -- running | stopped | done | error
    state             TEXT NOT NULL,
    -- list (reading what there is) | files (bringing it)
    phase             TEXT NOT NULL DEFAULT 'list',
    -- drive: where the listing stands (Drive's nextPageToken).
    page_token        TEXT,
    -- drive: Drive's id of My Drive (its top folder).
    drive_root        TEXT,
    -- Each run (a first one, or a run again) counts up; items listed in it
    -- carry the number.
    run               INTEGER NOT NULL DEFAULT 0,
    -- The Files folder "Google Drive (imported YYYY-MM-DD)" and, for
    -- "Shared with me", the folder of that name in it.
    root_id           INTEGER,
    shared_root_id    INTEGER,
    -- Their names (in the user's language, from the browser that started it).
    root_name         TEXT,
    shared_name       TEXT,
    created_at        INTEGER NOT NULL,
    started_at        INTEGER,
    finished_at       INTEGER,
    updated_at        INTEGER NOT NULL,
    wait_until        INTEGER,
    wait_reason       TEXT,
    last_error        TEXT,
    last_error_code   TEXT,
    -- Items found outside My Drive and left out (Shared with me not chosen).
    shared_left_out   INTEGER NOT NULL DEFAULT 0
);

CREATE UNIQUE INDEX files_import_jobs_drive ON files_import_jobs (source) WHERE kind = 'drive';

-- The ledger: every folder and file of the source, once, and what became of
-- it. A run again lists the source again: what is new or changed since it
-- was imported is pending again, the rest stays as it is.
CREATE TABLE files_import_items (
    job_id            INTEGER NOT NULL REFERENCES files_import_jobs(id) ON DELETE CASCADE,
    -- drive: Drive's file id; takeout: the entry's name in the archive.
    item_id           TEXT NOT NULL,
    kind              TEXT NOT NULL CHECK (kind IN ('file', 'folder')),
    name              TEXT NOT NULL,
    -- drive: the first parent's id; takeout: the folder path.
    parent_item       TEXT,
    mime              TEXT NOT NULL DEFAULT '',
    size              INTEGER,
    -- drive: md5Checksum (not for Google Docs); takeout: '<size>:<crc32>'.
    md5               TEXT,
    -- drive: modifiedTime as Google gives it.
    modified          TEXT,
    -- Unix seconds of modified (kept on the file in Files).
    modified_at       INTEGER,
    -- drive: outside My Drive (Shared with me).
    shared            INTEGER NOT NULL DEFAULT 0,
    seen_run          INTEGER NOT NULL DEFAULT 0,
    -- pending | done | skipped | failed | left_out
    state             TEXT NOT NULL DEFAULT 'pending',
    -- skipped: a code (too_large, export_too_large, shortcut, form, site,
    -- map, unsupported, local_changes, removed_here, already_imported,
    -- cannot_download, gone, unsafe_path, encrypted, link); failed: why.
    reason            TEXT,
    tries             INTEGER NOT NULL DEFAULT 0,
    -- The file or folder in Files, and the version the import wrote.
    local_id          INTEGER,
    local_version_id  INTEGER,
    -- What was imported (to tell a change at the source).
    imported_modified TEXT,
    imported_md5      TEXT,
    bytes             INTEGER NOT NULL DEFAULT 0,
    updated_at        INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (job_id, item_id)
);

CREATE INDEX files_import_items_state ON files_import_items (job_id, state, kind);
CREATE INDEX files_import_items_md5 ON files_import_items (item_id, md5) WHERE state = 'done';

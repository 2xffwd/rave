-- Source folders a folders import (#97) had to leave out, so a finished
-- import still says it is not complete: a folder here that could not be
-- made or opened (reason 'here'), or a source folder the other server
-- refused to open for good (reason 'source', its answer in detail).
-- A row goes when the folder is imported after all, is no longer chosen,
-- or the import starts over.
CREATE TABLE IF NOT EXISTS import_left_out (
    account_id INTEGER NOT NULL REFERENCES fetch_accounts(id) ON DELETE CASCADE,
    folder     TEXT    NOT NULL,
    display    TEXT    NOT NULL,
    reason     TEXT    NOT NULL,
    detail     TEXT,
    at         INTEGER NOT NULL,
    PRIMARY KEY (account_id, folder)
);

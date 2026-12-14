-- Other accounts: "Import the whole account" from any IMAP server, folder by
-- folder (#97; fetch/import_imap.rs). Gmail's import (V072) is unchanged.
--
-- kind: NULL for Gmail's import (All Mail, as before); 'folders' for the
-- import of the chosen folders of any IMAP server (Gmail accounts keep using
-- All Mail even then). prefix: the folder here that the source's own folders
-- (those without a special use) go under; NULL or '' puts them at the top.
ALTER TABLE import_jobs ADD COLUMN kind TEXT;
ALTER TABLE import_jobs ADD COLUMN prefix TEXT;

-- The source folders the user chose (chosen = 1) or left out (0) when the
-- import was started; a folder not listed here follows the default (every
-- folder but Trash and Junk). Names as the source lists them (modified UTF-7).
CREATE TABLE IF NOT EXISTS import_sources (
    account_id INTEGER NOT NULL REFERENCES fetch_accounts(id) ON DELETE CASCADE,
    folder     TEXT    NOT NULL,
    chosen     INTEGER NOT NULL,
    PRIMARY KEY (account_id, folder)
);

-- Ledger rows of the folder import are keyed 'imp:<uidvalidity>:<uid>:<folder>'
-- (per source folder), or 'imp:oid:<EMAILID>' where the server offers
-- OBJECTID (RFC 8474; once per account). fingerprint: a hash of the
-- message's Message-ID (or Date, From and Subject without one), size and
-- Date, so a folder renumbered at the source (a new UIDVALIDITY) finds what
-- it imported before.
ALTER TABLE fetch_ledger ADD COLUMN fingerprint TEXT;
CREATE INDEX IF NOT EXISTS idx_fetch_ledger_fingerprint ON fetch_ledger(account_id, remote_folder, fingerprint) WHERE fingerprint IS NOT NULL;
-- Which UIDs of a source folder an import has settled (both imports).
CREATE INDEX IF NOT EXISTS idx_fetch_ledger_remote ON fetch_ledger(account_id, remote_folder, uid_validity, remote_uid);

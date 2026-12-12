-- Other accounts: the folder at the source the user picked as its trash
-- (fetch/cleanup.rs `trash_for`), for a server that marks no folder
-- `\Trash`. Mirrored deletions, cleanup by age and removing imported mail
-- at the source move mail there (never expunged); it is checked to still
-- exist at each run. A folder the server marks `\Trash` always wins.
-- Cleared when the account is pointed at another server or login.
-- NULL: none picked.
ALTER TABLE fetch_accounts ADD COLUMN trash_folder TEXT;

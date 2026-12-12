-- Sender trust (issue #48): the mail servers whose Authentication-Results
-- headers the user chose to believe ("Trust this server" on a message).
-- account_id 0: mail that arrives in this mailbox directly; otherwise the
-- connected account (fetch_accounts.id) whose source server wrote them.
-- The results themselves are not stored: they are read from the cached
-- headers each time a message is opened (cheap), so they follow the trust
-- settings and the contacts as they change.
CREATE TABLE IF NOT EXISTS trusted_auth_servers (
    account_id  INTEGER NOT NULL,
    authserv_id TEXT    NOT NULL,
    created_at  INTEGER NOT NULL,
    PRIMARY KEY (account_id, authserv_id)
) WITHOUT ROWID;

CREATE TRIGGER IF NOT EXISTS trusted_auth_servers_account_gone
AFTER DELETE ON fetch_accounts
BEGIN
    DELETE FROM trusted_auth_servers WHERE account_id = OLD.id;
END;

-- Sender trust (issue #48, review of 0.15): fetched mail carries a token
-- next to `X-Rave-Fetched-From`, a random value made for that delivery and
-- kept here with the ledger row. The sender check believes the source
-- server's Authentication-Results only when the token in the message equals
-- the one of the ledger row for that account and Message-ID, so a sender
-- cannot make direct mail look fetched by writing the line themselves.
-- NULL for rows from before: such mail shows as "not checked".
ALTER TABLE fetch_ledger ADD COLUMN trust_token TEXT;

-- A counter the sender check's cache of known domains (contacts, addresses
-- written to) follows: bumped whenever those change. `db` tells databases
-- apart in the cache (a random id made once).
CREATE TABLE IF NOT EXISTS sender_trust_version (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    db TEXT NOT NULL,
    n  INTEGER NOT NULL
);
INSERT OR IGNORE INTO sender_trust_version (id, db, n) VALUES (1, lower(hex(randomblob(8))), 0);

CREATE TRIGGER IF NOT EXISTS sender_trust_contacts_ins AFTER INSERT ON contacts
BEGIN
    UPDATE sender_trust_version SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS sender_trust_contacts_del AFTER DELETE ON contacts
BEGIN
    UPDATE sender_trust_version SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS sender_trust_contacts_upd AFTER UPDATE OF email, emails ON contacts
WHEN OLD.email IS NOT NEW.email OR OLD.emails IS NOT NEW.emails
BEGIN
    UPDATE sender_trust_version SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS sender_trust_known_ins AFTER INSERT ON known_addresses
WHEN NEW.last_sent > 0
BEGIN
    UPDATE sender_trust_version SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS sender_trust_known_del AFTER DELETE ON known_addresses
WHEN OLD.last_sent > 0
BEGIN
    UPDATE sender_trust_version SET n = n + 1 WHERE id = 1;
END;
CREATE TRIGGER IF NOT EXISTS sender_trust_known_upd AFTER UPDATE OF email, last_sent ON known_addresses
WHEN (OLD.last_sent > 0) IS NOT (NEW.last_sent > 0) OR (NEW.last_sent > 0 AND OLD.email IS NOT NEW.email)
BEGIN
    UPDATE sender_trust_version SET n = n + 1 WHERE id = 1;
END;

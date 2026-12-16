-- Files sharing (#118): public links and read-only shares with other users of
-- this server (crate::files::sharing). In the server database because a link
-- is opened without a session and a share reaches from one user's Files into
-- another's. The item itself stays in the owner's database (file_id there).

-- Public links: anyone with the URL (/s/<token>) may view and download.
CREATE TABLE file_links (
    -- Random, for the API (never the token).
    id             TEXT PRIMARY KEY,
    -- Hex SHA-256 of the token: what a visit is looked up by.
    token_sha256   TEXT NOT NULL UNIQUE,
    -- The token itself (43 base64url characters), so the owner can copy the
    -- link again. Whoever reads this file can read the files themselves.
    token          TEXT NOT NULL,
    owner_hash     TEXT NOT NULL,
    owner_login    TEXT NOT NULL,
    file_id        INTEGER NOT NULL,
    created_at     INTEGER NOT NULL,
    -- NULL: no expiry.
    expires_at     INTEGER,
    -- Argon2id (PHC string); NULL: no password.
    password_hash  TEXT,
    -- NULL: no limit.
    max_downloads  INTEGER,
    downloads      INTEGER NOT NULL DEFAULT 0,
    last_access_at INTEGER,
    -- Wrong passwords in a row; at 10 the link is locked until locked_until.
    failed_unlocks INTEGER NOT NULL DEFAULT 0,
    locked_until   INTEGER,
    revoked_at     INTEGER
);

CREATE INDEX file_links_owner ON file_links (owner_hash, file_id);

-- Read-only shares with another user of this server ("Shared with me").
CREATE TABLE file_shares (
    id              TEXT PRIMARY KEY,
    owner_hash      TEXT NOT NULL,
    owner_login     TEXT NOT NULL,
    file_id         INTEGER NOT NULL,
    recipient_hash  TEXT NOT NULL,
    recipient_login TEXT NOT NULL,
    created_at      INTEGER NOT NULL,
    last_access_at  INTEGER,
    UNIQUE (owner_hash, file_id, recipient_hash)
);

CREATE INDEX file_shares_recipient ON file_shares (recipient_hash);

-- What happened to links and shares, for their owner (no IP addresses).
CREATE TABLE file_share_log (
    id         INTEGER PRIMARY KEY,
    at         INTEGER NOT NULL,
    owner_hash TEXT NOT NULL,
    link_id    TEXT,
    share_id   TEXT,
    event      TEXT NOT NULL,
    detail     TEXT
);

CREATE INDEX file_share_log_owner ON file_share_log (owner_hash, at);

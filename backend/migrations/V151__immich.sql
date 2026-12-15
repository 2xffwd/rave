-- Immich (issue #99): the user's Immich server, browsed from Files. One per
-- user. The address and the API key are sealed (`crate::immich`, key file
-- immich.key); the rest is what the key may do and what the server is, as
-- read when the key was last checked. Numbered V151 after V150 (internal stats).
CREATE TABLE immich_account (
    id            INTEGER PRIMARY KEY CHECK (id = 1),
    url_sealed    BLOB NOT NULL,
    key_sealed    BLOB NOT NULL,
    -- scheme://host[:port] of the address, to show (its path may be private).
    host          TEXT NOT NULL,
    -- The key's name in Immich and its permissions (space-separated).
    key_name      TEXT NOT NULL DEFAULT '',
    permissions   TEXT NOT NULL DEFAULT '',
    -- The server's version (3.4.2) and whether it has smart search.
    version       TEXT NOT NULL DEFAULT '',
    smart_search  INTEGER NOT NULL DEFAULT 0,
    connected_at  INTEGER NOT NULL,
    checked_at    INTEGER NOT NULL
);

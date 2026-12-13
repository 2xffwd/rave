-- OAuth 2.1 for the MCP endpoint (crate::mcp::oauth): clients that registered
-- themselves (RFC 7591), authorization codes, and access and refresh tokens.
-- Numbered V139 to stay clear of the user database's migrations made in
-- parallel; refinery allows gaps.
--
-- A user's approval of a client is a row of app_tokens (a "connection"): it
-- carries the user, the name and the scopes, shows in Settings → AI agents
-- next to the agent tokens, and is revoked, edited, expired and audited as
-- they are. Its secret_sha256 is empty, so it never works as a rave_ token.
ALTER TABLE app_tokens ADD COLUMN oauth_client_id TEXT;

CREATE TABLE oauth_clients (
    client_id      TEXT PRIMARY KEY,
    client_name    TEXT NOT NULL,
    -- JSON array of the registered redirect URIs.
    redirect_uris  TEXT NOT NULL,
    -- none | client_secret_post | client_secret_basic
    auth_method    TEXT NOT NULL,
    -- Hex SHA-256 of the client secret (confidential clients only).
    secret_sha256  TEXT,
    created_at     INTEGER NOT NULL,
    -- Last authorization or token request: unused registrations are pruned.
    last_used_at   INTEGER
);

-- Authorization codes: single use, kept a while after use so a replay can be
-- told from a wrong code (and the grant made with it revoked).
CREATE TABLE oauth_codes (
    code_sha256    TEXT PRIMARY KEY,
    client_id      TEXT NOT NULL,
    user_hash      TEXT NOT NULL,
    login          TEXT NOT NULL,
    scope          TEXT NOT NULL,
    -- The redirect_uri of the authorization request; NULL when it named none
    -- (the client has one), and then the token request must not either.
    redirect_uri   TEXT,
    code_challenge TEXT NOT NULL,
    resource       TEXT NOT NULL,
    created_at     INTEGER NOT NULL,
    expires_at     INTEGER NOT NULL,
    used_at        INTEGER,
    -- The connection made with the code (to revoke on a replay).
    grant_id       TEXT
);

-- Access and refresh tokens: only hashes. Gone with their connection.
CREATE TABLE oauth_tokens (
    token_sha256   TEXT PRIMARY KEY,
    -- access | refresh
    kind           TEXT NOT NULL,
    grant_id       TEXT NOT NULL REFERENCES app_tokens(id) ON DELETE CASCADE,
    client_id      TEXT NOT NULL,
    -- The MCP URL the token is for (RFC 8707).
    resource       TEXT NOT NULL,
    created_at     INTEGER NOT NULL,
    expires_at     INTEGER NOT NULL,
    -- A refresh token that was exchanged: presenting it again revokes the connection.
    used_at        INTEGER
);

CREATE INDEX oauth_tokens_grant ON oauth_tokens (grant_id);
CREATE INDEX app_tokens_oauth_client ON app_tokens (oauth_client_id);

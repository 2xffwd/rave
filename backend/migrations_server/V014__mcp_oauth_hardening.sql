-- OAuth for the MCP endpoint, after review (crate::mcp::oauth, crate::db::oauth).
--
-- The address a client registered from (its IPv4 address, or the /64 of an
-- IPv6 one): one address may keep only a few registrations that were never
-- used. NULL for registrations made before this migration.
ALTER TABLE oauth_clients ADD COLUMN registered_from TEXT;
CREATE INDEX oauth_clients_registered_from ON oauth_clients (registered_from);

-- A used refresh token: the hash of the refresh token issued in its place.
-- The one just before the live token, presented again within a minute while
-- its successor is unused (two workers of a client refreshing at once, or a
-- lost answer), is refused without revoking the connection.
ALTER TABLE oauth_tokens ADD COLUMN replaced_by TEXT;

-- An access token issued for fewer scopes than its connection has (a
-- refresh that asked for fewer, RFC 6749 §6): those. NULL: the connection's.
-- It never gets more than the connection has at the time it is used.
ALTER TABLE oauth_tokens ADD COLUMN scope TEXT;

-- The user's pending codes go when their agent tokens are revoked.
CREATE INDEX oauth_codes_user ON oauth_codes (user_hash);

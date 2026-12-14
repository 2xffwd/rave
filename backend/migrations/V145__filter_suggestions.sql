-- Filter suggestions (#89): how the user files mail by hand, to offer a
-- filter when a sender's mail keeps going to the same folder or tag.
-- Only the user's own moves and tags count (the web app or the API with the
-- user's session), never filters, bulk jobs, AI agents (MCP) or sync.
--
-- One row per sender and place: `times` holds when it happened (Unix
-- seconds, comma-separated, oldest first), at most 50 and none older than
-- 90 days; a row whose times have all gone is deleted. The domain is kept
-- beside the address so the senders of a domain are found together.
CREATE TABLE filter_learning (
    sender TEXT NOT NULL,
    domain TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('folder', 'tag')),
    target TEXT NOT NULL,
    times TEXT NOT NULL DEFAULT '',
    last_at INTEGER NOT NULL,
    PRIMARY KEY (sender, kind, target)
);
CREATE INDEX filter_learning_domain ON filter_learning (domain, kind);

-- Senders (an address) and domains the user does not want suggestions for:
-- `until` NULL is for good ("Not for this sender", listed in Settings →
-- Filters with undo); a time is a pause after a suggestion was shown, so it
-- is not offered again on every move.
CREATE TABLE filter_suggestion_muted (
    key TEXT PRIMARY KEY,
    at INTEGER NOT NULL,
    until INTEGER
);

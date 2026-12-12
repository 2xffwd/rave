-- What changed on shared boards since the user last looked (#65, #66;
-- crate::tasks::seen, docs/tasks.md "Changes since you last looked").
-- Kept on the server, so every device of the user's shows the same.

-- When the user last marked a whole board as seen (ms); first: when Rave
-- began keeping track for it. Comments older than this that the sync brings
-- late are not news.
CREATE TABLE board_seen (
    list_id INTEGER PRIMARY KEY REFERENCES task_lists(id) ON DELETE CASCADE,
    seen_at INTEGER NOT NULL
);
INSERT INTO board_seen (list_id, seen_at) SELECT list_id, CAST(strftime('%s', 'now') AS INTEGER) * 1000 FROM board_rooms;

-- Changes someone else (another member, or an MCP agent with the user's own
-- account) made to a card that the user has not seen yet: one row per card
-- and kind (created | assigned | moved | edited) and one per comment.
-- Opening the card takes its rows away, "Mark all as seen" the board's.
CREATE TABLE board_changes (
    list_id INTEGER NOT NULL REFERENCES task_lists(id) ON DELETE CASCADE,
    card_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('created', 'assigned', 'moved', 'edited', 'comment')),
    -- The comment's event id; '' for the other kinds.
    ref TEXT NOT NULL DEFAULT '',
    -- moved: the column the card was in before its first move since then.
    from_column TEXT,
    -- Who made the latest such change (Matrix ID), and whether an agent did.
    by TEXT NOT NULL DEFAULT '',
    agent INTEGER NOT NULL DEFAULT 0,
    -- origin_server_ts of the latest such change (ms).
    ts INTEGER NOT NULL,
    PRIMARY KEY (list_id, card_id, kind, ref)
);

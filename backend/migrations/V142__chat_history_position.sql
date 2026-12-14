-- Keep the homeserver's opaque room position and the events verified after it.
ALTER TABLE chat_history ADD COLUMN cursor TEXT;
ALTER TABLE chat_history ADD COLUMN page_from TEXT;
ALTER TABLE chat_history ADD COLUMN page_end TEXT;
ALTER TABLE chat_history ADD COLUMN active INTEGER NOT NULL DEFAULT 1;
UPDATE chat_history SET active=0, name='', receiver='' WHERE cutoff>0;

CREATE TABLE chat_history_events (
    position INTEGER PRIMARY KEY,
    identity TEXT NOT NULL,
    room TEXT NOT NULL,
    event TEXT NOT NULL,
    preview_ts INTEGER,
    observed_at INTEGER NOT NULL,
    indexable INTEGER NOT NULL DEFAULT 1,
    indexed INTEGER NOT NULL DEFAULT 0,
    UNIQUE(identity, room, event)
);

CREATE INDEX chat_history_events_pending ON chat_history_events(identity, position) WHERE indexable>0 AND indexed=0;

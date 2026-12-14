-- A global sync token is not a reliable room pagination stop on every server.
ALTER TABLE chat_history ADD COLUMN anchor TEXT;
ALTER TABLE chat_history ADD COLUMN page_anchor TEXT;
ALTER TABLE chat_history_events ADD COLUMN verified INTEGER NOT NULL DEFAULT 1;

-- Rows from the previous implementation may include events before removal.
DELETE FROM chat_history_events;
UPDATE chat_history SET active=0, name='', receiver='', page_from=NULL, page_end=NULL WHERE cutoff>0;

CREATE INDEX chat_history_events_preview ON chat_history_events(identity, room, preview_ts DESC, position DESC)
    WHERE verified=1 AND preview_ts IS NOT NULL;

DROP INDEX chat_history_events_pending;
CREATE INDEX chat_history_events_pending ON chat_history_events(identity, position)
    WHERE verified=1 AND indexable>0 AND indexed=0;
CREATE INDEX chat_history_events_provisional ON chat_history_events(identity, room) WHERE verified=0;

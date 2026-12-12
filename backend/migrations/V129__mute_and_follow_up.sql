-- Muted conversations (Mute in a message's or the list's menu): new replies
-- skip the inbox (archived, marked read) and notify no one. `thread_id` is
-- the conversation's key as `messages.thread_id` has it (the first id in
-- References, see db::messages::compute_thread_id). See crate::mute.
CREATE TABLE IF NOT EXISTS muted_threads (
    thread_id  TEXT    NOT NULL PRIMARY KEY,
    subject    TEXT    NOT NULL DEFAULT '',
    -- Unix seconds (UTC).
    created_at INTEGER NOT NULL
) WITHOUT ROWID;

-- Follow-up reminders ("Remind me if no reply in N days"): when nobody has
-- replied in the conversation by `remind_at`, the sent message comes back to
-- the top of the inbox with a note and a notification. See crate::follow_up.
CREATE TABLE IF NOT EXISTS follow_ups (
    id          TEXT    NOT NULL PRIMARY KEY,
    -- The sent message's Message-ID; NULL while it waits in the Outbox.
    message_id  TEXT,
    -- The Outbox entry it waits for (set from Compose), until it is sent.
    outbox_id   TEXT,
    -- The conversation's key (messages.thread_id); NULL while queued.
    thread_id   TEXT,
    subject     TEXT    NOT NULL DEFAULT '',
    days        INTEGER NOT NULL,
    -- Unix seconds (UTC): when the message was sent, when to remind, and
    -- when it was brought back to the inbox (NULL until then).
    sent_at     INTEGER,
    remind_at   INTEGER,
    returned_at INTEGER,
    created_at  INTEGER NOT NULL
);

CREATE UNIQUE INDEX IF NOT EXISTS idx_follow_ups_message ON follow_ups(message_id) WHERE message_id IS NOT NULL;
CREATE INDEX IF NOT EXISTS idx_follow_ups_remind ON follow_ups(remind_at) WHERE returned_at IS NULL;

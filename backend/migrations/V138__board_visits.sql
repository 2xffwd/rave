-- When the user last had each shared board open (crate::tasks::seen::visit,
-- docs/tasks.md "Activity"): the board's activity log puts a "since your
-- last visit" divider there. Kept on the server, so every device of the
-- user's shows the same. Not *Mark all as seen* (board_seen.seen_at).
CREATE TABLE board_visits (
    list_id INTEGER PRIMARY KEY REFERENCES task_lists(id) ON DELETE CASCADE,
    -- ms
    visited_at INTEGER NOT NULL
);

-- What Rave knows of the comments on a shared board's cards, so task lists
-- show a card's comment count and last comment time without asking the
-- homeserver (crate::tasks::comments, docs/tasks.md "Comments"). Only the
-- event, its card and its time; the text stays in the room. Filled as
-- comments arrive (the board worker) and replaced per card whenever its
-- comments are read; a redaction takes its comment out.
CREATE TABLE board_comment_index (
    list_id INTEGER NOT NULL REFERENCES task_lists(id) ON DELETE CASCADE,
    event_id TEXT NOT NULL,
    card_id TEXT NOT NULL,
    -- origin_server_ts (ms)
    ts INTEGER NOT NULL,
    PRIMARY KEY (list_id, event_id)
);
CREATE INDEX idx_board_comment_index_card ON board_comment_index(list_id, card_id);

-- Comments on tasks and cards (crate::tasks::comments, docs/tasks.md
-- "Comments").
--
-- A card on a shared board keeps its comments in the board's Matrix room, as
-- a thread (end-to-end encrypted); Rave keeps only where those threads are.
-- A task of any other list keeps its comments here, in Rave only.

-- Comments on tasks of lists that are not shared.
CREATE TABLE task_comments (
    -- Random (a UUID).
    id TEXT PRIMARY KEY,
    task_id TEXT NOT NULL REFERENCES tasks(id) ON DELETE CASCADE,
    -- Markdown, as typed.
    body TEXT NOT NULL,
    -- 'agent' when an MCP agent wrote it for the user, else NULL.
    via TEXT,
    -- ms
    created_at INTEGER NOT NULL
);
CREATE INDEX idx_task_comments_task ON task_comments(task_id, created_at);

-- The thread roots of a shared board's cards: the root notice's event id and
-- the card it names. Filled from the card's `thread` key and from root
-- notices seen in the room (two members starting a card's thread at the same
-- time make two roots; both stay the card's).
CREATE TABLE board_threads (
    list_id INTEGER NOT NULL REFERENCES task_lists(id) ON DELETE CASCADE,
    root_event TEXT NOT NULL,
    card_id TEXT NOT NULL,
    PRIMARY KEY (list_id, root_event)
);
CREATE INDEX idx_board_threads_card ON board_threads(list_id, card_id);

-- Per shared board: whether its notifications (assigned to you, comments on
-- your cards, mentions) reach the user. No row: on.
CREATE TABLE board_notify (
    list_id INTEGER PRIMARY KEY REFERENCES task_lists(id) ON DELETE CASCADE,
    enabled INTEGER NOT NULL DEFAULT 1
);

-- Events already notified about (once per event, also when the sync brings
-- one again after a restart); kept a few days.
CREATE TABLE board_notified (
    event_id TEXT PRIMARY KEY,
    at INTEGER NOT NULL
);

-- Task changes waiting to become webhook events (crate::tasks::hooks,
-- crate::webhooks::tasks, docs/webhooks.md "Task events").
--
-- The task store notes a task here before it changes, in the same
-- transaction, only while one of the user's hooks takes a task event. The
-- webhook dispatcher takes the rows once the user's tasks have been quiet for
-- a moment and compares each task as it was (`before`) with how it is then:
-- several writes to one task (a card drawn, then its order and assignees)
-- give one event, and a change that is undone in between gives none.
--
-- V124 and V125 are left unused on purpose (taken by other branches).
CREATE TABLE IF NOT EXISTS task_hook_changes (
    task_id  TEXT PRIMARY KEY,
    list_id  INTEGER NOT NULL,
    -- The task before the first change (JSON, tasks::hooks::Snap); NULL: new.
    before   TEXT,
    -- me | sync | a Matrix ID | '' (not known: read from the board card)
    by       TEXT NOT NULL,
    first_at INTEGER NOT NULL,
    last_at  INTEGER NOT NULL
);

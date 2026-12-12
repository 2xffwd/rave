-- Labels, milestones and card numbers on boards (crate::tasks::marks,
-- docs/tasks.md "Labels, milestones and numbers"). Their definitions live in
-- the board layout (`task_lists.board`: `labels`, `milestones`), as a shared
-- board's board event has them.
--
-- labels:    the task's label ids (JSON array). On a shared board the card's
--            `labels`; on Rave's own and CalDAV lists drawn from the task's
--            CATEGORIES (a category named as a label is that label); on Google
--            lists kept in Rave only.
-- milestone: the task's milestone id. On a shared board the card's
--            `milestone`; on other lists kept in Rave only.
-- number:    the card's number (#12), unique per list. On a shared board the
--            card's `number`; on other lists given by Rave.
ALTER TABLE tasks ADD COLUMN labels TEXT NOT NULL DEFAULT '[]';
ALTER TABLE tasks ADD COLUMN milestone TEXT;
ALTER TABLE tasks ADD COLUMN number INTEGER;

-- Tasks of lists that are not shared are numbered in the order they were made.
UPDATE tasks SET number = (
    SELECT n FROM (
        SELECT t.id AS id, ROW_NUMBER() OVER (PARTITION BY t.list_id ORDER BY t.created_at, t.id) AS n
        FROM tasks t JOIN task_lists l ON l.id = t.list_id WHERE l.kind != 'matrix'
    ) x WHERE x.id = tasks.id
)
WHERE list_id IN (SELECT id FROM task_lists WHERE kind != 'matrix');

CREATE INDEX IF NOT EXISTS tasks_list_number ON tasks (list_id, number);

-- The highest card number a list has given or shown, so a deleted card's
-- number is not given again.
ALTER TABLE task_lists ADD COLUMN top_number INTEGER NOT NULL DEFAULT 0;
UPDATE task_lists SET top_number = COALESCE((SELECT MAX(number) FROM tasks WHERE tasks.list_id = task_lists.id), 0);

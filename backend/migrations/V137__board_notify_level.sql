-- Notification levels per shared board (crate::tasks::comments, docs/tasks.md
-- "Notifications"): `off`, `me` (assigned to you, comments on your cards,
-- mentions: the default) or `all` (also everyone else's changes, bundled).
-- What was on becomes `me`, what was off `off`. `enabled` is kept in step
-- (on unless `off`) for an older Rave reading the table.
ALTER TABLE board_notify ADD COLUMN level TEXT NOT NULL DEFAULT 'me' CHECK (level IN ('off', 'me', 'all'));
UPDATE board_notify SET level = 'off' WHERE enabled = 0;

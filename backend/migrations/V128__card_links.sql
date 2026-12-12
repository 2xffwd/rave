-- Links between cards (crate::tasks::links, docs/tasks.md "Links between
-- cards"): blocks / is blocked by / related to, as the task holding the link
-- stores it. A JSON array of `{"type": "blocked_by"|"blocks"|"related", ...}`
-- naming the other card of the same list either by `card` (its number: on a
-- shared board the card's `links`, on Google lists kept in Rave only) or by
-- `uid` (Rave's own and CalDAV lists: drawn from the task's RELATED-TO lines,
-- RELTYPE=DEPENDS-ON or X-RAVE-RELATED). The other side ("is blocked by" for
-- "blocks") is worked out when tasks are read, never stored twice.
ALTER TABLE tasks ADD COLUMN links TEXT NOT NULL DEFAULT '[]';

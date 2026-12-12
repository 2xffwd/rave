-- When a message arrived on the server (INTERNALDATE, Unix seconds), as the
-- sync last saw it; NULL for rows cached before, or without one. Muting and
-- follow-up reminders go by this rather than the Date header, which the
-- sender sets.
ALTER TABLE messages ADD COLUMN arrived_epoch INTEGER;

-- A follow-up reminder is about one message: where it was when the reminder
-- was set (or where the Sent copy went), so a message from someone else that
-- carries the same Message-ID is never brought back in its place.
ALTER TABLE follow_ups ADD COLUMN folder TEXT;
ALTER TABLE follow_ups ADD COLUMN uid INTEGER;
ALTER TABLE follow_ups ADD COLUMN uid_validity INTEGER;
-- The copy Rave put in the inbox when it brought the message back.
ALTER TABLE follow_ups ADD COLUMN inbox_uid INTEGER;

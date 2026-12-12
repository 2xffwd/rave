-- Per-user visibility survives index rebuilds and reconnection.
CREATE TABLE chat_removed (
    identity TEXT NOT NULL,
    room TEXT NOT NULL,
    event TEXT NOT NULL,
    PRIMARY KEY (identity, room, event)
) WITHOUT ROWID;
CREATE TABLE chat_reminders (
    task TEXT PRIMARY KEY REFERENCES tasks(id) ON DELETE CASCADE
);
CREATE TRIGGER chat_reminder_edited AFTER UPDATE OF title, notes, list_id ON tasks
WHEN OLD.title != NEW.title OR OLD.notes != NEW.notes OR OLD.list_id != NEW.list_id
BEGIN
    DELETE FROM chat_reminders WHERE task = OLD.id;
END;

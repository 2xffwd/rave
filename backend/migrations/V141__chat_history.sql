-- List bridged conversations even after logout. No message bodies or credentials.
CREATE TABLE chat_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    identity TEXT NOT NULL,
    account TEXT NOT NULL,
    room TEXT NOT NULL,
    name TEXT NOT NULL,
    network TEXT NOT NULL,
    receiver TEXT NOT NULL,
    shared INTEGER NOT NULL,
    latest INTEGER NOT NULL,
    cutoff INTEGER NOT NULL DEFAULT 0,
    UNIQUE(identity, room)
);

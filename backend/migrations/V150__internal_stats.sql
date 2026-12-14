-- Internal stats (crate::internal_stats): a few usage counters, kept only in
-- the user's own database. Counted as things happen, so they stay when the
-- mail, chats or tasks they count are deleted. Keys come from a fixed list
-- in the code (never free text); no content, addresses or names.
--
-- internal_stats: per calendar month (in the user's calendar time zone) a
-- value per key, e.g. ('mail.sent', 42) or ('mail.sent.bytes', 1234567).
CREATE TABLE internal_stats (
    year INTEGER NOT NULL,
    month INTEGER NOT NULL CHECK (month BETWEEN 1 AND 12),
    key TEXT NOT NULL,
    value INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (year, month, key)
) WITHOUT ROWID;

-- internal_stats_hours: per year and series (e.g. 'mail.sent') a count per
-- weekday (0 = Monday) and hour of the day: at most 168 rows per series and
-- year.
CREATE TABLE internal_stats_hours (
    year INTEGER NOT NULL,
    series TEXT NOT NULL,
    weekday INTEGER NOT NULL CHECK (weekday BETWEEN 0 AND 6),
    hour INTEGER NOT NULL CHECK (hour BETWEEN 0 AND 23),
    value INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (year, series, weekday, hour)
) WITHOUT ROWID;

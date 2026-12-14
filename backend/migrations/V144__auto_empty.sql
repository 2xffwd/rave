-- Empty Trash and Junk automatically (crate::auto_empty, docs/features.md):
-- one row per user. `trash_days` / `junk_days`: messages that have been in
-- the folder longer than this many days (7, 14, 30, 60 or 90) are deleted
-- for good once a day; NULL: off (the default). `last_run_at`: when the
-- daily job last ran (Unix seconds; NULL: not yet, or a setting was turned
-- on or shortened since, so it runs at the next sync). `last_failed`: a
-- folder failed then, so it is tried again sooner. `last_result`: what each
-- folder's run did (JSON, shown in Settings).
CREATE TABLE auto_empty (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    trash_days INTEGER CHECK (trash_days IN (7, 14, 30, 60, 90)),
    junk_days INTEGER CHECK (junk_days IN (7, 14, 30, 60, 90)),
    last_run_at INTEGER,
    last_failed INTEGER NOT NULL DEFAULT 0,
    last_result TEXT
);

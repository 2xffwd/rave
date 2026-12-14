//! What the chat search index still has to do (V110): history per room read
//! backwards (resumable), messages waiting for their room key, files waiting
//! for Tika. See `crate::matrix::index`.

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

pub const FILE_FAILED: i64 = 2;
pub const FILE_GAVE_UP: i64 = 3;
/// Failed tries before a file is given up on (as mail attachments).
pub const FILE_MAX_ATTEMPTS: i64 = crate::db::attachment_index::MAX_ATTEMPTS;
/// Tries to decrypt a message before it is forgotten (keys that never came).
pub const UTD_MAX_ATTEMPTS: i64 = 12;

/// Wait before try `attempts + 1`: 15 min, 1 h, 4 h, then 16 h.
pub fn backoff_secs(attempts: i64) -> i64 {
    15 * 60 * 4i64.pow(attempts.clamp(1, 4) as u32 - 1)
}

fn err(what: &str) -> impl Fn(rusqlite::Error) -> String + '_ {
    move |e| format!("{what}: {e}")
}

/// A room to read history of: the joined rooms not known yet are added
/// (`last_ts`: their latest activity, newest are read first); known ones get
/// their `last_ts` updated.
pub fn add_rooms(conn: &Connection, account: &str, rooms: &[(String, i64)]) -> Result<(), String> {
    let mut stmt = conn
        .prepare(
            "INSERT INTO chat_index_rooms (account, room_id, last_ts) VALUES (?1, ?2, ?3)
             ON CONFLICT (account, room_id) DO UPDATE SET last_ts = MAX(last_ts, excluded.last_ts)",
        )
        .map_err(err("Failed to prepare chat rooms"))?;
    for (room, ts) in rooms {
        stmt.execute(params![account, room, ts]).map_err(err("Failed to add a chat room"))?;
    }
    Ok(())
}

/// The next room whose history is to be read (newest activity first) and
/// where its next page starts.
pub fn next_room(conn: &Connection, account: &str) -> Result<Option<(String, Option<String>)>, String> {
    conn.query_row(
        "SELECT room_id, token FROM chat_index_rooms WHERE account = ?1 AND done = 0
         ORDER BY last_ts DESC, room_id LIMIT 1",
        params![account],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .optional()
    .map_err(err("Failed to read the chat backfill"))
}

/// A page was read: the next starts at `token`; `None` means the start of
/// the room's history was reached. The first page (`from_newest`) covers
/// the room up to its activity then: later activity is caught up.
pub fn page_read(conn: &Connection, account: &str, room: &str, token: Option<&str>, events: i64, from_newest: bool, now: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE chat_index_rooms SET token = ?3, done = ?4, events = events + ?5, updated_at = ?6,
                synced_ts = CASE WHEN ?7 THEN last_ts ELSE synced_ts END
         WHERE account = ?1 AND room_id = ?2 AND done = 0",
        params![account, room, token, i64::from(token.is_none()), events, now, from_newest],
    )
    .map(|_| ())
    .map_err(err("Failed to record chat backfill progress"))
}

/// A room whose history is read but that has had activity since it was
/// last caught up: (room, its activity, caught up to).
pub fn next_catch_up(conn: &Connection, account: &str) -> Result<Option<(String, i64, i64)>, String> {
    conn.query_row(
        "SELECT room_id, last_ts, synced_ts FROM chat_index_rooms
         WHERE account = ?1 AND done = 1 AND last_ts > synced_ts
         ORDER BY last_ts DESC LIMIT 1",
        params![account],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()
    .map_err(err("Failed to read the chat catch-up"))
}

/// The room is indexed up to its activity `ts`.
pub fn caught_up(conn: &Connection, account: &str, room: &str, ts: i64) -> Result<(), String> {
    conn.execute(
        "UPDATE chat_index_rooms SET synced_ts = MAX(synced_ts, ?3) WHERE account = ?1 AND room_id = ?2",
        params![account, room, ts],
    )
    .map(|_| ())
    .map_err(err("Failed to record a chat catch-up"))
}

/// Start the room's history over (the stored token is no longer accepted).
pub fn restart_room(conn: &Connection, account: &str, room: &str) -> Result<(), String> {
    conn.execute("UPDATE chat_index_rooms SET token = NULL WHERE account = ?1 AND room_id = ?2", params![account, room])
        .map(|_| ())
        .map_err(err("Failed to restart a chat room's backfill"))
}

/// How far the history is read, over the given accounts.
#[derive(Debug, Default, Serialize, PartialEq)]
pub struct Progress {
    pub rooms_total: i64,
    pub rooms_done: i64,
    pub pending_decrypt: i64,
    pub pending_files: i64,
    /// Removed conversations whose history scan is not finished yet: their
    /// new messages show when it is (`matrix::history`).
    pub history_scans: i64,
}

pub fn progress(conn: &Connection, accounts: &[&str]) -> Result<Progress, String> {
    let mut p = Progress::default();
    for a in accounts {
        let (total, done): (i64, i64) = conn
            .query_row(
                "SELECT COUNT(*), COALESCE(SUM(done), 0) FROM chat_index_rooms WHERE account = ?1",
                params![a],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(err("Failed to read chat backfill progress"))?;
        p.rooms_total += total;
        p.rooms_done += done;
        p.pending_decrypt += conn
            .query_row("SELECT COUNT(*) FROM chat_index_utd WHERE account = ?1", params![a], |r| r.get::<_, i64>(0))
            .map_err(err("Failed to count undecrypted chat messages"))?;
        p.pending_files += conn
            .query_row(
                "SELECT COUNT(*) FROM chat_index_files WHERE account = ?1 AND state IN (0, 2)",
                params![a],
                |r| r.get::<_, i64>(0),
            )
            .map_err(err("Failed to count chat files"))?;
        p.history_scans += conn
            .query_row(
                "SELECT COUNT(*) FROM chat_history WHERE account = ?1 AND cutoff > 0 AND page_from IS NOT NULL",
                params![a],
                |r| r.get::<_, i64>(0),
            )
            .map_err(err("Failed to count chat history scans"))?;
    }
    Ok(p)
}

/// A message that could not be decrypted: tried again when keys arrive.
pub fn add_utd(conn: &Connection, account: &str, room: &str, event_id: &str, session_id: &str, now: i64) -> Result<(), String> {
    conn.execute(
        "INSERT OR IGNORE INTO chat_index_utd (account, event_id, room_id, session_id, retry_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![account, event_id, room, session_id, now + backoff_secs(1)],
    )
    .map(|_| ())
    .map_err(err("Failed to note an undecrypted chat message"))
}

/// Undecrypted messages of these Megolm sessions (their keys arrived).
pub fn utd_for_sessions(conn: &Connection, account: &str, sessions: &[String]) -> Result<Vec<(String, String)>, String> {
    let mut stmt = conn
        .prepare("SELECT room_id, event_id FROM chat_index_utd WHERE account = ?1 AND session_id = ?2")
        .map_err(err("Failed to prepare undecrypted messages"))?;
    let mut out = Vec::new();
    for s in sessions {
        let rows = stmt
            .query_map(params![account, s], |r| Ok((r.get(0)?, r.get(1)?)))
            .and_then(|rows| rows.collect::<Result<Vec<(String, String)>, _>>())
            .map_err(err("Failed to read undecrypted messages"))?;
        out.extend(rows);
    }
    Ok(out)
}

/// Undecrypted messages due for another try.
pub fn utd_due(conn: &Connection, account: &str, now: i64, limit: u32) -> Result<Vec<(String, String)>, String> {
    let mut stmt = conn
        .prepare("SELECT room_id, event_id FROM chat_index_utd WHERE account = ?1 AND retry_at <= ?2 ORDER BY retry_at LIMIT ?3")
        .map_err(err("Failed to prepare undecrypted messages"))?;
    stmt.query_map(params![account, now, limit], |r| Ok((r.get(0)?, r.get(1)?)))
        .and_then(|rows| rows.collect())
        .map_err(err("Failed to read undecrypted messages"))
}

/// The message was decrypted (or is gone): forget it.
pub fn utd_resolved(conn: &Connection, account: &str, event_id: &str) -> Result<(), String> {
    conn.execute("DELETE FROM chat_index_utd WHERE account = ?1 AND event_id = ?2", params![account, event_id])
        .map(|_| ())
        .map_err(err("Failed to forget an undecrypted chat message"))
}

/// Still not decryptable: try later, or forget it after
/// [`UTD_MAX_ATTEMPTS`] (keys arriving later still find it by session).
pub fn utd_failed(conn: &Connection, account: &str, event_id: &str, now: i64) -> Result<(), String> {
    let attempts: i64 = conn
        .query_row("SELECT attempts FROM chat_index_utd WHERE account = ?1 AND event_id = ?2", params![account, event_id], |r| r.get(0))
        .optional()
        .map_err(err("Failed to read an undecrypted chat message"))?
        .unwrap_or(0)
        + 1;
    if attempts >= UTD_MAX_ATTEMPTS {
        // Kept, but only a room key for its session brings it back.
        conn.execute(
            "UPDATE chat_index_utd SET attempts = ?3, retry_at = ?4 WHERE account = ?1 AND event_id = ?2",
            params![account, event_id, attempts, i64::MAX],
        )
    } else {
        conn.execute(
            "UPDATE chat_index_utd SET attempts = ?3, retry_at = ?4 WHERE account = ?1 AND event_id = ?2",
            params![account, event_id, attempts, now + backoff_secs(attempts)],
        )
    }
    .map(|_| ())
    .map_err(err("Failed to record an undecrypted chat message"))
}

/// A file whose text Tika should read (once).
pub fn add_file(conn: &Connection, account: &str, room: &str, event_id: &str, ts: i64) -> Result<bool, String> {
    conn.execute(
        "INSERT OR IGNORE INTO chat_index_files (account, event_id, room_id, ts) VALUES (?1, ?2, ?3, ?4)",
        params![account, event_id, room, ts],
    )
    .map(|n| n > 0)
    .map_err(err("Failed to note a chat file"))
}

/// Files due (never tried, or failed and due again), newest first.
pub fn files_due(conn: &Connection, account: &str, now: i64, limit: u32) -> Result<Vec<(String, String)>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT room_id, event_id FROM chat_index_files
             WHERE account = ?1 AND (state = 0 OR (state = 2 AND retry_at <= ?2))
             ORDER BY ts DESC LIMIT ?3",
        )
        .map_err(err("Failed to prepare chat files"))?;
    stmt.query_map(params![account, now, limit], |r| Ok((r.get(0)?, r.get(1)?)))
        .and_then(|rows| rows.collect())
        .map_err(err("Failed to read chat files"))
}

pub fn file_done(conn: &Connection, account: &str, event_id: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE chat_index_files SET state = 1, retry_at = 0 WHERE account = ?1 AND event_id = ?2",
        params![account, event_id],
    )
    .map(|_| ())
    .map_err(err("Failed to record a chat file"))
}

/// Extraction failed: retry with backoff, or give up.
pub fn file_failed(conn: &Connection, account: &str, event_id: &str, now: i64) -> Result<(), String> {
    let attempts: i64 = conn
        .query_row("SELECT attempts FROM chat_index_files WHERE account = ?1 AND event_id = ?2", params![account, event_id], |r| r.get(0))
        .optional()
        .map_err(err("Failed to read a chat file"))?
        .unwrap_or(0)
        + 1;
    let (state, retry) = if attempts >= FILE_MAX_ATTEMPTS { (FILE_GAVE_UP, 0) } else { (FILE_FAILED, now + backoff_secs(attempts)) };
    conn.execute(
        "UPDATE chat_index_files SET state = ?3, attempts = ?4, retry_at = ?5 WHERE account = ?1 AND event_id = ?2",
        params![account, event_id, state, attempts, retry],
    )
    .map(|_| ())
    .map_err(err("Failed to record a chat file failure"))
}

/// The file's text is to be read again (its document was written again
/// with only the stored part of the text).
pub fn file_again(conn: &Connection, account: &str, event_id: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE chat_index_files SET state = 0, attempts = 0, retry_at = 0 WHERE account = ?1 AND event_id = ?2",
        params![account, event_id],
    )
    .map(|_| ())
    .map_err(err("Failed to queue a chat file again"))
}

/// The index was made new: read every room's history again (files are
/// noted again as their messages are read). Undecrypted messages stay.
pub fn restart_account(conn: &Connection, account: &str) -> Result<(), String> {
    for table in ["chat_index_rooms", "chat_index_files"] {
        conn.execute(&format!("DELETE FROM {table} WHERE account = ?1"), params![account])
            .map_err(err("Failed to restart the chat index"))?;
    }
    Ok(())
}

/// Rooms the index has state for.
pub fn rooms(conn: &Connection, account: &str) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare("SELECT room_id FROM chat_index_rooms WHERE account = ?1")
        .map_err(err("Failed to read chat index rooms"))?;
    let rows = stmt
        .query_map(params![account], |r| r.get(0))
        .map_err(err("Failed to read chat index rooms"))?;
    rows.collect::<Result<Vec<String>, _>>().map_err(err("Failed to read chat index rooms"))
}

/// Forget a room the account has left (a portal the bridge deleted).
pub fn clear_room(conn: &Connection, account: &str, room: &str) -> Result<(), String> {
    for table in ["chat_index_rooms", "chat_index_utd", "chat_index_files", "chat_kept"] {
        conn.execute(&format!("DELETE FROM {table} WHERE account = ?1 AND room_id = ?2"), params![account, room])
            .map_err(err("Failed to clear chat index room"))?;
    }
    Ok(())
}

/// Drop the payload and pending work while retaining a completed backfill.
pub fn clear_history(conn: &Connection, account: &str, room: &str) -> Result<(), String> {
    for table in ["chat_index_utd", "chat_index_files", "chat_kept"] {
        conn.execute(&format!("DELETE FROM {table} WHERE account=?1 AND room_id=?2"), params![account, room])
            .map_err(err("Failed to clear chat index history"))?;
    }
    conn.execute("INSERT INTO chat_index_rooms(account,room_id,done) VALUES (?1,?2,1)
        ON CONFLICT(account,room_id) DO UPDATE SET done=1,token=NULL,synced_ts=last_ts,events=0",
        params![account,room]).map_err(err("Failed to stop chat history backfill"))?;
    Ok(())
}

/// Forget everything about one account (disconnected).
pub fn clear_account(conn: &Connection, account: &str) -> Result<(), String> {
    for table in ["chat_index_rooms", "chat_index_utd", "chat_index_files", "chat_kept"] {
        conn.execute(&format!("DELETE FROM {table} WHERE account = ?1"), params![account])
            .map_err(err("Failed to clear chat index state"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_left_room_is_forgotten_alone() {
        let conn = crate::db::pool::open_test_db();
        add_rooms(&conn, "main", &[("!a:example.com".into(), 10), ("!b:example.com".into(), 20)]).unwrap();
        add_rooms(&conn, "ext", &[("!a:example.com".into(), 10)]).unwrap();
        clear_room(&conn, "main", "!a:example.com").unwrap();
        assert_eq!(rooms(&conn, "main").unwrap(), vec!["!b:example.com".to_string()]);
        assert_eq!(rooms(&conn, "ext").unwrap(), vec!["!a:example.com".to_string()]);
    }

    #[test]
    fn backfill_resumes_newest_rooms_first_and_counts_progress() {
        let conn = crate::db::pool::open_test_db();
        add_rooms(&conn, "main", &[("!old:example.com".into(), 10), ("!new:example.com".into(), 20)]).unwrap();
        add_rooms(&conn, "external", &[("!ext:example.org".into(), 5)]).unwrap();
        assert_eq!(next_room(&conn, "main").unwrap(), Some(("!new:example.com".into(), None)));
        page_read(&conn, "main", "!new:example.com", Some("t1"), 50, true, 1).unwrap();
        assert_eq!(next_room(&conn, "main").unwrap(), Some(("!new:example.com".into(), Some("t1".into()))));
        page_read(&conn, "main", "!new:example.com", None, 3, false, 2).unwrap();
        assert_eq!(next_room(&conn, "main").unwrap(), Some(("!old:example.com".into(), None)));
        // Read up to its activity then (20): nothing to catch up.
        assert_eq!(next_catch_up(&conn, "main").unwrap(), None);
        // Adding again keeps the progress; newer activity is caught up.
        add_rooms(&conn, "main", &[("!new:example.com".into(), 30)]).unwrap();
        assert_eq!(next_catch_up(&conn, "main").unwrap(), Some(("!new:example.com".into(), 30, 20)));
        caught_up(&conn, "main", "!new:example.com", 30).unwrap();
        assert_eq!(next_catch_up(&conn, "main").unwrap(), None);
        let p = progress(&conn, &["main"]).unwrap();
        assert_eq!((p.rooms_total, p.rooms_done), (2, 1));
        page_read(&conn, "main", "!old:example.com", Some("t9"), 1, true, 3).unwrap();
        restart_room(&conn, "main", "!old:example.com").unwrap();
        assert_eq!(next_room(&conn, "main").unwrap(), Some(("!old:example.com".into(), None)));
        assert_eq!(progress(&conn, &["main", "external"]).unwrap().rooms_total, 3);
        clear_account(&conn, "main").unwrap();
        assert_eq!(progress(&conn, &["main"]).unwrap(), Progress::default());
    }

    #[test]
    fn undecrypted_messages_wait_for_their_session_or_a_retry() {
        let conn = crate::db::pool::open_test_db();
        add_utd(&conn, "external", "!r:example.org", "$a", "s1", 100).unwrap();
        add_utd(&conn, "external", "!r:example.org", "$b", "s2", 100).unwrap();
        assert_eq!(utd_for_sessions(&conn, "external", &["s1".into()]).unwrap(), vec![("!r:example.org".into(), "$a".into())]);
        assert!(utd_due(&conn, "external", 100, 10).unwrap().is_empty());
        assert_eq!(utd_due(&conn, "external", 100 + backoff_secs(1), 10).unwrap().len(), 2);
        utd_resolved(&conn, "external", "$a").unwrap();
        for _ in 0..UTD_MAX_ATTEMPTS {
            utd_failed(&conn, "external", "$b", 0).unwrap();
        }
        assert!(utd_due(&conn, "external", i64::MAX - 1, 10).unwrap().is_empty(), "only its key brings it back");
        assert_eq!(utd_for_sessions(&conn, "external", &["s2".into()]).unwrap().len(), 1);
        assert_eq!(progress(&conn, &["external"]).unwrap().pending_decrypt, 1);
    }

    #[test]
    fn files_are_read_once_with_backoff() {
        let conn = crate::db::pool::open_test_db();
        assert!(add_file(&conn, "main", "!r:example.com", "$f", 5).unwrap());
        assert!(!add_file(&conn, "main", "!r:example.com", "$f", 5).unwrap());
        assert_eq!(files_due(&conn, "main", 0, 10).unwrap().len(), 1);
        file_failed(&conn, "main", "$f", 0).unwrap();
        assert!(files_due(&conn, "main", 0, 10).unwrap().is_empty());
        assert_eq!(files_due(&conn, "main", backoff_secs(1), 10).unwrap().len(), 1);
        for _ in 0..FILE_MAX_ATTEMPTS {
            file_failed(&conn, "main", "$f", 0).unwrap();
        }
        assert!(files_due(&conn, "main", i64::MAX, 10).unwrap().is_empty());
        add_file(&conn, "main", "!r:example.com", "$g", 6).unwrap();
        file_done(&conn, "main", "$g").unwrap();
        assert_eq!(progress(&conn, &["main"]).unwrap().pending_files, 0);
        // Read again (its document lost the rest of the text).
        file_again(&conn, "main", "$g").unwrap();
        assert_eq!(files_due(&conn, "main", 0, 10).unwrap(), vec![("!r:example.com".into(), "$g".into())]);
    }

    #[test]
    fn a_new_index_reads_history_again_but_keeps_undecrypted_messages() {
        let conn = crate::db::pool::open_test_db();
        add_rooms(&conn, "main", &[("!a:example.com".into(), 10)]).unwrap();
        page_read(&conn, "main", "!a:example.com", None, 5, true, 1).unwrap();
        add_file(&conn, "main", "!a:example.com", "$f", 5).unwrap();
        file_done(&conn, "main", "$f").unwrap();
        add_utd(&conn, "main", "!a:example.com", "$u", "s", 0).unwrap();
        add_rooms(&conn, "external", &[("!x:example.org".into(), 10)]).unwrap();
        page_read(&conn, "external", "!x:example.org", None, 5, true, 1).unwrap();
        restart_account(&conn, "main").unwrap();
        add_rooms(&conn, "main", &[("!a:example.com".into(), 10)]).unwrap();
        assert_eq!(next_room(&conn, "main").unwrap(), Some(("!a:example.com".into(), None)));
        assert!(add_file(&conn, "main", "!a:example.com", "$f", 5).unwrap());
        assert_eq!(progress(&conn, &["main"]).unwrap().pending_decrypt, 1);
        assert_eq!(next_room(&conn, "external").unwrap(), None);
    }
}

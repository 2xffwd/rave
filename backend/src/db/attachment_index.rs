//! Per-message state of attachment indexing (V068): which messages with
//! attachments have had their attachment text indexed, which failed and when
//! to try them again. The text itself lives only in the search index.

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

pub const FAILED: i64 = 2;
pub const GAVE_UP: i64 = 3;

/// Failed tries before a message is given up on.
pub const MAX_ATTEMPTS: i64 = 4;

/// Wait before try `attempts + 1`: 15 min, 1 h, 4 h.
fn backoff_secs(attempts: i64) -> i64 {
    15 * 60 * 4i64.pow(attempts.clamp(1, 4) as u32 - 1)
}

/// Messages whose attachments are still to be indexed (newest first): body
/// indexed (cached or not), never looked at or due for another try, in a
/// searched folder.
pub fn pending(conn: &Connection, limit: u32, now: i64) -> Result<Vec<(String, u32)>, String> {
    let sql = format!(
        "SELECT folder, uid FROM messages
         WHERE has_attachments = 1 AND indexed = 1 AND attachment_state IN (0, 2)
           AND (attachment_state = 0 OR attachment_retry_at <= ?2) AND {}
         ORDER BY date_epoch DESC LIMIT ?1",
        crate::folder_kind::sql_not_excluded(conn, "folder")
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("Failed to prepare attachment backlog: {e}"))?;
    stmt.query_map(params![limit, now], |r| Ok((r.get::<_, String>(0)?, r.get::<_, u32>(1)?)))
        .and_then(|rows| rows.collect())
        .map_err(|e| format!("Failed to read attachment backlog: {e}"))
}

/// The message's attachments are in the index (`count` of them with text).
pub fn mark_done(conn: &Connection, folder: &str, uid: u32, count: u32) -> Result<(), String> {
    conn.execute(
        "UPDATE messages SET attachment_state = 1, attachment_retry_at = 0, attachments_indexed = ?3
         WHERE folder = ?1 AND uid = ?2",
        params![folder, uid, count],
    )
    .map(|_| ())
    .map_err(|e| format!("Failed to record indexed attachments: {e}"))
}

/// Extraction failed (some text, `count` attachments, may be indexed): try
/// again after a backoff, or give up after `MAX_ATTEMPTS`.
pub fn mark_failed(conn: &Connection, folder: &str, uid: u32, count: u32, now: i64) -> Result<(), String> {
    let attempts: i64 = conn
        .query_row("SELECT attachment_attempts FROM messages WHERE folder = ?1 AND uid = ?2", params![folder, uid], |r| r.get(0))
        .unwrap_or(0)
        + 1;
    let (state, retry_at) = if attempts >= MAX_ATTEMPTS { (GAVE_UP, 0) } else { (FAILED, now + backoff_secs(attempts)) };
    conn.execute(
        "UPDATE messages SET attachment_state = ?3, attachment_attempts = ?4, attachment_retry_at = ?5,
                attachments_indexed = ?6
         WHERE folder = ?1 AND uid = ?2",
        params![folder, uid, state, attempts, retry_at, count],
    )
    .map(|_| ())
    .map_err(|e| format!("Failed to record an attachment failure: {e}"))
}

/// Start over (the search index was cleared): every message is to do again.
pub fn reset_all(conn: &Connection) -> Result<usize, String> {
    // Everything is read again with today's setup: no re-check needed.
    conn.execute("UPDATE attachment_recheck SET finished = 1", [])
        .map_err(|e| format!("Failed to reset attachment indexing: {e}"))?;
    conn.execute(
        "UPDATE messages SET attachment_state = 0, attachment_attempts = 0, attachment_retry_at = 0, attachments_indexed = 0
         WHERE attachment_state != 0 OR attachment_attempts != 0 OR attachments_indexed != 0",
        [],
    )
    .map_err(|e| format!("Failed to reset attachment indexing: {e}"))
}

// ---------------------------------------------------------------------------
// Reading attachments again after the extractor changed (V073)
// ---------------------------------------------------------------------------

/// Messages checked per step of the re-check (cheap: no IMAP, no Tika).
pub const RECHECK_BATCH: u32 = 2000;

/// A message read before, as the re-check sees it.
#[derive(Debug, Clone)]
pub struct RecheckRow {
    pub rowid: i64,
    /// `attachment_state`: only 1 (indexed) and 3 (given up) are queued again.
    pub state: i64,
    /// Attachments whose text is in the index.
    pub with_text: u32,
    /// The cached attachment list (`filename`, `content_type`, `size`).
    pub attachments_json: Option<String>,
}

/// Note the extractor setup (`Tika::extractor_key`) and start a re-check
/// when it changed. A database that never recorded one counts as read with
/// `legacy_key` (Rave before OCR support). True while a re-check is to do.
#[cfg(test)]
pub fn start_recheck(conn: &Connection, key: &str, legacy_key: &str) -> Result<bool, String> {
    start_recheck_unless(conn, key, legacy_key, |_| false)
}

/// `start_recheck`, except that a recorded key for which `reads_no_less`
/// holds (it read at least what `key` reads: languages dropped) is replaced
/// by `key` without a re-check.
pub fn start_recheck_unless(conn: &Connection, key: &str, legacy_key: &str, reads_no_less: impl Fn(&str) -> bool) -> Result<bool, String> {
    let row: Option<(String, bool)> = conn
        .query_row("SELECT extractor, finished FROM attachment_recheck WHERE id = 1", [], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)))
        .optional()
        .map_err(|e| format!("Failed to read the attachment re-check: {e}"))?;
    let err = |e: rusqlite::Error| format!("Failed to record the attachment re-check: {e}");
    match row {
        Some((known, finished)) if known == key => Ok(!finished),
        Some((known, finished)) if reads_no_less(&known) => {
            conn.execute("UPDATE attachment_recheck SET extractor = ?1 WHERE id = 1", [key]).map_err(err)?;
            Ok(!finished)
        }
        Some(_) => {
            conn.execute(
                "UPDATE attachment_recheck SET extractor = ?1, after_rowid = 0, checked = 0, requeued = 0, finished = 0 WHERE id = 1",
                [key],
            )
            .map_err(err)?;
            Ok(true)
        }
        None => {
            let needed = key != legacy_key;
            conn.execute(
                "INSERT INTO attachment_recheck (id, extractor, finished) VALUES (1, ?1, ?2)",
                params![key, i64::from(!needed)],
            )
            .map_err(err)?;
            Ok(needed)
        }
    }
}

/// The extractor key recorded by the last `start_recheck_unless`, if any.
pub fn recorded_extractor(conn: &Connection) -> Result<Option<String>, String> {
    conn.query_row("SELECT extractor FROM attachment_recheck WHERE id = 1", [], |r| r.get(0))
        .optional()
        .map_err(|e| format!("Failed to read the attachment re-check: {e}"))
}

/// Record `key` as the extractor setup and queue again only the messages
/// read before (indexed or given up, in searched folders) whose attachment
/// list contains one of `like` (SQL `LIKE` patterns, a cheap first cut) and
/// for which `wants` holds on the list: for an upgrade that reads one more
/// type, instead of the full re-check of every attachment that gave no
/// text. A re-check under way carries on as it was. In one transaction.
/// Returns the messages queued.
pub fn requeue_for_key(conn: &Connection, key: &str, like: &[&str], wants: impl Fn(&str) -> bool) -> Result<usize, String> {
    let err = |e: rusqlite::Error| format!("Failed to queue attachments again: {e}");
    let tx = crate::db::write_tx(conn).map_err(|e| format!("Failed to begin: {e}"))?;
    let matches = if like.is_empty() { "0".to_string() } else { like.iter().map(|_| "attachments_json LIKE ?").collect::<Vec<_>>().join(" OR ") };
    let sql = format!(
        "SELECT rowid, attachments_json FROM messages
         WHERE has_attachments = 1 AND attachment_state IN (1, {GAVE_UP}) AND attachments_json IS NOT NULL AND ({matches}) AND {}",
        crate::folder_kind::sql_not_excluded(&tx, "folder")
    );
    let rows: Vec<(i64, String)> = tx
        .prepare(&sql)
        .and_then(|mut stmt| stmt.query_map(rusqlite::params_from_iter(like), |r| Ok((r.get(0)?, r.get(1)?)))?.collect())
        .map_err(err)?;
    let mut queued = 0;
    for (rowid, json) in rows {
        if wants(&json) {
            queued += tx
                .execute(
                    "UPDATE messages SET attachment_state = 0, attachment_attempts = 0, attachment_retry_at = 0
                     WHERE rowid = ?1 AND attachment_state IN (1, 3)",
                    [rowid],
                )
                .map_err(err)?;
        }
    }
    tx.execute("UPDATE attachment_recheck SET extractor = ?1 WHERE id = 1", [key])
        .map_err(|e| format!("Failed to record the attachment re-check: {e}"))?;
    tx.commit().map_err(|e| format!("Failed to commit: {e}"))?;
    Ok(queued)
}

/// The next `limit` messages with attachments the re-check has not seen
/// (in searched folders), and where it is.
pub fn recheck_batch(conn: &Connection, limit: u32) -> Result<Vec<RecheckRow>, String> {
    let after: i64 = conn
        .query_row("SELECT after_rowid FROM attachment_recheck WHERE id = 1 AND finished = 0", [], |r| r.get(0))
        .optional()
        .map_err(|e| format!("Failed to read the attachment re-check: {e}"))?
        .unwrap_or(i64::MAX);
    let sql = format!(
        "SELECT rowid, attachment_state, attachments_indexed, attachments_json FROM messages
         WHERE rowid > ?1 AND has_attachments = 1 AND {} ORDER BY rowid LIMIT ?2",
        crate::folder_kind::sql_not_excluded(conn, "folder")
    );
    let mut stmt = conn.prepare(&sql).map_err(|e| format!("Failed to prepare the attachment re-check: {e}"))?;
    stmt.query_map(params![after, limit], |r| {
        Ok(RecheckRow { rowid: r.get(0)?, state: r.get(1)?, with_text: r.get::<_, i64>(2)?.max(0) as u32, attachments_json: r.get(3)? })
    })
    .and_then(|rows| rows.collect())
    .map_err(|e| format!("Failed to read the attachment re-check: {e}"))
}

/// Record a step: `checked` (from `recheck_batch`) were looked at and
/// `requeue` (rowids among them) go back to the backfill. A batch shorter
/// than `limit` was the last. In one transaction, so a restart repeats the
/// step or nothing (queuing again is idempotent).
pub fn recheck_record(conn: &Connection, checked: &[RecheckRow], requeue: &[i64], limit: u32) -> Result<(), String> {
    let tx = crate::db::write_tx(conn).map_err(|e| format!("Failed to begin: {e}"))?;
    let mut queued = 0usize;
    for rowid in requeue {
        // Only what is still done: the backfill may have got to it meanwhile.
        queued += tx
            .execute(
                "UPDATE messages SET attachment_state = 0, attachment_attempts = 0, attachment_retry_at = 0
                 WHERE rowid = ?1 AND attachment_state IN (1, 3)",
                [rowid],
            )
            .map_err(|e| format!("Failed to queue attachments again: {e}"))?;
    }
    let last = checked.last().map(|r| r.rowid);
    tx.execute(
        "UPDATE attachment_recheck SET after_rowid = COALESCE(?1, after_rowid), checked = checked + ?2,
                requeued = requeued + ?3, finished = ?4 WHERE id = 1",
        params![last, checked.len() as i64, queued as i64, i64::from(checked.len() < limit as usize)],
    )
    .map_err(|e| format!("Failed to record the attachment re-check: {e}"))?;
    tx.commit().map_err(|e| format!("Failed to commit: {e}"))
}

/// One re-check step with the decision `again` (true: read it again). True
/// when the re-check is through. (The sync does the same in two database
/// calls, deciding in between with the Tika settings.)
#[cfg(test)]
pub fn recheck_step(conn: &Connection, limit: u32, again: impl Fn(&RecheckRow) -> bool) -> Result<bool, String> {
    let rows = recheck_batch(conn, limit)?;
    let requeue: Vec<i64> = rows.iter().filter(|r| matches!(r.state, 1 | GAVE_UP) && again(r)).map(|r| r.rowid).collect();
    recheck_record(conn, &rows, &requeue, limit)?;
    Ok(rows.len() < limit as usize)
}

/// A re-check under way, for Settings → Status.
#[derive(Debug, Default, Clone, Serialize, PartialEq, Eq)]
pub struct RecheckProgress {
    /// Messages with attachments looked at so far.
    pub checked: u64,
    /// Of those, queued to be read again.
    pub requeued: u64,
}

/// The re-check, while one runs.
pub fn recheck_progress(conn: &Connection) -> Result<Option<RecheckProgress>, String> {
    conn.query_row("SELECT checked, requeued FROM attachment_recheck WHERE id = 1 AND finished = 0", [], |r| {
        Ok(RecheckProgress { checked: r.get::<_, i64>(0)? as u64, requeued: r.get::<_, i64>(1)? as u64 })
    })
    .optional()
    .map_err(|e| format!("Failed to read the attachment re-check: {e}"))
}

/// How far attachment indexing has come, for Settings → Status.
#[derive(Debug, Default, Clone, Serialize, PartialEq, Eq)]
pub struct Progress {
    /// Messages with attachments in searched folders.
    pub messages: u64,
    /// Of those, done (indexed, or given up on).
    pub done: u64,
    /// Given up on after repeated failures.
    pub failed: u64,
    /// Waiting for another try.
    pub retrying: u64,
    /// Attachments whose text is in the index.
    pub attachments: u64,
}

pub fn progress(conn: &Connection) -> Result<Progress, String> {
    let sql = format!(
        "SELECT COUNT(*),
                COALESCE(SUM(attachment_state IN (1, 3)), 0),
                COALESCE(SUM(attachment_state = 3), 0),
                COALESCE(SUM(attachment_state = 2), 0),
                COALESCE(SUM(attachments_indexed), 0)
         FROM messages WHERE has_attachments = 1 AND {}",
        crate::folder_kind::sql_not_excluded(conn, "folder")
    );
    conn.query_row(&sql, [], |r| {
        Ok(Progress {
            messages: r.get::<_, i64>(0)? as u64,
            done: r.get::<_, i64>(1)? as u64,
            failed: r.get::<_, i64>(2)? as u64,
            retrying: r.get::<_, i64>(3)? as u64,
            attachments: r.get::<_, i64>(4)? as u64,
        })
    })
    .map_err(|e| format!("Failed to count indexed attachments: {e}"))
}

/// Rave's index holds every message body (none left for the deep indexer)
/// and, when `with_attachments`, every attachment. Both questions are
/// answered from partial indexes (V063, V068).
pub fn index_complete(conn: &Connection, with_attachments: bool) -> Result<bool, String> {
    let not_excluded = crate::folder_kind::sql_not_excluded(conn, "folder");
    let exists = |where_: &str| -> Result<bool, String> {
        conn.query_row(&format!("SELECT EXISTS(SELECT 1 FROM messages WHERE {where_} AND {not_excluded})"), [], |r| r.get(0))
            .map_err(|e| format!("Failed to check the search index: {e}"))
    };
    if exists("indexed = 0 AND index_failures < 3")? {
        return Ok(false);
    }
    Ok(!with_attachments || !exists("has_attachments = 1 AND indexed = 1 AND attachment_state IN (0, 2)")?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::messages::{UpsertMessageParams, upsert_message};
    use crate::db::pool::open_test_db;

    fn insert(conn: &Connection, folder: &str, uid: u32, has_attachments: bool, indexed: bool) {
        conn.execute("INSERT OR IGNORE INTO folders (name) VALUES (?1)", params![folder]).unwrap();
        upsert_message(conn, folder, uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "s", from_address: "a@b", from_name: "", to_json: "[]", cc_json: "[]", date: "", date_epoch: i64::from(uid), flags_csv: "", size: 1, has_attachments, snippet: "", reaction: None }).unwrap();
        if indexed {
            conn.execute("UPDATE messages SET indexed = 1 WHERE folder = ?1 AND uid = ?2", params![folder, uid]).unwrap();
        }
    }

    #[test]
    fn backlog_progress_and_resume() {
        let conn = open_test_db();
        insert(&conn, "INBOX", 1, true, true);
        insert(&conn, "INBOX", 2, true, true);
        insert(&conn, "INBOX", 3, false, true);
        insert(&conn, "INBOX", 4, true, false); // the deep indexer gets it first
        insert(&conn, "Trash", 5, true, true);
        assert_eq!(pending(&conn, 10, 0).unwrap(), [("INBOX".to_string(), 2), ("INBOX".to_string(), 1)]);
        assert_eq!(progress(&conn).unwrap(), Progress { messages: 3, ..Default::default() });

        mark_done(&conn, "INBOX", 2, 3).unwrap();
        // The state is in the database: a restart carries on with what is left.
        assert_eq!(pending(&conn, 10, 0).unwrap(), [("INBOX".to_string(), 1)]);
        assert_eq!(progress(&conn).unwrap(), Progress { messages: 3, done: 1, attachments: 3, ..Default::default() });

        // Failures wait with a growing backoff, then are given up.
        let now = 1_000_000;
        mark_failed(&conn, "INBOX", 1, 0, now).unwrap();
        assert!(pending(&conn, 10, now).unwrap().is_empty());
        assert_eq!(pending(&conn, 10, now + 15 * 60).unwrap().len(), 1);
        assert_eq!(progress(&conn).unwrap().retrying, 1);
        for _ in 1..MAX_ATTEMPTS {
            mark_failed(&conn, "INBOX", 1, 0, now).unwrap();
        }
        assert!(pending(&conn, 10, i64::MAX).unwrap().is_empty());
        assert_eq!(progress(&conn).unwrap(), Progress { messages: 3, done: 2, failed: 1, attachments: 3, retrying: 0 });

        assert_eq!(reset_all(&conn).unwrap(), 2);
        assert_eq!(pending(&conn, 10, 0).unwrap().len(), 2);
    }

    fn state(conn: &Connection, uid: u32) -> i64 {
        conn.query_row("SELECT attachment_state FROM messages WHERE uid = ?1", [uid], |r| r.get(0)).unwrap()
    }

    #[test]
    fn recheck_queues_what_gave_no_text_and_resumes() {
        let conn = open_test_db();
        for uid in 1..=6 {
            insert(&conn, "INBOX", uid, true, true);
        }
        insert(&conn, "INBOX", 7, false, true);
        mark_done(&conn, "INBOX", 1, 0).unwrap(); // read, nothing came back
        mark_done(&conn, "INBOX", 2, 2).unwrap(); // read, text
        for _ in 0..MAX_ATTEMPTS {
            mark_failed(&conn, "INBOX", 3, 0, 0).unwrap(); // given up
        }
        mark_done(&conn, "INBOX", 4, 1).unwrap();
        // 5 is still to do (state 0); 6 is waiting for a retry.
        mark_failed(&conn, "INBOX", 6, 0, 0).unwrap();
        // "Read again" here: whatever gave no text.
        let again = |r: &RecheckRow| r.with_text == 0;

        // First run with the setup of old: nothing to do.
        assert!(!start_recheck(&conn, "plain", "plain").unwrap());
        assert!(recheck_progress(&conn).unwrap().is_none());
        assert!(!start_recheck(&conn, "plain", "plain").unwrap(), "unchanged");
        assert!(recheck_step(&conn, 100, again).unwrap(), "a finished re-check does nothing");
        assert_eq!(state(&conn, 1), 1);

        // OCR on: a re-check, two messages at a time (resumable).
        assert!(start_recheck(&conn, "ocr", "plain").unwrap());
        assert!(!recheck_step(&conn, 2, again).unwrap());
        assert_eq!(recheck_progress(&conn).unwrap(), Some(RecheckProgress { checked: 2, requeued: 1 }));
        // A restart: the same key carries on where it was.
        assert!(start_recheck(&conn, "ocr", "plain").unwrap());
        assert!(!recheck_step(&conn, 2, again).unwrap());
        assert!(!recheck_step(&conn, 2, again).unwrap(), "a full batch may not be the last");
        assert!(recheck_step(&conn, 2, again).unwrap());
        assert!(recheck_progress(&conn).unwrap().is_none());
        assert_eq!(conn.query_row("SELECT checked, requeued FROM attachment_recheck", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))).unwrap(), (6, 2));
        // The empty one and the given-up one are back in the queue, with a fresh
        // count of tries; the one with text and the one still to do stay.
        assert_eq!([1, 2, 3, 4, 5, 6].map(|u| state(&conn, u)), [0, 1, 0, 1, 0, FAILED]);
        assert_eq!(conn.query_row("SELECT attachment_attempts FROM messages WHERE uid = 3", [], |r| r.get::<_, i64>(0)).unwrap(), 0);
        let mut queued: Vec<u32> = pending(&conn, 10, i64::MAX).unwrap().into_iter().map(|(_, u)| u).collect();
        queued.sort();
        assert_eq!(queued, [1, 3, 5, 6]);

        // Idempotent: the same key again queues nothing more.
        mark_done(&conn, "INBOX", 1, 0).unwrap();
        assert!(!start_recheck(&conn, "ocr", "plain").unwrap());
        assert!(recheck_step(&conn, 100, again).unwrap());
        assert_eq!(state(&conn, 1), 1);

        // A rebuild reads everything again anyway: the re-check stops.
        assert!(start_recheck(&conn, "ocr+gen1", "plain").unwrap());
        reset_all(&conn).unwrap();
        assert!(recheck_progress(&conn).unwrap().is_none());
        assert!(!start_recheck(&conn, "ocr+gen1", "plain").unwrap());
    }

    #[test]
    fn fewer_languages_read_nothing_again() {
        let conn = open_test_db();
        insert(&conn, "INBOX", 1, true, true);
        mark_done(&conn, "INBOX", 1, 0).unwrap();
        assert!(start_recheck(&conn, "langs=eng+swe", "plain").unwrap());
        assert!(recheck_step(&conn, 10, |_| false).unwrap());
        let fewer = |known: &str| known == "langs=eng+swe";
        assert!(!start_recheck_unless(&conn, "langs=eng", "plain", fewer).unwrap(), "a language dropped: no re-check");
        assert_eq!(state(&conn, 1), 1);
        // Recorded as read with English only: adding Swedish back reads again.
        assert!(start_recheck_unless(&conn, "langs=eng+swe", "plain", |_| false).unwrap());
    }

    #[test]
    fn a_new_type_reads_only_messages_with_it_again() {
        let conn = open_test_db();
        for uid in 1..=4 {
            insert(&conn, "INBOX", uid, true, true);
            mark_done(&conn, "INBOX", uid, 0).unwrap();
        }
        let list = |uid: u32, json: &str| {
            conn.execute("UPDATE messages SET attachments_json = ?1 WHERE uid = ?2", params![json, uid]).unwrap();
        };
        list(1, r#"[{"filename":"IMG_0001.HEIC","content_type":"image/heic","size":900000}]"#);
        list(2, r#"[{"filename":"photo.jpg","content_type":"image/jpeg","size":900000}]"#);
        list(3, r#"[{"filename":"tiny.heic","content_type":"application/octet-stream","size":10}]"#);
        insert(&conn, "Trash", 5, true, true);
        mark_done(&conn, "Trash", 5, 0).unwrap();
        conn.execute("UPDATE messages SET attachments_json = '[{\"filename\":\"a.heic\"}]' WHERE folder = 'Trash'", []).unwrap();
        assert!(start_recheck(&conn, "k", "plain").unwrap());
        assert!(recheck_step(&conn, 10, |_| false).unwrap());
        assert_eq!(recorded_extractor(&conn).unwrap().as_deref(), Some("k"));
        // Only the lists that match and that `wants` takes (not the tiny one).
        let queued = requeue_for_key(&conn, "k;heic=1", &["%heic%", "%heif%"], |json| !json.contains("tiny")).unwrap();
        assert_eq!(queued, 1);
        assert_eq!((state(&conn, 1), state(&conn, 2), state(&conn, 3), state(&conn, 4), state(&conn, 5)), (0, 1, 1, 1, 1));
        // The new key is recorded, and no full re-check follows.
        assert!(!start_recheck(&conn, "k;heic=1", "plain").unwrap());
    }

    #[test]
    fn recheck_of_a_database_from_before_starts_when_ocr_is_on() {
        let conn = open_test_db();
        insert(&conn, "INBOX", 1, true, true);
        mark_done(&conn, "INBOX", 1, 0).unwrap();
        // Upgraded and OCR switched on at once: no key recorded yet.
        assert!(start_recheck(&conn, "ocr", "plain").unwrap());
        assert!(recheck_step(&conn, 10, |_| true).unwrap());
        assert_eq!(state(&conn, 1), 0);
    }

    #[test]
    fn backoff_grows() {
        assert_eq!(backoff_secs(1), 900);
        assert_eq!(backoff_secs(2), 3600);
        assert_eq!(backoff_secs(3), 14400);
    }

    #[test]
    fn completeness() {
        let conn = open_test_db();
        assert!(index_complete(&conn, true).unwrap());
        insert(&conn, "INBOX", 1, true, false);
        assert!(!index_complete(&conn, false).unwrap(), "a body still to fetch");
        conn.execute("UPDATE messages SET indexed = 1", []).unwrap();
        assert!(index_complete(&conn, false).unwrap());
        assert!(!index_complete(&conn, true).unwrap(), "an attachment still to read");
        mark_done(&conn, "INBOX", 1, 1).unwrap();
        assert!(index_complete(&conn, true).unwrap());
        // Junk and trash are not searched, so they do not count.
        insert(&conn, "Junk", 2, true, false);
        assert!(index_complete(&conn, true).unwrap());
    }

    #[test]
    fn backlog_query_uses_its_partial_index() {
        let conn = open_test_db();
        let plan: Vec<String> = conn
            .prepare(&format!(
                "EXPLAIN QUERY PLAN SELECT folder, uid FROM messages
                 WHERE has_attachments = 1 AND indexed = 1 AND attachment_state IN (0, 2)
                   AND (attachment_state = 0 OR attachment_retry_at <= 5) AND {}
                 ORDER BY date_epoch DESC LIMIT 20",
                crate::folder_kind::sql_not_excluded(&conn, "folder")
            ))
            .unwrap()
            .query_map([], |r| r.get::<_, String>(3))
            .unwrap()
            .map(|r| r.unwrap())
            .collect();
        assert!(plan.iter().any(|p| p.contains("idx_messages_attachments_pending")), "{plan:?}");
    }
}

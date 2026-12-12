//! Snoozed messages (table `snoozed_messages`, V048). See `crate::snooze`.

use rusqlite::{Connection, params};

/// One snoozed message.
#[derive(Debug, Clone, PartialEq)]
pub struct Snooze {
    pub message_id: String,
    pub snoozed_folder: String,
    pub original_folder: String,
    /// Unix seconds (UTC).
    pub wake_at: i64,
    pub subject: String,
    pub group_id: String,
}

/// A message of a conversation in a folder, as the cache has it.
#[derive(Debug, Clone)]
pub struct Member {
    pub uid: u32,
    pub message_id: Option<String>,
    pub subject: String,
}

fn row_to_snooze(r: &rusqlite::Row<'_>) -> rusqlite::Result<Snooze> {
    Ok(Snooze {
        message_id: r.get(0)?,
        snoozed_folder: r.get(1)?,
        original_folder: r.get(2)?,
        wake_at: r.get(3)?,
        subject: r.get(4)?,
        group_id: r.get(5)?,
    })
}

const COLS: &str = "message_id, snoozed_folder, original_folder, wake_at, subject, group_id";

/// Record snoozes (a message snoozed again gets the new time).
pub fn add(conn: &Connection, snoozes: &[Snooze], now: i64) -> Result<(), String> {
    let tx = crate::db::write_tx(conn).map_err(|e| format!("Transaction error: {e}"))?;
    for s in snoozes {
        tx.execute(
            "INSERT OR REPLACE INTO snoozed_messages
                (message_id, snoozed_folder, original_folder, wake_at, subject, group_id, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![s.message_id, s.snoozed_folder, s.original_folder, s.wake_at, s.subject, s.group_id, now],
        )
        .map_err(|e| format!("Failed to save snooze: {e}"))?;
    }
    tx.commit().map_err(|e| format!("Transaction commit error: {e}"))
}

/// Snoozes whose time has come (`wake_at <= now`), oldest first.
pub fn due(conn: &Connection, now: i64) -> Result<Vec<Snooze>, String> {
    let mut stmt = conn
        .prepare(&format!("SELECT {COLS} FROM snoozed_messages WHERE wake_at <= ?1 ORDER BY wake_at, group_id"))
        .map_err(|e| format!("Failed to prepare due snoozes: {e}"))?;
    let rows = stmt
        .query_map(params![now], row_to_snooze)
        .map_err(|e| format!("Failed to query due snoozes: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| format!("Failed to read snooze: {e}"))
}

/// Whether anything is snoozed (due or not).
pub fn has_pending(conn: &Connection) -> bool {
    conn.query_row("SELECT EXISTS(SELECT 1 FROM snoozed_messages)", [], |r| r.get(0))
        .unwrap_or(false)
}

/// Whether a snooze is due.
pub fn has_due(conn: &Connection, now: i64) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM snoozed_messages WHERE wake_at <= ?1)",
        params![now],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

/// All snoozes, with each message's UID in the Snoozed folder when the cache
/// has it (for the list's "until …" labels).
pub fn list(conn: &Connection) -> Result<Vec<(Snooze, Option<u32>)>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT s.message_id, s.snoozed_folder, s.original_folder, s.wake_at, s.subject, s.group_id,
                    (SELECT m.uid FROM messages m
                      WHERE m.folder = s.snoozed_folder AND m.message_id = s.message_id
                      ORDER BY m.uid DESC LIMIT 1)
             FROM snoozed_messages s
             ORDER BY s.wake_at",
        )
        .map_err(|e| format!("Failed to prepare snooze list: {e}"))?;
    let rows = stmt
        .query_map([], |r| Ok((row_to_snooze(r)?, r.get::<_, Option<u32>>(6)?)))
        .map_err(|e| format!("Failed to query snoozes: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| format!("Failed to read snooze: {e}"))
}

/// Forget these snoozes (woken, or the messages are gone).
pub fn remove(conn: &Connection, snoozed_folder: &str, message_ids: &[String]) -> Result<usize, String> {
    let mut n = 0;
    for mid in message_ids {
        n += conn
            .execute(
                "DELETE FROM snoozed_messages WHERE snoozed_folder = ?1 AND message_id = ?2",
                params![snoozed_folder, mid],
            )
            .map_err(|e| format!("Failed to remove snooze: {e}"))?;
    }
    Ok(n)
}

/// Message-IDs of these cached messages in `folder`.
fn message_ids_of(conn: &Connection, folder: &str, uids: &[u32]) -> Result<Vec<String>, String> {
    let mut stmt = conn
        .prepare_cached("SELECT message_id FROM messages WHERE folder = ?1 AND uid = ?2 AND message_id IS NOT NULL")
        .map_err(|e| format!("Failed to prepare message id lookup: {e}"))?;
    let mut out = Vec::new();
    for uid in uids {
        let mut rows = stmt.query(params![folder, uid]).map_err(|e| format!("Failed to look up message id: {e}"))?;
        while let Some(row) = rows.next().map_err(|e| format!("Failed to read message id: {e}"))? {
            out.push(row.get::<_, String>(0).map_err(|e| format!("Failed to read message id: {e}"))?);
        }
    }
    Ok(out)
}

/// Messages moved (or deleted) out of `folder` by hand: if it is a Snoozed
/// folder, their snoozes are cancelled. Call before the cache rows go.
pub fn cancel_for_uids(conn: &Connection, folder: &str, uids: &[u32]) -> Result<usize, String> {
    let any: bool = conn
        .query_row(
            "SELECT EXISTS(SELECT 1 FROM snoozed_messages WHERE snoozed_folder = ?1)",
            params![folder],
            |r| r.get(0),
        )
        .map_err(|e| format!("Failed to check snoozes: {e}"))?;
    if !any {
        return Ok(0);
    }
    let ids = message_ids_of(conn, folder, uids)?;
    remove(conn, folder, &ids)
}

/// Make these snoozes due now (Unsnooze). Returns the Message-IDs found.
pub fn wake_now(conn: &Connection, snoozed_folder: &str, message_ids: &[String]) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    for mid in message_ids {
        let n = conn
            .execute(
                "UPDATE snoozed_messages SET wake_at = 0 WHERE snoozed_folder = ?1 AND message_id = ?2",
                params![snoozed_folder, mid],
            )
            .map_err(|e| format!("Failed to update snooze: {e}"))?;
        if n > 0 {
            found.push(mid.clone());
        }
    }
    Ok(found)
}

/// Existing snoozes of these messages (by Message-ID) in a Snoozed folder.
pub fn get_many(conn: &Connection, snoozed_folder: &str, message_ids: &[String]) -> Result<Vec<Snooze>, String> {
    let mut stmt = conn
        .prepare_cached(&format!(
            "SELECT {COLS} FROM snoozed_messages WHERE snoozed_folder = ?1 AND message_id = ?2"
        ))
        .map_err(|e| format!("Failed to prepare snooze lookup: {e}"))?;
    let mut out = Vec::new();
    for mid in message_ids {
        let mut rows = stmt
            .query_map(params![snoozed_folder, mid], row_to_snooze)
            .map_err(|e| format!("Failed to look up snooze: {e}"))?;
        if let Some(row) = rows.next() {
            out.push(row.map_err(|e| format!("Failed to read snooze: {e}"))?);
        }
    }
    Ok(out)
}

/// Every message of the conversation `uid` belongs to, in `folder` (the list
/// shows one row per conversation), newest first.
pub fn conversation(conn: &Connection, folder: &str, uid: u32) -> Result<Vec<Member>, String> {
    let mut stmt = conn
        .prepare_cached(
            "SELECT uid, message_id, subject FROM messages
             WHERE folder = ?1 AND COALESCE(thread_id, CAST(uid AS TEXT)) =
                   (SELECT COALESCE(thread_id, CAST(uid AS TEXT)) FROM messages WHERE folder = ?1 AND uid = ?2)
             ORDER BY date_epoch DESC, uid DESC",
        )
        .map_err(|e| format!("Failed to prepare conversation lookup: {e}"))?;
    let rows = stmt
        .query_map(params![folder, uid], |r| {
            Ok(Member { uid: r.get(0)?, message_id: r.get(1)?, subject: r.get(2)? })
        })
        .map_err(|e| format!("Failed to query conversation: {e}"))?;
    let members = rows.collect::<Result<Vec<_>, _>>().map_err(|e| format!("Failed to read conversation: {e}"))?;
    Ok(members.into_iter().map(|mut m| {
        m.message_id = m.message_id.filter(|id| !id.trim().is_empty());
        m
    }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::messages::{UpsertMessageParams, upsert_message};

    fn snooze(mid: &str, wake_at: i64) -> Snooze {
        Snooze {
            message_id: mid.to_string(),
            snoozed_folder: "Snoozed".to_string(),
            original_folder: "INBOX".to_string(),
            wake_at,
            subject: format!("Subject {mid}"),
            group_id: format!("g-{mid}"),
        }
    }

    fn cache_reply(conn: &Connection, folder: &str, uid: u32, mid: &str, in_reply_to: Option<&str>, epoch: i64) {
        crate::db::folders::insert_folder_if_new(conn, folder, Some("/"), "").unwrap();
        upsert_message(conn, folder, uid, UpsertMessageParams {
            message_id: Some(mid),
            in_reply_to,
            references_header: in_reply_to,
            subject: "s",
            from_address: "a@example.com",
            from_name: "A",
            to_json: "[]",
            cc_json: "[]",
            date: "2026-12-01T10:00:00Z",
            date_epoch: epoch,
            flags_csv: "\\Seen",
            size: 1,
            has_attachments: false,
            snippet: "",
            reaction: None,
        })
        .unwrap();
    }

    fn cache(conn: &Connection, folder: &str, uid: u32, mid: &str) {
        cache_reply(conn, folder, uid, mid, None, 1_764_583_200);
    }

    #[test]
    fn conversation_takes_the_whole_thread_in_that_folder() {
        let conn = crate::db::pool::open_test_db();
        cache_reply(&conn, "INBOX", 1, "<root@x>", None, 100);
        cache_reply(&conn, "INBOX", 2, "<re@x>", Some("<root@x>"), 200);
        cache_reply(&conn, "INBOX", 3, "<other@x>", None, 300);
        cache_reply(&conn, "Archive", 9, "<re2@x>", Some("<root@x>"), 400);
        let uids: Vec<u32> = conversation(&conn, "INBOX", 2).unwrap().iter().map(|m| m.uid).collect();
        assert_eq!(uids, vec![2, 1]);
    }

    #[test]
    fn due_selects_only_snoozes_whose_time_has_come() {
        let conn = crate::db::pool::open_test_db();
        add(&conn, &[snooze("<a@x>", 100), snooze("<b@x>", 200), snooze("<c@x>", 300)], 50).unwrap();

        assert!(due(&conn, 99).unwrap().is_empty());
        assert!(!has_due(&conn, 99));
        let due_now: Vec<String> = due(&conn, 200).unwrap().into_iter().map(|s| s.message_id).collect();
        assert_eq!(due_now, vec!["<a@x>", "<b@x>"]);
        assert!(has_due(&conn, 200));
        assert!(has_pending(&conn));

        remove(&conn, "Snoozed", &["<a@x>".to_string(), "<b@x>".to_string()]).unwrap();
        assert!(due(&conn, 250).unwrap().is_empty());
        assert!(has_pending(&conn));
    }

    #[test]
    fn snoozing_again_replaces_the_time() {
        let conn = crate::db::pool::open_test_db();
        add(&conn, &[snooze("<a@x>", 100)], 50).unwrap();
        add(&conn, &[snooze("<a@x>", 900)], 60).unwrap();
        assert!(due(&conn, 500).unwrap().is_empty());
        assert_eq!(due(&conn, 900).unwrap().len(), 1);
    }

    #[test]
    fn moving_out_of_snoozed_by_hand_cancels() {
        let conn = crate::db::pool::open_test_db();
        cache(&conn, "Snoozed", 7, "<a@x>");
        cache(&conn, "Snoozed", 8, "<b@x>");
        add(&conn, &[snooze("<a@x>", 100), snooze("<b@x>", 100)], 50).unwrap();

        // A move out of another folder leaves the snoozes alone.
        cache(&conn, "INBOX", 7, "<a@x>");
        assert_eq!(cancel_for_uids(&conn, "INBOX", &[7]).unwrap(), 0);

        assert_eq!(cancel_for_uids(&conn, "Snoozed", &[7]).unwrap(), 1);
        let left: Vec<String> = due(&conn, 100).unwrap().into_iter().map(|s| s.message_id).collect();
        assert_eq!(left, vec!["<b@x>"]);
    }

    #[test]
    fn unsnooze_makes_it_due_now() {
        let conn = crate::db::pool::open_test_db();
        add(&conn, &[snooze("<a@x>", 10_000), snooze("<b@x>", 10_000)], 50).unwrap();
        let found = wake_now(&conn, "Snoozed", &["<a@x>".to_string(), "<zz@x>".to_string()]).unwrap();
        assert_eq!(found, vec!["<a@x>"]);
        let due_now: Vec<String> = due(&conn, 60).unwrap().into_iter().map(|s| s.message_id).collect();
        assert_eq!(due_now, vec!["<a@x>"]);
    }

    #[test]
    fn list_finds_the_uid_in_the_snoozed_folder() {
        let conn = crate::db::pool::open_test_db();
        cache(&conn, "Snoozed", 42, "<a@x>");
        add(&conn, &[snooze("<a@x>", 100), snooze("<b@x>", 200)], 50).unwrap();
        let rows = list(&conn).unwrap();
        assert_eq!(rows[0].1, Some(42));
        assert_eq!(rows[1].1, None);
    }
}

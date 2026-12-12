//! Muted conversations (table `muted_threads`, V129). See `crate::mute`.

use rusqlite::{Connection, OptionalExtension, params};

/// The most ids of a message's References looked at (a long thread's chain
/// is the same conversation all the way down).
const MAX_REFERENCES: usize = 50;

/// One muted conversation.
#[derive(Debug, Clone, PartialEq)]
pub struct MutedThread {
    pub thread_id: String,
    pub subject: String,
    /// Unix seconds (UTC).
    pub created_at: i64,
}

/// Mute a conversation (muting it again keeps the first time).
pub fn mute(conn: &Connection, thread_id: &str, subject: &str, now: i64) -> Result<(), String> {
    conn.execute(
        "INSERT OR IGNORE INTO muted_threads (thread_id, subject, created_at) VALUES (?1, ?2, ?3)",
        params![thread_id, subject, now],
    )
    .map_err(|e| format!("Failed to mute: {e}"))?;
    Ok(())
}

/// Unmute conversations. Returns how many were muted.
pub fn unmute(conn: &Connection, thread_ids: &[String]) -> Result<usize, String> {
    let mut n = 0;
    for id in thread_ids {
        n += conn
            .execute("DELETE FROM muted_threads WHERE thread_id = ?1", params![id])
            .map_err(|e| format!("Failed to unmute: {e}"))?;
    }
    Ok(n)
}

/// Whether anything is muted.
pub fn has_any(conn: &Connection) -> bool {
    conn.query_row("SELECT EXISTS(SELECT 1 FROM muted_threads)", [], |r| r.get(0))
        .unwrap_or(false)
}

/// Every muted conversation, newest first.
pub fn list(conn: &Connection) -> Result<Vec<MutedThread>, String> {
    let mut stmt = conn
        .prepare("SELECT thread_id, subject, created_at FROM muted_threads ORDER BY created_at DESC, thread_id")
        .map_err(|e| format!("Failed to prepare muted list: {e}"))?;
    let rows = stmt
        .query_map([], |r| Ok(MutedThread { thread_id: r.get(0)?, subject: r.get(1)?, created_at: r.get(2)? }))
        .map_err(|e| format!("Failed to query muted: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| format!("Failed to read muted: {e}"))
}

/// The cached messages of muted conversations, as (thread_id, folder, uid),
/// at most `limit` (for the list's "Muted" labels and the menus).
pub fn muted_messages(conn: &Connection, limit: u32) -> Result<Vec<(String, String, u32)>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT m.thread_id, m.folder, m.uid FROM messages m
             JOIN muted_threads t ON t.thread_id = m.thread_id
             ORDER BY m.date_epoch DESC LIMIT ?1",
        )
        .map_err(|e| format!("Failed to prepare muted messages: {e}"))?;
    let rows = stmt
        .query_map(params![limit], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .map_err(|e| format!("Failed to query muted messages: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| format!("Failed to read muted messages: {e}"))
}

/// The conversation of a cached message: its thread key and subject. None
/// when the message is not cached or has no ids at all (it cannot be told
/// apart from other mail, so it cannot be muted).
pub fn thread_of(conn: &Connection, folder: &str, uid: u32) -> Result<Option<(String, String)>, String> {
    conn.query_row(
        "SELECT thread_id, subject FROM messages WHERE folder = ?1 AND uid = ?2",
        params![folder, uid],
        |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?)),
    )
    .optional()
    .map(|row| row.and_then(|(t, s)| t.filter(|t| !t.trim().is_empty()).map(|t| (t, s))))
    .map_err(|e| format!("Failed to look up the conversation: {e}"))
}

/// The ids a new message names its conversation by: its thread key (as
/// `messages.thread_id`), In-Reply-To and the References chain.
fn candidates(message_id: Option<&str>, in_reply_to: Option<&str>, references: Option<&str>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |id: &str| {
        let id = id.trim();
        if !id.is_empty() && !out.iter().any(|o| o == id) {
            out.push(id.to_string());
        }
    };
    if let Some(t) = crate::db::messages::compute_thread_id(message_id, in_reply_to, references) {
        push(&t);
    }
    if let Some(irt) = in_reply_to {
        push(irt);
    }
    for r in references.unwrap_or("").split_whitespace().take(MAX_REFERENCES) {
        push(r);
    }
    out
}

/// How far the server's clock (a message's arrival time) may be behind
/// Rave's (when the conversation was muted), in seconds.
const CLOCK_SKEW: i64 = 120;

/// Whether a message belongs to a muted conversation: its thread key, a
/// message it answers or names in References is muted, or one of those is a
/// cached message of a muted conversation (a reply whose References lost the
/// first id still finds it through the message it answers).
///
/// With `arrived` (when the message arrived on the server, Unix seconds),
/// only a conversation muted before then counts: mail that was there before
/// the mute and comes into the inbox again (moved back by hand, back from
/// snooze, Undo) is no new reply.
pub fn is_muted(conn: &Connection, message_id: Option<&str>, in_reply_to: Option<&str>, references: Option<&str>, arrived: Option<i64>) -> bool {
    let ids = candidates(message_id, in_reply_to, references);
    if ids.is_empty() {
        return false;
    }
    let Ok(mut direct) = conn.prepare_cached("SELECT created_at FROM muted_threads WHERE thread_id = ?1") else {
        return false;
    };
    let Ok(mut through) = conn.prepare_cached(
        "SELECT MIN(t.created_at) FROM messages m JOIN muted_threads t ON t.thread_id = m.thread_id WHERE m.message_id = ?1",
    ) else {
        return false;
    };
    let counts = |muted_at: Option<i64>| match (muted_at, arrived) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(at), Some(arrived)) => arrived >= at - CLOCK_SKEW,
    };
    ids.iter().any(|id| {
        counts(direct.query_row(params![id], |r| r.get::<_, i64>(0)).optional().ok().flatten())
            || counts(through.query_row(params![id], |r| r.get::<_, Option<i64>>(0)).ok().flatten())
    })
}

/// Whether a message with this Message-ID is cached in a folder other than
/// `folder`: a message moved here (by another mail app, before the cache
/// dropped its old row), not a new arrival.
pub fn cached_elsewhere(conn: &Connection, folder: &str, message_id: Option<&str>) -> bool {
    let Some(mid) = message_id.map(str::trim).filter(|m| !m.is_empty()) else { return false };
    conn.prepare_cached("SELECT EXISTS(SELECT 1 FROM messages WHERE message_id = ?1 AND folder <> ?2)")
        .and_then(|mut stmt| stmt.query_row(params![mid, folder], |r| r.get::<_, bool>(0)))
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::messages::{UpsertMessageParams, upsert_message};

    fn cache(conn: &Connection, folder: &str, uid: u32, mid: &str, irt: Option<&str>, refs: Option<&str>) {
        crate::db::folders::insert_folder_if_new(conn, folder, Some("/"), "").unwrap();
        upsert_message(conn, folder, uid, UpsertMessageParams {
            message_id: Some(mid),
            in_reply_to: irt,
            references_header: refs,
            subject: "Plans",
            from_address: "bob@example.com",
            from_name: "Bob",
            to_json: "[]",
            cc_json: "[]",
            date: "",
            date_epoch: uid as i64,
            flags_csv: "",
            size: 1,
            has_attachments: false,
            snippet: "",
            reaction: None,
        })
        .unwrap();
    }

    #[test]
    fn a_reply_in_a_muted_conversation_is_muted() {
        let conn = crate::db::pool::open_test_db();
        cache(&conn, "INBOX", 1, "<root@example.com>", None, None);
        cache(&conn, "INBOX", 2, "<re1@example.com>", Some("<root@example.com>"), Some("<root@example.com>"));
        let (thread, subject) = thread_of(&conn, "INBOX", 2).unwrap().unwrap();
        assert_eq!((thread.as_str(), subject.as_str()), ("<root@example.com>", "Plans"));
        assert!(!is_muted(&conn, Some("<re2@example.com>"), Some("<re1@example.com>"), Some("<root@example.com> <re1@example.com>"), None));

        mute(&conn, &thread, &subject, 100).unwrap();
        assert!(has_any(&conn));
        // Full References.
        assert!(is_muted(&conn, Some("<re2@example.com>"), Some("<re1@example.com>"), Some("<root@example.com> <re1@example.com>"), None));
        // A client that kept only In-Reply-To.
        assert!(is_muted(&conn, Some("<re3@example.com>"), Some("<re1@example.com>"), None, None));
        // Other mail is not.
        assert!(!is_muted(&conn, Some("<new@example.com>"), None, None, None));
        assert!(!is_muted(&conn, None, None, None, None));

        let msgs = muted_messages(&conn, 10).unwrap();
        assert_eq!(msgs.len(), 2);
        assert_eq!(list(&conn).unwrap()[0].thread_id, "<root@example.com>");

        assert_eq!(unmute(&conn, std::slice::from_ref(&thread)).unwrap(), 1);
        assert!(!is_muted(&conn, Some("<re2@example.com>"), Some("<re1@example.com>"), Some("<root@example.com>"), None));
        assert!(!has_any(&conn));
    }

    #[test]
    fn only_mail_that_arrived_after_the_mute_counts_when_the_arrival_is_known() {
        let conn = crate::db::pool::open_test_db();
        cache(&conn, "INBOX", 1, "<root@example.com>", None, None);
        cache(&conn, "Archive", 2, "<re1@example.com>", Some("<root@example.com>"), Some("<root@example.com>"));
        mute(&conn, "<root@example.com>", "Plans", 10_000).unwrap();
        let reply = |arrived| is_muted(&conn, Some("<re1@example.com>"), Some("<root@example.com>"), Some("<root@example.com>"), arrived);
        // A reply that was there before the mute, moved back into the inbox.
        assert!(!reply(Some(5_000)));
        // The root itself (through its own cached row), from before.
        assert!(!is_muted(&conn, Some("<root@example.com>"), None, None, Some(9_000)));
        // A new reply; and one within the clock skew.
        assert!(reply(Some(10_500)));
        assert!(reply(Some(10_000 - 60)));
        // Unknown arrival: the conversation alone decides.
        assert!(reply(None));
    }

    #[test]
    fn a_message_id_cached_in_another_folder_was_moved_here() {
        let conn = crate::db::pool::open_test_db();
        cache(&conn, "Archive", 2, "<re1@example.com>", None, None);
        assert!(cached_elsewhere(&conn, "INBOX", Some("<re1@example.com>")));
        assert!(!cached_elsewhere(&conn, "Archive", Some("<re1@example.com>")));
        assert!(!cached_elsewhere(&conn, "INBOX", Some("<other@example.com>")));
        assert!(!cached_elsewhere(&conn, "INBOX", None));
    }

    #[test]
    fn muting_again_keeps_the_first_time() {
        let conn = crate::db::pool::open_test_db();
        mute(&conn, "<a@example.com>", "A", 10).unwrap();
        mute(&conn, "<a@example.com>", "A", 20).unwrap();
        assert_eq!(list(&conn).unwrap(), vec![MutedThread { thread_id: "<a@example.com>".into(), subject: "A".into(), created_at: 10 }]);
    }

    #[test]
    fn a_message_without_ids_cannot_be_muted() {
        let conn = crate::db::pool::open_test_db();
        crate::db::folders::insert_folder_if_new(&conn, "INBOX", Some("/"), "").unwrap();
        upsert_message(&conn, "INBOX", 5, UpsertMessageParams {
            message_id: None, in_reply_to: None, references_header: None, subject: "x", from_address: "a@example.com", from_name: "",
            to_json: "[]", cc_json: "[]", date: "", date_epoch: 1, flags_csv: "", size: 1, has_attachments: false, snippet: "", reaction: None,
        })
        .unwrap();
        assert_eq!(thread_of(&conn, "INBOX", 5).unwrap(), None);
        assert_eq!(thread_of(&conn, "INBOX", 6).unwrap(), None);
    }
}

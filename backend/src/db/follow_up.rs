//! Follow-up reminders (table `follow_ups`, V129). See `crate::follow_up`.

use rusqlite::{Connection, OptionalExtension, params};

/// A day in seconds.
pub const DAY: i64 = 24 * 60 * 60;

/// How long a message brought back keeps its note (the row) when nothing
/// else ends it: a reply, Dismiss, or the message gone.
const RETURNED_KEEP: i64 = 30 * DAY;

/// One follow-up reminder.
#[derive(Debug, Clone, PartialEq)]
pub struct FollowUp {
    pub id: String,
    /// The sent message; None while it waits in the Outbox.
    pub message_id: Option<String>,
    pub outbox_id: Option<String>,
    pub thread_id: Option<String>,
    pub subject: String,
    pub days: i64,
    pub sent_at: Option<i64>,
    pub remind_at: Option<i64>,
    pub returned_at: Option<i64>,
}

const COLS: &str = "id, message_id, outbox_id, thread_id, subject, days, sent_at, remind_at, returned_at";

fn row(r: &rusqlite::Row<'_>) -> rusqlite::Result<FollowUp> {
    Ok(FollowUp {
        id: r.get(0)?,
        message_id: r.get(1)?,
        outbox_id: r.get(2)?,
        thread_id: r.get(3)?,
        subject: r.get(4)?,
        days: r.get(5)?,
        sent_at: r.get(6)?,
        remind_at: r.get(7)?,
        returned_at: r.get(8)?,
    })
}

fn query(conn: &Connection, sql: &str, p: impl rusqlite::Params) -> Result<Vec<FollowUp>, String> {
    let mut stmt = conn.prepare(sql).map_err(|e| format!("Failed to prepare follow-ups: {e}"))?;
    let rows = stmt.query_map(p, row).map_err(|e| format!("Failed to query follow-ups: {e}"))?;
    rows.collect::<Result<Vec<_>, _>>().map_err(|e| format!("Failed to read follow-up: {e}"))
}

/// A reminder for a message already sent ([`add_sent`]).
pub struct SentFollowUp<'a> {
    pub message_id: &'a str,
    pub thread_id: Option<&'a str>,
    pub subject: &'a str,
    pub days: i64,
    /// Replies count from here.
    pub sent_at: i64,
    pub remind_at: i64,
}

/// A reminder for a message already sent: remind at `remind_at` unless a
/// reply after `sent_at` arrives. Replaces one the message had.
pub fn add_sent(conn: &Connection, f: &SentFollowUp<'_>, now: i64) -> Result<FollowUp, String> {
    let SentFollowUp { message_id, thread_id, subject, days, sent_at, remind_at } = *f;
    crate::db::write_atomic(conn, |c| {
        c.execute("DELETE FROM follow_ups WHERE message_id = ?1", params![message_id])
            .map_err(|e| format!("Failed to replace follow-up: {e}"))?;
        let id = uuid::Uuid::new_v4().to_string();
        c.execute(
            "INSERT INTO follow_ups (id, message_id, thread_id, subject, days, sent_at, remind_at, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![id, message_id, thread_id, subject, days, sent_at, remind_at, now],
        )
        .map_err(|e| format!("Failed to save follow-up: {e}"))?;
        get(c, &id)?.ok_or_else(|| "Follow-up not saved".to_string())
    })
}

/// A reminder chosen in Compose for a message queued in the Outbox; it
/// starts when the message goes ([`attach_sent`]).
pub fn add_queued(conn: &Connection, outbox_id: &str, subject: &str, days: i64, now: i64) -> Result<(), String> {
    conn.execute(
        "INSERT INTO follow_ups (id, outbox_id, subject, days, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![uuid::Uuid::new_v4().to_string(), outbox_id, subject, days, now],
    )
    .map_err(|e| format!("Failed to save follow-up: {e}"))?;
    Ok(())
}

/// The queued message went: its reminder counts from now.
pub fn attach_sent(conn: &Connection, outbox_id: &str, message_id: &str, thread_id: Option<&str>, sent_at: i64) -> Result<usize, String> {
    crate::db::write_atomic(conn, |c| {
        let waiting: bool = c
            .query_row("SELECT EXISTS(SELECT 1 FROM follow_ups WHERE outbox_id = ?1 AND message_id IS NULL)", params![outbox_id], |r| r.get(0))
            .map_err(|e| format!("Failed to look up follow-up: {e}"))?;
        if !waiting {
            return Ok(0);
        }
        c.execute("DELETE FROM follow_ups WHERE message_id = ?1", params![message_id])
            .map_err(|e| format!("Failed to replace follow-up: {e}"))?;
        c.execute(
            "UPDATE follow_ups SET message_id = ?2, thread_id = ?3, sent_at = ?4, remind_at = ?4 + days * ?5, outbox_id = NULL
             WHERE outbox_id = ?1 AND message_id IS NULL",
            params![outbox_id, message_id, thread_id, sent_at, DAY],
        )
        .map_err(|e| format!("Failed to start follow-up: {e}"))
    })
}

/// Forget reminders of Outbox entries that are gone without being sent
/// (cancelled with Undo, deleted, or failed and removed).
pub fn drop_orphans(conn: &Connection) -> Result<usize, String> {
    conn.execute(
        "DELETE FROM follow_ups WHERE message_id IS NULL
           AND (outbox_id IS NULL OR outbox_id NOT IN (SELECT id FROM outbox))",
        [],
    )
    .map_err(|e| format!("Failed to drop follow-ups: {e}"))
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<FollowUp>, String> {
    conn.query_row(&format!("SELECT {COLS} FROM follow_ups WHERE id = ?1"), params![id], row)
        .optional()
        .map_err(|e| format!("Failed to read follow-up: {e}"))
}

/// Every reminder of a sent message (waiting or brought back), soonest first.
pub fn list(conn: &Connection) -> Result<Vec<FollowUp>, String> {
    query(conn, &format!("SELECT {COLS} FROM follow_ups WHERE message_id IS NOT NULL ORDER BY remind_at, id"), [])
}

/// Whether a reminder is waiting for its time (the background watch keeps
/// the mailbox watched for it, as for snoozes).
pub fn has_pending(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM follow_ups WHERE returned_at IS NULL AND remind_at IS NOT NULL)",
        [],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

/// Whether a reminder's time has come.
pub fn has_due(conn: &Connection, now: i64) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM follow_ups WHERE returned_at IS NULL AND remind_at IS NOT NULL AND remind_at <= ?1)",
        params![now],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

/// Reminders whose time has come, oldest first.
pub fn due(conn: &Connection, now: i64) -> Result<Vec<FollowUp>, String> {
    query(
        conn,
        &format!("SELECT {COLS} FROM follow_ups WHERE returned_at IS NULL AND remind_at IS NOT NULL AND remind_at <= ?1 ORDER BY remind_at"),
        params![now],
    )
}

/// The user's own addresses, lowercase: the login and every identity's.
pub fn own_addresses(conn: &Connection, login: &str) -> Vec<String> {
    let mut own = vec![login.trim().to_lowercase()];
    for i in crate::db::identities::list_identities(conn).unwrap_or_default() {
        let e = i.email.trim().to_lowercase();
        if !e.is_empty() && !own.contains(&e) {
            own.push(e);
        }
    }
    own
}

/// Whether someone else wrote in the conversation after the message was
/// sent: a cached message that answers it or shares its conversation, newer
/// than it, from none of `own` (lowercase).
pub fn replied(conn: &Connection, f: &FollowUp, own: &[String]) -> bool {
    let Some(mid) = f.message_id.as_deref() else { return false };
    let own = serde_json::to_string(own).unwrap_or_else(|_| "[]".to_string());
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM messages
           WHERE (in_reply_to = ?1 OR thread_id = ?1 OR (?2 IS NOT NULL AND thread_id = ?2))
             AND COALESCE(message_id, '') <> ?1
             AND date_epoch > ?3
             AND lower(from_address) NOT IN (SELECT value FROM json_each(?4)))",
        params![mid, f.thread_id, f.sent_at.unwrap_or(0), own],
        |r| r.get(0),
    )
    .unwrap_or(false)
}

/// A reply ends the reminder (and a note already shown): drop those whose
/// conversation got one. Returns how many.
pub fn cancel_replied(conn: &Connection, own: &[String]) -> Result<usize, String> {
    let all = list(conn)?;
    let mut n = 0;
    for f in all.iter().filter(|f| replied(conn, f, own)) {
        n += remove(conn, &f.id)?;
    }
    Ok(n)
}

/// Whether any reminder of a sent message exists (a cheap check first).
pub fn has_any(conn: &Connection) -> bool {
    conn.query_row("SELECT EXISTS(SELECT 1 FROM follow_ups WHERE message_id IS NOT NULL)", [], |r| r.get(0))
        .unwrap_or(false)
}

/// The message was brought back to the inbox.
pub fn mark_returned(conn: &Connection, id: &str, now: i64) -> Result<(), String> {
    conn.execute("UPDATE follow_ups SET returned_at = ?2 WHERE id = ?1", params![id, now])
        .map_err(|e| format!("Failed to update follow-up: {e}"))?;
    Ok(())
}

pub fn remove(conn: &Connection, id: &str) -> Result<usize, String> {
    conn.execute("DELETE FROM follow_ups WHERE id = ?1", params![id])
        .map_err(|e| format!("Failed to remove follow-up: {e}"))
}

/// Forget notes of messages brought back long ago.
pub fn purge_old_returned(conn: &Connection, now: i64) -> Result<usize, String> {
    conn.execute("DELETE FROM follow_ups WHERE returned_at IS NOT NULL AND returned_at < ?1", params![now - RETURNED_KEEP])
        .map_err(|e| format!("Failed to purge follow-ups: {e}"))
}

/// Where a cached copy of the message is: in the inbox once brought back,
/// else anywhere but the inbox (the Sent folder, usually).
pub fn location(conn: &Connection, f: &FollowUp) -> Option<(String, u32)> {
    let mid = f.message_id.as_deref()?;
    let sql = if f.returned_at.is_some() {
        "SELECT folder, uid FROM messages WHERE message_id = ?1 AND folder = 'INBOX' ORDER BY uid DESC LIMIT 1"
    } else {
        "SELECT folder, uid FROM messages WHERE message_id = ?1 AND folder <> 'INBOX' ORDER BY uid DESC LIMIT 1"
    };
    conn.query_row(sql, params![mid], |r| Ok((r.get(0)?, r.get(1)?))).optional().ok().flatten()
}

/// A message brought back sorts at the top of the inbox: its cached date is
/// the time it came back (the Date header, shown in the list, stays). Run
/// after new headers of the inbox are stored.
pub fn bump_returned(conn: &Connection, folder: &str) -> Result<usize, String> {
    if folder != "INBOX" {
        return Ok(0);
    }
    conn.execute(
        "UPDATE messages SET date_epoch =
            (SELECT MAX(f.returned_at) FROM follow_ups f WHERE f.message_id = messages.message_id AND f.returned_at IS NOT NULL)
         WHERE folder = 'INBOX'
           AND message_id IN (SELECT message_id FROM follow_ups WHERE returned_at IS NOT NULL)
           AND date_epoch < (SELECT MAX(f.returned_at) FROM follow_ups f WHERE f.message_id = messages.message_id AND f.returned_at IS NOT NULL)",
        [],
    )
    .map_err(|e| format!("Failed to sort returned messages: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::messages::{UpsertMessageParams, upsert_message};

    /// (message id, In-Reply-To, References) of a cached message.
    type Ids<'a> = (&'a str, Option<&'a str>, Option<&'a str>);

    fn cache(conn: &Connection, folder: &str, uid: u32, (mid, irt, refs): Ids<'_>, from: &str, epoch: i64) {
        crate::db::folders::insert_folder_if_new(conn, folder, Some("/"), "").unwrap();
        upsert_message(conn, folder, uid, UpsertMessageParams {
            message_id: Some(mid),
            in_reply_to: irt,
            references_header: refs,
            subject: "Offer",
            from_address: from,
            from_name: "",
            to_json: "[]",
            cc_json: "[]",
            date: "",
            date_epoch: epoch,
            flags_csv: "\\Seen",
            size: 1,
            has_attachments: false,
            snippet: "",
            reaction: None,
        })
        .unwrap();
    }

    const OWN: &str = "alice@example.com";

    #[test]
    fn a_reply_from_someone_else_cancels_it() {
        let conn = crate::db::pool::open_test_db();
        cache(&conn, "Sent", 1, ("<sent@example.com>", None, None), OWN, 1000);
        let f = add_sent(&conn, &SentFollowUp { message_id: "<sent@example.com>", thread_id: Some("<sent@example.com>"), subject: "Offer", days: 3, sent_at: 1000, remind_at: 1000 + 3 * DAY }, 1000).unwrap();
        let own = own_addresses(&conn, "Alice@Example.com");
        assert_eq!(own, vec![OWN.to_string()]);
        assert!(!replied(&conn, &f, &own));
        assert!(has_pending(&conn));
        assert!(!has_due(&conn, 1000 + DAY));
        assert!(has_due(&conn, 1000 + 3 * DAY));

        // A second message of her own in the conversation is no reply.
        cache(&conn, "Sent", 2, ("<nudge@example.com>", Some("<sent@example.com>"), Some("<sent@example.com>")), OWN, 2000);
        assert!(!replied(&conn, &f, &own));
        assert_eq!(cancel_replied(&conn, &own).unwrap(), 0);

        // Bob answers with only In-Reply-To.
        cache(&conn, "INBOX", 7, ("<re@example.org>", Some("<sent@example.com>"), None), "bob@example.org", 3000);
        assert!(replied(&conn, &f, &own));
        assert_eq!(cancel_replied(&conn, &own).unwrap(), 1);
        assert!(!has_pending(&conn));
    }

    #[test]
    fn a_reply_in_the_conversation_counts_only_after_sending() {
        let conn = crate::db::pool::open_test_db();
        // Alice answered Bob's message; Bob's message itself is older.
        cache(&conn, "INBOX", 1, ("<root@example.org>", None, None), "bob@example.org", 500);
        cache(&conn, "Sent", 1, ("<a@example.com>", Some("<root@example.org>"), Some("<root@example.org>")), OWN, 1000);
        let f = add_sent(&conn, &SentFollowUp { message_id: "<a@example.com>", thread_id: Some("<root@example.org>"), subject: "Offer", days: 2, sent_at: 1000, remind_at: 1000 + 2 * DAY }, 1000).unwrap();
        let own = own_addresses(&conn, OWN);
        assert!(!replied(&conn, &f, &own));
        // Carol writes in the conversation (References from the root).
        cache(&conn, "INBOX", 2, ("<c@example.net>", Some("<root@example.org>"), Some("<root@example.org>")), "carol@example.net", 1500);
        assert!(replied(&conn, &f, &own));
    }

    #[test]
    fn a_queued_reminder_starts_when_the_message_goes() {
        let conn = crate::db::pool::open_test_db();
        add_queued(&conn, "ob-1", "Offer", 3, 100).unwrap();
        add_queued(&conn, "ob-gone", "Other", 3, 100).unwrap();
        assert!(!has_pending(&conn), "not sent yet");
        assert!(list(&conn).unwrap().is_empty());

        assert_eq!(attach_sent(&conn, "ob-1", "<m@example.com>", Some("<m@example.com>"), 1000).unwrap(), 1);
        assert_eq!(attach_sent(&conn, "ob-other", "<x@example.com>", None, 1000).unwrap(), 0);
        let all = list(&conn).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].sent_at, all[0].remind_at), (Some(1000), Some(1000 + 3 * DAY)));

        // The other entry is no longer in the Outbox (Undo).
        assert_eq!(drop_orphans(&conn).unwrap(), 1);
        assert_eq!(list(&conn).unwrap().len(), 1);
    }

    #[test]
    fn a_returned_message_sorts_at_the_top_of_the_inbox_and_keeps_its_note_a_while() {
        let conn = crate::db::pool::open_test_db();
        cache(&conn, "Sent", 3, ("<m@example.com>", None, None), OWN, 1000);
        let f = add_sent(&conn, &SentFollowUp { message_id: "<m@example.com>", thread_id: Some("<m@example.com>"), subject: "Offer", days: 1, sent_at: 1000, remind_at: 1000 + DAY }, 1000).unwrap();
        assert_eq!(location(&conn, &f), Some(("Sent".to_string(), 3)));
        assert_eq!(due(&conn, 1000 + DAY).unwrap().len(), 1);

        let back = 1000 + DAY + 5;
        mark_returned(&conn, &f.id, back).unwrap();
        assert!(due(&conn, back).unwrap().is_empty());
        assert!(!has_pending(&conn));
        cache(&conn, "INBOX", 9, ("<m@example.com>", None, None), OWN, 1000);
        cache(&conn, "INBOX", 10, ("<other@example.org>", None, None), "bob@example.org", 2000);
        assert_eq!(bump_returned(&conn, "INBOX").unwrap(), 1);
        assert_eq!(bump_returned(&conn, "INBOX").unwrap(), 0, "once");
        let epoch: i64 = conn.query_row("SELECT date_epoch FROM messages WHERE folder = 'INBOX' AND uid = 9", [], |r| r.get(0)).unwrap();
        assert_eq!(epoch, back);
        let f = get(&conn, &f.id).unwrap().unwrap();
        assert_eq!(location(&conn, &f), Some(("INBOX".to_string(), 9)));

        assert_eq!(purge_old_returned(&conn, back + DAY).unwrap(), 0);
        assert_eq!(purge_old_returned(&conn, back + RETURNED_KEEP + 1).unwrap(), 1);
    }

    #[test]
    fn setting_it_again_replaces_the_reminder() {
        let conn = crate::db::pool::open_test_db();
        add_sent(&conn, &SentFollowUp { message_id: "<m@example.com>", thread_id: None, subject: "Offer", days: 1, sent_at: 10, remind_at: 10 + DAY }, 10).unwrap();
        add_sent(&conn, &SentFollowUp { message_id: "<m@example.com>", thread_id: None, subject: "Offer", days: 5, sent_at: 10, remind_at: 10 + 5 * DAY }, 20).unwrap();
        let all = list(&conn).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].days, 5);
    }
}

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
    /// The message the reminder is about, when known: where it was when the
    /// reminder was set, or where the Sent copy went.
    pub copy: Option<SentCopy>,
    /// The copy Rave put in the inbox when it brought the message back.
    pub inbox_uid: Option<u32>,
}

/// One message on the server: its folder, UID and the folder's UIDVALIDITY
/// (0: not known).
#[derive(Debug, Clone, PartialEq)]
pub struct SentCopy {
    pub folder: String,
    pub uid: u32,
    pub uid_validity: u32,
}

const COLS: &str = "id, message_id, outbox_id, thread_id, subject, days, sent_at, remind_at, returned_at, folder, uid, uid_validity, inbox_uid";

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
        copy: match (r.get::<_, Option<String>>(9)?, r.get::<_, Option<u32>>(10)?) {
            (Some(folder), Some(uid)) => Some(SentCopy { folder, uid, uid_validity: r.get::<_, Option<u32>>(11)?.unwrap_or(0) }),
            _ => None,
        },
        inbox_uid: r.get(12)?,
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
    /// The message itself (None: only its Message-ID is known).
    pub copy: Option<&'a SentCopy>,
}

/// A reminder for a message already sent: remind at `remind_at` unless a
/// reply after `sent_at` arrives. Replaces one the message had.
pub fn add_sent(conn: &Connection, f: &SentFollowUp<'_>, now: i64) -> Result<FollowUp, String> {
    let SentFollowUp { message_id, thread_id, subject, days, sent_at, remind_at, copy } = *f;
    crate::db::write_atomic(conn, |c| {
        c.execute("DELETE FROM follow_ups WHERE message_id = ?1", params![message_id])
            .map_err(|e| format!("Failed to replace follow-up: {e}"))?;
        let id = uuid::Uuid::new_v4().to_string();
        c.execute(
            "INSERT INTO follow_ups (id, message_id, thread_id, subject, days, sent_at, remind_at, created_at, folder, uid, uid_validity)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![id, message_id, thread_id, subject, days, sent_at, remind_at, now, copy.map(|c| &c.folder), copy.map(|c| c.uid), copy.map(|c| c.uid_validity)],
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

/// The queued message went: its reminder counts from now, about the copy in
/// the Sent folder when the server said where it went.
pub fn attach_sent(conn: &Connection, outbox_id: &str, message_id: &str, thread_id: Option<&str>, sent_at: i64, copy: Option<&SentCopy>) -> Result<usize, String> {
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
            "UPDATE follow_ups SET message_id = ?2, thread_id = ?3, sent_at = ?4, remind_at = ?4 + days * ?5, outbox_id = NULL,
                    folder = ?6, uid = ?7, uid_validity = ?8
             WHERE outbox_id = ?1 AND message_id IS NULL",
            params![outbox_id, message_id, thread_id, sent_at, DAY, copy.map(|c| &c.folder), copy.map(|c| c.uid), copy.map(|c| c.uid_validity)],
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

/// The user's own addresses, lowercase: the login, every identity's and
/// every connected account's.
pub fn own_addresses(conn: &Connection, login: &str) -> Vec<String> {
    let mut own: Vec<String> = Vec::new();
    let mut add = |a: &str| {
        let a = a.trim().to_lowercase();
        if a.contains('@') && !own.contains(&a) {
            own.push(a);
        }
    };
    add(login);
    for i in crate::db::identities::list_identities(conn).unwrap_or_default() {
        add(&i.email);
    }
    for a in crate::db::fetch_accounts::list_accounts(conn).unwrap_or_default() {
        add(&a.username);
    }
    own
}

/// Whether someone else wrote in the conversation after the message was
/// sent: a cached message that answers it or shares its conversation, that
/// arrived after it (the arrival time where known, the Date header else),
/// from none of `own` (lowercase).
pub fn replied(conn: &Connection, f: &FollowUp, own: &[String]) -> bool {
    let Some(mid) = f.message_id.as_deref() else { return false };
    let own = serde_json::to_string(own).unwrap_or_else(|_| "[]".to_string());
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM messages
           WHERE (in_reply_to = ?1 OR thread_id = ?1 OR (?2 IS NOT NULL AND thread_id = ?2))
             AND COALESCE(message_id, '') <> ?1
             AND COALESCE(arrived_epoch, date_epoch) > ?3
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

/// The message was brought back to the inbox, as `inbox_uid` there.
pub fn mark_returned(conn: &Connection, id: &str, now: i64, inbox_uid: Option<u32>) -> Result<(), String> {
    conn.execute("UPDATE follow_ups SET returned_at = ?2, inbox_uid = ?3 WHERE id = ?1", params![id, now, inbox_uid])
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

/// Where a reminder's message is, as far as the cache knows.
#[derive(Debug, PartialEq)]
pub enum Located {
    /// Here (folder, UID).
    At(String, u32),
    /// Only in the trash or the spam folder: the reminder goes.
    Trashed,
    /// Not cached (or not any more where it was).
    Unknown,
}

/// Whether a folder holds junk or deleted mail (flags or name).
fn junk_or_trash(conn: &Connection, folder: &str) -> bool {
    let flags: String = conn
        .query_row("SELECT flags FROM folders WHERE name = ?1", params![folder], |r| r.get(0))
        .unwrap_or_default();
    crate::folder_kind::flags_mark_junk_or_trash(&flags) || crate::folder_kind::is_junk_or_trash_name(folder)
}

/// The Sent folder's name (`\Sent`, else "Sent").
pub fn sent_folder(conn: &Connection) -> String {
    crate::db::folders::find_folder_by_attribute(conn, "\\Sent").ok().flatten().unwrap_or_else(|| "Sent".to_string())
}

/// Where the reminder's message is. Never a message from someone else that
/// carries the same Message-ID: once brought back, the copy Rave put in the
/// inbox; before, the message the reminder was set on (where it was, while
/// the folder's UIDVALIDITY is the same), else a copy in the Sent folder
/// from one of `own` (lowercase). A message only in the trash or spam folder
/// is [`Located::Trashed`].
pub fn locate(conn: &Connection, f: &FollowUp, own: &[String]) -> Located {
    let Some(mid) = f.message_id.as_deref() else { return Located::Unknown };
    let cached = |folder: &str, uid: u32| -> bool {
        conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM messages WHERE folder = ?1 AND uid = ?2 AND message_id = ?3)",
            params![folder, uid, mid],
            |r| r.get::<_, bool>(0),
        )
        .unwrap_or(false)
    };
    if f.returned_at.is_some() {
        return match f.inbox_uid {
            Some(uid) if cached("INBOX", uid) => Located::At("INBOX".to_string(), uid),
            _ => Located::Unknown,
        };
    }
    if let Some(copy) = &f.copy {
        let validity: u32 = conn
            .query_row("SELECT uid_validity FROM folders WHERE name = ?1", params![copy.folder], |r| r.get(0))
            .unwrap_or(0);
        let same = copy.uid_validity == 0 || validity == 0 || validity == copy.uid_validity;
        if same && cached(&copy.folder, copy.uid) {
            return if junk_or_trash(conn, &copy.folder) { Located::Trashed } else { Located::At(copy.folder.clone(), copy.uid) };
        }
    }
    // Copies from the user's own addresses, by Message-ID.
    let own_json = serde_json::to_string(own).unwrap_or_else(|_| "[]".to_string());
    let copies: Vec<(String, u32)> = conn
        .prepare(
            "SELECT folder, uid FROM messages
             WHERE message_id = ?1 AND folder <> 'INBOX'
               AND lower(from_address) IN (SELECT value FROM json_each(?2))
             ORDER BY uid DESC",
        )
        .and_then(|mut stmt| {
            stmt.query_map(params![mid, own_json], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()
        })
        .unwrap_or_default();
    let sent = sent_folder(conn);
    if let Some((folder, uid)) = copies.iter().find(|(folder, _)| *folder == sent) {
        return Located::At(folder.clone(), *uid);
    }
    if !copies.is_empty() && copies.iter().all(|(folder, _)| junk_or_trash(conn, folder)) {
        return Located::Trashed;
    }
    Located::Unknown
}

/// A message brought back sorts at the top of the inbox: its cached date is
/// the time it came back (the Date header, shown in the list, stays). Only
/// the copy Rave put there is moved up. Run after new headers of the inbox
/// are stored.
pub fn bump_returned(conn: &Connection, folder: &str) -> Result<usize, String> {
    if folder != "INBOX" {
        return Ok(0);
    }
    conn.execute(
        "UPDATE messages SET date_epoch =
            (SELECT MAX(f.returned_at) FROM follow_ups f
              WHERE f.inbox_uid = messages.uid AND f.message_id = messages.message_id AND f.returned_at IS NOT NULL)
         WHERE folder = 'INBOX'
           AND EXISTS(SELECT 1 FROM follow_ups f
              WHERE f.inbox_uid = messages.uid AND f.message_id = messages.message_id
                AND f.returned_at IS NOT NULL AND messages.date_epoch < f.returned_at)",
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
        let f = add_sent(&conn, &SentFollowUp { message_id: "<sent@example.com>", thread_id: Some("<sent@example.com>"), subject: "Offer", days: 3, sent_at: 1000, remind_at: 1000 + 3 * DAY, copy: None }, 1000).unwrap();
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
        let f = add_sent(&conn, &SentFollowUp { message_id: "<a@example.com>", thread_id: Some("<root@example.org>"), subject: "Offer", days: 2, sent_at: 1000, remind_at: 1000 + 2 * DAY, copy: None }, 1000).unwrap();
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

        let copy = SentCopy { folder: "Sent".into(), uid: 42, uid_validity: 7 };
        assert_eq!(attach_sent(&conn, "ob-1", "<m@example.com>", Some("<m@example.com>"), 1000, Some(&copy)).unwrap(), 1);
        assert_eq!(attach_sent(&conn, "ob-other", "<x@example.com>", None, 1000, None).unwrap(), 0);
        let all = list(&conn).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!((all[0].sent_at, all[0].remind_at), (Some(1000), Some(1000 + 3 * DAY)));
        assert_eq!(all[0].copy, Some(copy), "the Sent copy the server reported");

        // The other entry is no longer in the Outbox (Undo).
        assert_eq!(drop_orphans(&conn).unwrap(), 1);
        assert_eq!(list(&conn).unwrap().len(), 1);
    }

    #[test]
    fn a_returned_message_sorts_at_the_top_of_the_inbox_and_keeps_its_note_a_while() {
        let conn = crate::db::pool::open_test_db();
        let own = own_addresses(&conn, OWN);
        cache(&conn, "Sent", 3, ("<m@example.com>", None, None), OWN, 1000);
        let f = add_sent(&conn, &SentFollowUp { message_id: "<m@example.com>", thread_id: Some("<m@example.com>"), subject: "Offer", days: 1, sent_at: 1000, remind_at: 1000 + DAY, copy: None }, 1000).unwrap();
        assert_eq!(locate(&conn, &f, &own), Located::At("Sent".to_string(), 3));
        assert_eq!(due(&conn, 1000 + DAY).unwrap().len(), 1);

        let back = 1000 + DAY + 5;
        mark_returned(&conn, &f.id, back, Some(9)).unwrap();
        assert!(due(&conn, back).unwrap().is_empty());
        assert!(!has_pending(&conn));
        cache(&conn, "INBOX", 8, ("<m@example.com>", None, None), "mallory@example.net", 1000);
        cache(&conn, "INBOX", 9, ("<m@example.com>", None, None), OWN, 1000);
        cache(&conn, "INBOX", 10, ("<other@example.org>", None, None), "bob@example.org", 2000);
        assert_eq!(bump_returned(&conn, "INBOX").unwrap(), 1, "only the copy Rave put there");
        assert_eq!(bump_returned(&conn, "INBOX").unwrap(), 0, "once");
        let epoch = |uid: u32| -> i64 { conn.query_row("SELECT date_epoch FROM messages WHERE folder = 'INBOX' AND uid = ?1", [uid], |r| r.get(0)).unwrap() };
        assert_eq!((epoch(8), epoch(9)), (1000, back));
        let f = get(&conn, &f.id).unwrap().unwrap();
        assert_eq!(locate(&conn, &f, &own), Located::At("INBOX".to_string(), 9));

        assert_eq!(purge_old_returned(&conn, back + DAY).unwrap(), 0);
        assert_eq!(purge_old_returned(&conn, back + RETURNED_KEEP + 1).unwrap(), 1);
    }

    /// Someone else's message with the same Message-ID is never taken for
    /// the sent one; a copy only in the trash ends the reminder.
    #[test]
    fn the_reminder_is_about_one_message() {
        let conn = crate::db::pool::open_test_db();
        let own = own_addresses(&conn, OWN);
        crate::db::folders::insert_folder_if_new(&conn, "Trash", Some("/"), "\\Trash").unwrap();
        // A forged copy, newer, in another folder.
        cache(&conn, "Work", 50, ("<m@example.com>", None, None), "mallory@example.net", 1500);
        cache(&conn, "Sent", 3, ("<m@example.com>", None, None), OWN, 1000);
        let set_on = SentCopy { folder: "Sent".into(), uid: 3, uid_validity: 0 };
        let f = add_sent(&conn, &SentFollowUp { message_id: "<m@example.com>", thread_id: None, subject: "Offer", days: 1, sent_at: 1000, remind_at: 1000 + DAY, copy: Some(&set_on) }, 1000).unwrap();
        assert_eq!(locate(&conn, &f, &own), Located::At("Sent".to_string(), 3));

        // Moved to the trash by hand: only there now.
        conn.execute("UPDATE messages SET folder = 'Trash' WHERE folder = 'Sent'", []).unwrap();
        assert_eq!(locate(&conn, &f, &own), Located::Trashed);
        // The forged one alone: not known.
        conn.execute("DELETE FROM messages WHERE folder = 'Trash'", []).unwrap();
        assert_eq!(locate(&conn, &f, &own), Located::Unknown);

        // Set on a message in another folder: that one, while UIDVALIDITY holds.
        cache(&conn, "Projects", 4, ("<p@example.com>", None, None), OWN, 1000);
        conn.execute("UPDATE folders SET uid_validity = 5 WHERE name = 'Projects'", []).unwrap();
        let at = SentCopy { folder: "Projects".into(), uid: 4, uid_validity: 5 };
        let p = add_sent(&conn, &SentFollowUp { message_id: "<p@example.com>", thread_id: None, subject: "P", days: 1, sent_at: 1000, remind_at: 1000 + DAY, copy: Some(&at) }, 1000).unwrap();
        assert_eq!(locate(&conn, &p, &own), Located::At("Projects".to_string(), 4));
        conn.execute("UPDATE folders SET uid_validity = 6 WHERE name = 'Projects'", []).unwrap();
        assert_eq!(locate(&conn, &p, &own), Located::Unknown, "the UIDs were renumbered");
    }

    #[test]
    fn replies_count_by_arrival_and_connected_accounts_are_own() {
        let conn = crate::db::pool::open_test_db();
        conn.execute(
            "INSERT INTO fetch_accounts (name, host, port, security, username, auth, password_enc, local_login, created_at, updated_at)
             VALUES ('Work', 'imap.example.org', 993, 'tls', 'alice@work.example.org', 'password', x'00', 'alice@example.com', 1, 1)",
            [],
        )
        .unwrap();
        let own = own_addresses(&conn, OWN);
        assert!(own.contains(&"alice@work.example.org".to_string()));
        cache(&conn, "Sent", 1, ("<s@example.com>", None, None), OWN, 1000);
        let f = add_sent(&conn, &SentFollowUp { message_id: "<s@example.com>", thread_id: Some("<s@example.com>"), subject: "Offer", days: 3, sent_at: 1000, remind_at: 1000 + 3 * DAY, copy: None }, 1000).unwrap();
        // From her other account: no reply.
        cache(&conn, "INBOX", 5, ("<a2@work.example.org>", Some("<s@example.com>"), None), "alice@work.example.org", 2000);
        assert!(!replied(&conn, &f, &own));
        // A reply whose Date header lies in the past, but that arrived later.
        cache(&conn, "INBOX", 6, ("<re@example.org>", Some("<s@example.com>"), None), "bob@example.org", 10);
        assert!(!replied(&conn, &f, &own), "by the Date header alone it is older");
        crate::db::messages::set_arrived(&conn, "INBOX", 6, Some(3000)).unwrap();
        assert!(replied(&conn, &f, &own));
    }

    #[test]
    fn setting_it_again_replaces_the_reminder() {
        let conn = crate::db::pool::open_test_db();
        add_sent(&conn, &SentFollowUp { message_id: "<m@example.com>", thread_id: None, subject: "Offer", days: 1, sent_at: 10, remind_at: 10 + DAY, copy: None }, 10).unwrap();
        add_sent(&conn, &SentFollowUp { message_id: "<m@example.com>", thread_id: None, subject: "Offer", days: 5, sent_at: 10, remind_at: 10 + 5 * DAY, copy: None }, 20).unwrap();
        let all = list(&conn).unwrap();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].days, 5);
    }
}

//! Inline (cid:) image parts of cached message bodies (see V056 and
//! `crate::inline_parts`).

use rusqlite::{Connection, OptionalExtension, params};

/// One inline part. `part` is the attachment index (`AttachmentMeta::id`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlinePart {
    pub part: u32,
    pub content_id: String,
    pub content_type: String,
    pub filename: Option<String>,
    pub data: Vec<u8>,
}

/// Store the parts under `key` (idempotent: the key is a hash of the parts).
pub fn store(conn: &Connection, key: &str, parts: &[InlinePart]) -> Result<(), String> {
    if key.is_empty() {
        return Ok(());
    }
    let mut stmt = conn
        .prepare_cached(
            "INSERT OR REPLACE INTO inline_parts (inline_key, part, content_id, content_type, filename, data)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )
        .map_err(|e| format!("Failed to prepare inline part insert: {e}"))?;
    for p in parts {
        stmt.execute(params![key, p.part, p.content_id, p.content_type, p.filename, p.data])
            .map_err(|e| format!("Failed to store inline part: {e}"))?;
    }
    Ok(())
}

/// One part, or `None`.
pub fn get(conn: &Connection, key: &str, part: u32) -> Result<Option<InlinePart>, String> {
    conn.query_row(
        "SELECT part, content_id, content_type, filename, data FROM inline_parts WHERE inline_key = ?1 AND part = ?2",
        params![key, part],
        |r| {
            Ok(InlinePart {
                part: r.get(0)?,
                content_id: r.get(1)?,
                content_type: r.get(2)?,
                filename: r.get(3)?,
                data: r.get(4)?,
            })
        },
    )
    .optional()
    .map_err(|e| format!("Failed to read inline part: {e}"))
}

/// Replace a pre-V056 cached body (data: images in the HTML) with its
/// converted form: `html` with cid: references (`None`: unchanged), its parts
/// stored under `key`.
pub fn convert_legacy_body(
    conn: &Connection,
    folder: &str,
    uid: u32,
    html: Option<&str>,
    key: &str,
    parts: &[InlinePart],
) -> Result<(), String> {
    let tx = crate::db::write_tx(conn).map_err(|e| format!("Failed to begin: {e}"))?;
    store(&tx, key, parts)?;
    tx.execute(
        "UPDATE messages SET body_html = COALESCE(?1, body_html), inline_key = ?2 WHERE folder = ?3 AND uid = ?4",
        params![html, key, folder, uid],
    )
    .map_err(|e| format!("Failed to update converted body: {e}"))?;
    tx.commit().map_err(|e| format!("Failed to commit: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::messages::{CacheMessageBodyParams, cache_message_body, delete_message};
    use crate::db::pool::open_test_db;

    fn part(n: u32) -> InlinePart {
        InlinePart { part: n, content_id: format!("c{n}"), content_type: "image/png".into(), filename: Some(format!("p{n}.png")), data: vec![n as u8; 4] }
    }

    fn insert_message(conn: &Connection, folder: &str, uid: u32) {
        use crate::db::messages::{UpsertMessageParams, upsert_message};
        conn.execute("INSERT OR IGNORE INTO folders (name) VALUES (?1)", params![folder]).unwrap();
        upsert_message(conn, folder, uid, UpsertMessageParams { message_id: None, in_reply_to: None, references_header: None, subject: "", from_address: "", from_name: "", to_json: "[]", cc_json: "[]", date: "2024-01-01T10:00:00Z", date_epoch: 0, flags_csv: "", size: 1, has_attachments: false, snippet: "", reaction: None })
            .unwrap();
    }

    fn count(conn: &Connection) -> i64 {
        conn.query_row("SELECT COUNT(*) FROM inline_parts", [], |r| r.get(0)).unwrap()
    }

    #[test]
    fn parts_live_as_long_as_a_message_uses_them() {
        let conn = open_test_db();
        insert_message(&conn, "INBOX", 1);
        insert_message(&conn, "Archive", 7);
        let parts = [part(1), part(2)];
        for (f, u) in [("INBOX", 1), ("Archive", 7)] {
            cache_message_body(&conn, f, u, CacheMessageBodyParams { html: Some("<img src=\"cid:c1\">"), inline_key: Some("k1"), inline_parts: &parts, ..Default::default() }).unwrap();
        }
        assert_eq!(count(&conn), 2);
        assert_eq!(get(&conn, "k1", 2).unwrap().unwrap(), part(2));
        assert!(get(&conn, "k1", 3).unwrap().is_none());

        // The copy in Archive still uses them.
        delete_message(&conn, "INBOX", 1).unwrap();
        assert_eq!(count(&conn), 2);
        // Re-cached with other parts: the old ones go.
        cache_message_body(&conn, "Archive", 7, CacheMessageBodyParams { html: Some("x"), inline_key: Some(""), ..Default::default() }).unwrap();
        assert_eq!(count(&conn), 0);
    }

    #[test]
    fn deleting_the_last_message_removes_the_parts() {
        let conn = open_test_db();
        insert_message(&conn, "INBOX", 1);
        cache_message_body(&conn, "INBOX", 1, CacheMessageBodyParams { html: Some("x"), inline_key: Some("k"), inline_parts: &[part(0)], ..Default::default() }).unwrap();
        assert_eq!(count(&conn), 1);
        delete_message(&conn, "INBOX", 1).unwrap();
        assert_eq!(count(&conn), 0);

        // Also when the message goes with its folder.
        insert_message(&conn, "Old", 2);
        cache_message_body(&conn, "Old", 2, CacheMessageBodyParams { html: Some("x"), inline_key: Some("k"), inline_parts: &[part(0)], ..Default::default() }).unwrap();
        assert_eq!(count(&conn), 1);
        conn.execute("DELETE FROM folders WHERE name = 'Old'", []).unwrap();
        assert_eq!(count(&conn), 0);
    }

    #[test]
    fn converts_a_legacy_body() {
        let conn = open_test_db();
        insert_message(&conn, "INBOX", 1);
        cache_message_body(&conn, "INBOX", 1, CacheMessageBodyParams { html: Some("<img src=\"data:image/png;base64,AQID\">"), ..Default::default() }).unwrap();
        let before = crate::db::messages::get_cached_body(&conn, "INBOX", 1).unwrap().unwrap();
        assert_eq!(before.inline_key, None);
        convert_legacy_body(&conn, "INBOX", 1, Some("<img src=\"cid:c0\">"), "k", &[part(0)]).unwrap();
        let after = crate::db::messages::get_cached_body(&conn, "INBOX", 1).unwrap().unwrap();
        assert_eq!(after.html.as_deref(), Some("<img src=\"cid:c0\">"));
        assert_eq!(after.inline_key.as_deref(), Some("k"));
        assert_eq!(count(&conn), 1);
    }
}

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

/// A cached IMAP folder, mirroring the `folders` table schema.
#[derive(Debug, Clone, Serialize)]
pub struct CachedFolder {
    pub name: String,
    pub delimiter: Option<String>,
    pub parent: Option<String>,
    pub flags: String,
    pub is_subscribed: bool,
    pub total_count: u32,
    pub unread_count: u32,
    pub uid_validity: u32,
    pub highest_modseq: u64,
}

/// Parameters for [`upsert_folder`].
pub struct UpsertFolderParams<'a> {
    pub name: &'a str,
    pub delimiter: Option<&'a str>,
    pub parent: Option<&'a str>,
    pub flags_csv: &'a str,
    pub is_subscribed: bool,
    pub total_count: u32,
    pub unread_count: u32,
    pub uid_validity: u32,
    pub highest_modseq: u64,
}

/// Insert or replace a folder row in the `folders` table.
pub fn upsert_folder(conn: &Connection, p: UpsertFolderParams) -> Result<(), String> {
    conn.execute(
        "INSERT OR REPLACE INTO folders
            (name, delimiter, parent, flags, is_subscribed,
             total_count, unread_count, uid_validity, highest_modseq, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))",
        params![
            p.name,
            p.delimiter,
            p.parent,
            p.flags_csv,
            p.is_subscribed as i32,
            p.total_count,
            p.unread_count,
            p.uid_validity,
            p.highest_modseq as i64,
        ],
    )
    .map_err(|e| format!("Failed to upsert folder: {e}"))?;
    Ok(())
}

/// Insert a folder only if it doesn't already exist.
///
/// Uses `INSERT OR IGNORE` to avoid triggering `ON DELETE CASCADE` on the
/// messages table (which `INSERT OR REPLACE` would do since it is internally
/// a DELETE + INSERT).
pub fn insert_folder_if_new(
    conn: &Connection,
    folder_name: &str,
    delimiter: Option<&str>,
    flags_csv: &str,
) -> Result<(), String> {
    conn.execute(
        "INSERT OR IGNORE INTO folders
            (name, delimiter, flags, is_subscribed, updated_at)
         VALUES (?1, ?2, ?3, 1, strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))",
        params![folder_name, delimiter, flags_csv],
    )
    .map_err(|e| format!("Failed to insert folder: {e}"))?;
    Ok(())
}

/// Return all cached folders, sorted alphabetically by name.
pub fn get_all_folders(conn: &Connection) -> Result<Vec<CachedFolder>, String> {
    let mut stmt = conn
        .prepare(
            "SELECT name, delimiter, parent, flags, is_subscribed,
                    total_count, unread_count, uid_validity, highest_modseq
             FROM folders
             ORDER BY name",
        )
        .map_err(|e| format!("Failed to prepare get_all_folders: {e}"))?;

    let rows = stmt
        .query_map([], |row| {
            let is_subscribed_int: i32 = row.get(4)?;
            let highest_modseq_int: i64 = row.get(8)?;
            Ok(CachedFolder {
                name: row.get(0)?,
                delimiter: row.get(1)?,
                parent: row.get(2)?,
                flags: row.get(3)?,
                is_subscribed: is_subscribed_int != 0,
                total_count: row.get(5)?,
                unread_count: row.get(6)?,
                uid_validity: row.get(7)?,
                highest_modseq: highest_modseq_int as u64,
            })
        })
        .map_err(|e| format!("Failed to query folders: {e}"))?;

    let mut folders = Vec::new();
    for row in rows {
        folders.push(row.map_err(|e| format!("Failed to read folder row: {e}"))?);
    }
    Ok(folders)
}

/// Delete folders whose names are NOT in the provided `current_names` list.
/// Returns the number of deleted rows.
pub fn remove_stale_folders(
    conn: &Connection,
    current_names: &[String],
) -> Result<usize, String> {
    if current_names.is_empty() {
        // Delete all folders when the current list is empty.
        let deleted = conn
            .execute("DELETE FROM folders", [])
            .map_err(|e| format!("Failed to delete all folders: {e}"))?;
        return Ok(deleted);
    }

    // Build a parameterized WHERE NOT IN clause.
    let placeholders: Vec<String> = (1..=current_names.len())
        .map(|i| format!("?{i}"))
        .collect();
    let sql = format!(
        "DELETE FROM folders WHERE name NOT IN ({})",
        placeholders.join(", ")
    );

    let params: Vec<&dyn rusqlite::types::ToSql> = current_names
        .iter()
        .map(|n| n as &dyn rusqlite::types::ToSql)
        .collect();

    let deleted = conn
        .execute(&sql, params.as_slice())
        .map_err(|e| format!("Failed to remove stale folders: {e}"))?;

    Ok(deleted)
}

/// Touch `updated_at` on all folders so the folder-list cache TTL resets.
pub fn touch_all_folders(conn: &Connection) -> Result<(), String> {
    conn.execute(
        "UPDATE folders SET updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')",
        [],
    )
    .map_err(|e| format!("Failed to touch folders: {e}"))?;
    Ok(())
}

/// Update only the uid_validity and total_count for a folder (without CASCADE side-effects).
/// Also touches `messages_updated_at` to mark when this folder's messages were last synced.
pub fn update_folder_status(
    conn: &Connection,
    name: &str,
    uid_validity: u32,
    total_count: u32,
) -> Result<(), String> {
    conn.execute(
        "UPDATE folders SET uid_validity = ?1, total_count = ?2, messages_updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
         WHERE name = ?3",
        params![uid_validity, total_count, name],
    )
    .map_err(|e| format!("Failed to update folder status: {e}"))?;
    Ok(())
}

/// Update folder sync metadata after a CONDSTORE or STATUS-based sync.
/// Sets highest_modseq, total_count, uid_validity, and touches messages_updated_at.
pub fn update_folder_sync_status(
    conn: &Connection,
    name: &str,
    uid_validity: u32,
    total_count: u32,
    highest_modseq: u64,
) -> Result<(), String> {
    conn.execute(
        "UPDATE folders SET uid_validity = ?1, total_count = ?2, highest_modseq = ?3,
                messages_updated_at = strftime('%Y-%m-%dT%H:%M:%SZ', 'now')
         WHERE name = ?4",
        params![uid_validity, total_count, highest_modseq as i64, name],
    )
    .map_err(|e| format!("Failed to update folder sync status: {e}"))?;
    Ok(())
}

/// Record a folder's UIDVALIDITY and message count from the server without
/// touching its messages cache state. Unlike `update_folder_sync_status`,
/// this neither marks the cache fresh nor stores `highest_modseq`: use it
/// when the folder's messages were not reconciled. A stored modseq would make
/// the next sync take the CONDSTORE path, which fetches everything above the
/// cached maximum UID.
pub fn update_folder_server_counts(
    conn: &Connection,
    name: &str,
    uid_validity: u32,
    total_count: u32,
) -> Result<(), String> {
    conn.execute(
        "UPDATE folders SET uid_validity = ?1, total_count = ?2 WHERE name = ?3",
        params![uid_validity, total_count, name],
    )
    .map_err(|e| format!("Failed to update folder server counts: {e}"))?;
    Ok(())
}

/// Recompute and store the unread count for a folder from the messages table.
pub fn refresh_unread_count(conn: &Connection, folder_name: &str) -> Result<(), String> {
    let unread: u32 = conn
        .query_row(
            "SELECT COUNT(*) FROM messages WHERE folder = ?1 AND flags NOT LIKE '%\\Seen%'",
            params![folder_name],
            |row| row.get(0),
        )
        .map_err(|e| format!("Failed to count unread messages: {e}"))?;

    conn.execute(
        "UPDATE folders SET unread_count = ?1 WHERE name = ?2",
        params![unread, folder_name],
    )
    .map_err(|e| format!("Failed to update unread_count: {e}"))?;

    Ok(())
}

/// Recompute the unread counts of every folder from the cached messages, as
/// the folder list and the app badge show them: except folders whose messages
/// cache was invalidated (`messages_updated_at IS NULL`), whose count was
/// adjusted by hand (`adjust_unread_count`) and is kept until the folder's
/// messages are synced from IMAP again.
pub fn refresh_unread_counts(conn: &Connection) -> Result<(), String> {
    for f in get_all_folders(conn)? {
        if !is_folder_messages_invalidated(conn, &f.name)? {
            refresh_unread_count(conn, &f.name)?;
        }
    }
    Ok(())
}

/// Overwrite a folder's total_count directly.
/// Used for Drafts where total_count should reflect thread count, not raw IMAP EXISTS.
pub fn set_folder_total_count(conn: &Connection, folder_name: &str, count: u32) -> Result<(), String> {
    conn.execute(
        "UPDATE folders SET total_count = ?1 WHERE name = ?2",
        params![count, folder_name],
    )
    .map_err(|e| format!("Failed to set total_count: {e}"))?;
    Ok(())
}

/// Adjust a folder's unread count by a signed delta (positive to increase, negative to decrease).
/// Clamps to zero to avoid negative counts.
pub fn adjust_unread_count(conn: &Connection, folder_name: &str, delta: i32) -> Result<(), String> {
    conn.execute(
        "UPDATE folders SET unread_count = MAX(0, CAST(unread_count AS INTEGER) + ?1) WHERE name = ?2",
        params![delta, folder_name],
    )
    .map_err(|e| format!("Failed to adjust unread_count: {e}"))?;
    Ok(())
}

/// Check whether any folder was updated within the last `max_age_secs` seconds.
/// Returns `true` if the cache is still fresh, `false` if stale or empty.
pub fn is_folder_cache_fresh(conn: &Connection, max_age_secs: u32) -> Result<bool, String> {
    let fresh: bool = conn
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM folders
                WHERE updated_at > strftime('%Y-%m-%dT%H:%M:%SZ', 'now', ?1)
            )",
            params![format!("-{max_age_secs} seconds")],
            |row| row.get(0),
        )
        .map_err(|e| format!("Failed to check folder cache freshness: {e}"))?;
    Ok(fresh)
}

/// Check whether a specific folder's messages were synced within the last `max_age_secs` seconds.
/// Uses `messages_updated_at` which is set by `update_folder_status` (message sync),
/// independent of `updated_at` which tracks folder-list sync.
pub fn is_folder_fresh(conn: &Connection, folder_name: &str, max_age_secs: u32) -> Result<bool, String> {
    let fresh: bool = conn
        .query_row(
            "SELECT EXISTS(
                SELECT 1 FROM folders
                WHERE name = ?1 AND messages_updated_at > strftime('%Y-%m-%dT%H:%M:%SZ', 'now', ?2)
            )",
            params![folder_name, format!("-{max_age_secs} seconds")],
            |row| row.get(0),
        )
        .map_err(|e| format!("Failed to check folder freshness: {e}"))?;
    Ok(fresh)
}

/// Check whether a folder's messages cache has been invalidated
/// (i.e., `messages_updated_at IS NULL`), meaning its unread count was
/// manually adjusted and should not be recomputed from the messages table.
pub fn is_folder_messages_invalidated(conn: &Connection, folder_name: &str) -> Result<bool, String> {
    let invalidated: bool = conn
        .query_row(
            "SELECT messages_updated_at IS NULL FROM folders WHERE name = ?1",
            params![folder_name],
            |row| row.get(0),
        )
        .unwrap_or(false);
    Ok(invalidated)
}

/// Clear a folder's `messages_updated_at` so the next `is_folder_fresh` check
/// returns `false` and forces an IMAP resync.
pub fn invalidate_folder_freshness(conn: &Connection, folder_name: &str) -> Result<(), String> {
    conn.execute(
        "UPDATE folders SET messages_updated_at = NULL WHERE name = ?1",
        params![folder_name],
    )
    .map_err(|e| format!("Failed to invalidate folder freshness: {e}"))?;
    Ok(())
}

/// Return a single folder by name, or `None` if not found.
pub fn get_folder(conn: &Connection, name: &str) -> Result<Option<CachedFolder>, String> {
    let result = conn.query_row(
        "SELECT name, delimiter, parent, flags, is_subscribed,
                total_count, unread_count, uid_validity, highest_modseq
         FROM folders
         WHERE name = ?1",
        params![name],
        |row| {
            let is_subscribed_int: i32 = row.get(4)?;
            let highest_modseq_int: i64 = row.get(8)?;
            Ok(CachedFolder {
                name: row.get(0)?,
                delimiter: row.get(1)?,
                parent: row.get(2)?,
                flags: row.get(3)?,
                is_subscribed: is_subscribed_int != 0,
                total_count: row.get(5)?,
                unread_count: row.get(6)?,
                uid_validity: row.get(7)?,
                highest_modseq: highest_modseq_int as u64,
            })
        },
    );

    match result {
        Ok(folder) => Ok(Some(folder)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(format!("Failed to get folder: {e}")),
    }
}

/// Delete a folder and all its cached messages.
pub fn delete_folder_and_messages(conn: &Connection, folder_name: &str) -> Result<(), String> {
    super::write_atomic(conn, |conn| {
        conn.execute("DELETE FROM messages WHERE folder = ?1", params![folder_name])
            .map_err(|e| format!("Failed to delete folder messages: {e}"))?;
        conn.execute("DELETE FROM folders WHERE name = ?1", params![folder_name])
            .map_err(|e| format!("Failed to delete folder: {e}"))?;
        super::display_preferences::delete_folder_pin(conn, folder_name)
    })
}

/// Rename a folder in the cache, updating both folders and messages tables.
pub fn rename_folder_in_cache(conn: &Connection, old_name: &str, new_name: &str) -> Result<(), String> {
    super::write_atomic(conn, |conn| {
        let delimiter = get_folder(conn, old_name)?.and_then(|f| f.delimiter).filter(|d| !d.is_empty());
        let prefix = delimiter.as_ref().map(|d| format!("{old_name}{d}"));
        // Folder names are foreign keys of messages, and message keys of tags.
        // Check those relationships after all three tables have their new names.
        conn.execute_batch("PRAGMA defer_foreign_keys = ON").map_err(|e| e.to_string())?;
        for folder in get_all_folders(conn)? {
            if folder.name != old_name && !prefix.as_ref().is_some_and(|p| folder.name.starts_with(p)) {
                continue;
            }
            let path = format!("{new_name}{}", &folder.name[old_name.len()..]);
            let parent = delimiter.as_deref().and_then(|d| path.rsplit_once(d)).map(|(p, _)| p);
            conn.execute("UPDATE folders SET name = ?1, parent = ?3 WHERE name = ?2",
                params![path, folder.name, parent]).map_err(|e| format!("Failed to rename folder: {e}"))?;
            conn.execute("UPDATE messages SET folder = ?1 WHERE folder = ?2",
                params![path, folder.name]).map_err(|e| format!("Failed to rename messages folder: {e}"))?;
            conn.execute("UPDATE message_tags SET message_folder = ?1 WHERE message_folder = ?2",
                params![path, folder.name]).map_err(|e| format!("Failed to rename tagged folder: {e}"))?;
        }
        super::display_preferences::rename_folder_pins(conn, old_name, new_name, delimiter.as_deref())
    })
}

/// Find a folder whose `flags` column contains the given attribute (e.g. `\Drafts`, `\Sent`).
/// Returns the folder name if found.
pub fn find_folder_by_attribute(conn: &Connection, attribute: &str) -> Result<Option<String>, String> {
    conn.query_row(
        "SELECT name FROM folders WHERE flags LIKE '%' || ?1 || '%' LIMIT 1",
        [attribute],
        |row| row.get(0),
    )
    .optional()
    .map_err(|e| e.to_string())
}

/// Whether mail in this folder was sent by the user, received, or is junk/trash
/// (special-use flags from the cached folder list, else the folder's name).
pub fn mail_direction(conn: &Connection, folder: &str) -> crate::db::contacts::MailDirection {
    use crate::db::contacts::MailDirection;
    let flags: String = conn
        .query_row("SELECT flags FROM folders WHERE name = ?1", [folder], |r| r.get(0))
        .unwrap_or_default();
    if crate::folder_kind::flags_mark_junk_or_trash(&flags) || crate::folder_kind::is_junk_or_trash_name(folder) {
        return MailDirection::Ignored;
    }
    let leaf = folder.rsplit(['/', '.']).next().unwrap_or(folder).to_lowercase();
    let sent_name = matches!(leaf.as_str(), "sent" | "sent items" | "sent messages" | "sent mail" | "skickat" | "skickade objekt");
    if flags.split([',', ' ']).any(|f| f.eq_ignore_ascii_case("\\Sent")) || sent_name {
        MailDirection::Sent
    } else {
        MailDirection::Received
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::pool::open_test_db;

    #[test]
    fn test_upsert_and_get_folders() {
        let conn = open_test_db();

        upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: Some("/"), parent: None, flags_csv: "\\HasNoChildren", is_subscribed: true, total_count: 42, unread_count: 5, uid_validity: 100, highest_modseq: 200 })
            .unwrap();
        upsert_folder(&conn, UpsertFolderParams { name: "Sent", delimiter: Some("/"), parent: None, flags_csv: "\\Sent", is_subscribed: true, total_count: 10, unread_count: 0, uid_validity: 101, highest_modseq: 300 })
            .unwrap();

        let folders = get_all_folders(&conn).unwrap();
        assert_eq!(folders.len(), 2);

        // Sorted alphabetically: INBOX < Sent
        assert_eq!(folders[0].name, "INBOX");
        assert_eq!(folders[0].total_count, 42);
        assert_eq!(folders[0].unread_count, 5);
        assert!(folders[0].is_subscribed);

        assert_eq!(folders[1].name, "Sent");
        assert_eq!(folders[1].highest_modseq, 300);
    }

    #[test]
    fn test_upsert_updates_existing_folder() {
        let conn = open_test_db();

        upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: Some("/"), parent: None, flags_csv: "\\HasNoChildren", is_subscribed: true, total_count: 10, unread_count: 2, uid_validity: 100, highest_modseq: 50 })
            .unwrap();

        // Upsert again with different counts.
        upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: Some("/"), parent: None, flags_csv: "\\HasNoChildren", is_subscribed: true, total_count: 99, unread_count: 33, uid_validity: 100, highest_modseq: 75 })
            .unwrap();

        let folders = get_all_folders(&conn).unwrap();
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].total_count, 99);
        assert_eq!(folders[0].unread_count, 33);
        assert_eq!(folders[0].highest_modseq, 75);
    }

    #[test]
    fn test_remove_stale_folders() {
        let conn = open_test_db();

        upsert_folder(&conn, UpsertFolderParams { name: "INBOX", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 0, highest_modseq: 0 }).unwrap();
        upsert_folder(&conn, UpsertFolderParams { name: "Sent", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 0, highest_modseq: 0 }).unwrap();
        upsert_folder(&conn, UpsertFolderParams { name: "Trash", delimiter: None, parent: None, flags_csv: "", is_subscribed: true, total_count: 0, unread_count: 0, uid_validity: 0, highest_modseq: 0 }).unwrap();

        // Keep only INBOX and Sent; Trash should be removed.
        let current = vec!["INBOX".to_string(), "Sent".to_string()];
        let deleted = remove_stale_folders(&conn, &current).unwrap();
        assert_eq!(deleted, 1);

        let folders = get_all_folders(&conn).unwrap();
        let names: Vec<&str> = folders.iter().map(|f| f.name.as_str()).collect();
        assert!(names.contains(&"INBOX"));
        assert!(names.contains(&"Sent"));
        assert!(!names.contains(&"Trash"));
    }
}

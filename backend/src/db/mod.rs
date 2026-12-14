pub mod app_tokens;
pub mod calendar;
pub mod calendar_series;
#[cfg_attr(not(feature = "matrix"), allow(dead_code))]
pub mod chat_links;
#[cfg_attr(not(feature = "matrix"), allow(dead_code))]
pub mod chat_snooze;
pub mod mcp_audit;
pub mod oauth;
pub mod mfa;
#[cfg(feature = "stickers")]
pub mod stickers;
pub mod attachment_index;
#[cfg(feature = "matrix")]
pub mod chat_index;
#[cfg(feature = "matrix")]
pub mod chat_kept;
pub mod contact_groups;
pub mod contacts;
pub mod auto_empty;
pub mod display_preferences;
pub mod drafts;
pub mod fetch_accounts;
pub mod fetch_import;
pub mod import_cleanup;
pub mod filters;
pub mod folders;
pub mod follow_up;
pub mod identities;
pub mod inline_parts;
pub mod messages;
pub mod mute;
pub mod notification_preferences;
pub mod outbox;
pub mod pgp;
pub mod pool;
pub mod push;
pub mod server;
pub mod sessions;
pub mod snooze;
pub mod tag_jobs;
pub mod tags;
pub mod vacation;
pub mod webhooks;

/// A transaction that writes: it takes the write lock at its start
/// (`BEGIN IMMEDIATE`), waiting out another connection's write (the busy
/// timeout). A deferred one that reads first and writes after fails at once
/// with "database is locked" when another connection wrote meanwhile (WAL:
/// its snapshot is stale, or the write lock is taken, and SQLite does not
/// wait). For every transaction that writes; one that only reads stays
/// deferred.
pub fn write_tx(conn: &rusqlite::Connection) -> rusqlite::Result<rusqlite::Transaction<'_>> {
    rusqlite::Transaction::new_unchecked(conn, rusqlite::TransactionBehavior::Immediate)
}

/// Run `f` as one write: in a [`write_tx`] of its own, or as part of the
/// transaction already open on `conn` (the caller's, which commits it).
pub fn write_atomic<T>(conn: &rusqlite::Connection, f: impl FnOnce(&rusqlite::Connection) -> Result<T, String>) -> Result<T, String> {
    if !conn.is_autocommit() {
        return f(conn);
    }
    let tx = write_tx(conn).map_err(|e| format!("Failed to begin: {e}"))?;
    let out = f(&tx)?;
    tx.commit().map_err(|e| format!("Failed to commit: {e}"))?;
    Ok(out)
}

#[cfg(test)]
pub(crate) mod write_tx_tests;

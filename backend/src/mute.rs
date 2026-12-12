//! Mute a conversation: new replies in it skip the inbox (archived and
//! marked read) and are no new mail (no notification, push or
//! `message.received` webhook). Unmute any time.
//!
//! - Muting (routes/mute.rs) records the conversation's thread key in
//!   `muted_threads`, and archives what of it is in the inbox.
//! - The sync stores new headers and asks [`db::mute::is_muted`] about each
//!   (thread key, In-Reply-To, References, also through a cached message
//!   they name): muted mail counts as no new mail in any folder, and in the
//!   inbox, or a folder other accounts deliver into, it is marked read and
//!   moved to the archive before anything else sees it ([`archive`]). That
//!   covers mail fetched from other accounts and mail the server's Sieve
//!   filters leave in the inbox. Mail filtered elsewhere stays there, quiet.

use crate::db;
use crate::imap::client::{ImapClient, ImapCredentials};

/// Name of the archive folder made for muted mail when the user has none.
pub const ARCHIVE: &str = "Archive";

/// Whether muted mail arriving in `folder` leaves it: the inbox, and the
/// folders other accounts deliver into.
pub fn leaves(conn: &rusqlite::Connection, folder: &str) -> bool {
    folder == "INBOX"
        || conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM fetch_accounts WHERE deliver_folder = ?1)",
                [folder],
                |r| r.get::<_, bool>(0),
            )
            .unwrap_or(false)
}

/// The archive folder, made (at the top level, or under INBOX where every
/// folder is) when there is none.
pub async fn archive_folder(
    user_hash: &str,
    creds: &ImapCredentials,
    imap_client: &dyn ImapClient,
    db_pool_manager: &db::pool::DbPoolManager,
) -> Result<String, String> {
    let folders = db::pool::with_user_db(db_pool_manager, user_hash, db::folders::get_all_folders).await?;
    if let Some(a) = crate::tag_jobs::find_archive(&folders) {
        return Ok(a);
    }
    let name = crate::routes::snooze::new_folder_named(&folders, ARCHIVE);
    if let Err(e) = imap_client.create_folder(creds, &name).await {
        // It may exist without being in the cached list (not subscribed).
        tracing::info!(error = %e, "Mute: creating the archive folder failed, subscribing instead");
        imap_client.subscribe_folder(creds, &name, true).await.map_err(|e| format!("Could not create the archive folder: {e}"))?;
    }
    let delimiter = folders.iter().find(|f| f.name == "INBOX").and_then(|f| f.delimiter.clone());
    let n = name.clone();
    db::pool::with_user_db(db_pool_manager, user_hash, move |conn| db::folders::insert_folder_if_new(conn, &n, delimiter.as_deref(), "")).await?;
    Ok(name)
}

/// Mark these messages of `folder` read and move them to the archive (read
/// only, when `folder` is the archive). Their cache rows go; the archive
/// picks them up at its next sync. Returns how many were moved. Errors are
/// logged: what could not be moved stays, read where that worked.
pub async fn archive(
    user_hash: &str,
    creds: &ImapCredentials,
    imap_client: &dyn ImapClient,
    db_pool_manager: &db::pool::DbPoolManager,
    folder: &str,
    uids: Vec<u32>,
) -> usize {
    if uids.is_empty() {
        return 0;
    }
    if let Err(e) = imap_client.add_flags_bulk(creds, folder, &uids, &["\\Seen"]).await {
        tracing::warn!(error = %e, "Mute: could not mark muted mail read");
    }
    let archive = match archive_folder(user_hash, creds, imap_client, db_pool_manager).await {
        Ok(a) => a,
        Err(e) => {
            tracing::warn!(error = %e, "Mute: no archive folder, muted mail stays");
            return 0;
        }
    };
    if archive == folder {
        return 0;
    }
    if let Err(e) = imap_client.move_message_bulk(creds, folder, &uids, &archive).await {
        tracing::warn!(error = %e, "Mute: could not archive muted mail");
        return 0;
    }
    let n = uids.len();
    let folder = folder.to_string();
    let result = db::pool::with_user_db(db_pool_manager, user_hash, move |conn| {
        for uid in &uids {
            db::messages::delete_message(conn, &folder, *uid)?;
        }
        db::folders::refresh_unread_count(conn, &folder)?;
        db::folders::invalidate_folder_freshness(conn, &archive)
    })
    .await;
    if let Err(e) = result {
        tracing::warn!(error = %e, "Mute: could not update the cache after archiving");
    }
    tracing::info!(count = n, "Mute: muted mail archived");
    n
}

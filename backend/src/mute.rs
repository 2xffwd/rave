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
//! - Only new replies leave: mail that comes into the inbox again is left
//!   there (quiet): what the user moves there in Rave ([`note_moved_in`]) or
//!   another app (a copy of it is still cached in another folder), mail back
//!   from snooze or a follow-up reminder (`snooze::was_returned`), and mail
//!   that arrived on the server before the conversation was muted.
//! - Archiving moves first and marks the moved mail read in the archive
//!   after; what could not be moved stays unread.

use std::collections::HashMap;
use std::sync::LazyLock;
use std::time::{Duration, Instant};

use dashmap::DashMap;

use crate::db;
use crate::imap::client::{ImapClient, ImapCredentials};

/// How long mail moved into a folder by hand stays known as such (the next
/// syncs of the folder find it there).
const MOVED_IN_TTL: Duration = Duration::from_secs(30 * 60);

/// Message-IDs per user that the user just moved somewhere in Rave, so the
/// sync that finds them there does not archive them again.
static MOVED_IN: LazyLock<DashMap<String, HashMap<String, Instant>>> = LazyLock::new(DashMap::new);

/// The user moved these messages (by Message-ID) into another folder.
pub fn note_moved_in(user_hash: &str, message_ids: impl IntoIterator<Item = String>) {
    let mut ids = message_ids.into_iter().filter(|m| !m.trim().is_empty()).peekable();
    if ids.peek().is_none() {
        return;
    }
    let mut entry = MOVED_IN.entry(user_hash.to_string()).or_default();
    entry.retain(|_, at| at.elapsed() < MOVED_IN_TTL);
    for mid in ids {
        entry.insert(mid, Instant::now());
    }
}

/// The user moves these cached messages of `from` into `to`: when muted mail
/// would leave `to`, remember them ([`note_moved_in`]). Call before their
/// cache rows go.
pub fn note_move(conn: &rusqlite::Connection, user_hash: &str, from: &str, uids: &[u32], to: &str) {
    // Nor is it new mail for a webhook covering `to` (crate::webhooks::folders).
    crate::webhooks::note_left(conn, user_hash, from, uids);
    if uids.is_empty() || !db::mute::has_any(conn) || !leaves(conn, to) {
        return;
    }
    let Ok(mut stmt) = conn.prepare_cached("SELECT message_id FROM messages WHERE folder = ?1 AND uid = ?2") else { return };
    let ids: Vec<String> = uids
        .iter()
        .filter_map(|uid| stmt.query_row(rusqlite::params![from, uid], |r| r.get::<_, Option<String>>(0)).ok().flatten())
        .collect();
    note_moved_in(user_hash, ids);
}

/// Whether the user just moved this message in Rave.
pub fn was_moved_in(user_hash: &str, message_id: Option<&str>) -> bool {
    let Some(mid) = message_id else { return false };
    MOVED_IN
        .get(user_hash)
        .and_then(|m| m.get(mid).map(|at| at.elapsed() < MOVED_IN_TTL))
        .unwrap_or(false)
}

/// Whether newly stored mail of a muted conversation is a new reply that
/// leaves `folder` (see the module notes): not mail that came back or was
/// moved there, and only mail that arrived after the mute.
pub fn archives_new(
    conn: &rusqlite::Connection,
    user_hash: &str,
    folder: &str,
    h: &crate::imap::client::ImapMessageHeader,
) -> bool {
    let mid = h.message_id.as_deref();
    !crate::snooze::was_returned(user_hash, mid)
        && !was_moved_in(user_hash, mid)
        && !db::mute::cached_elsewhere(conn, folder, mid)
        && db::mute::is_muted(conn, mid, h.in_reply_to.as_deref(), h.references.as_deref(), Some(h.arrived.unwrap_or(h.date_epoch)))
}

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

/// Move these messages of `folder` (UID and Message-ID) to the archive and
/// mark them read there (read only, when `folder` is the archive). The move
/// comes first: what could not be moved stays as it was, unread. Their cache
/// rows go; the archive picks them up at its next sync. Returns how many
/// were moved. Errors are logged.
pub async fn archive(
    user_hash: &str,
    creds: &ImapCredentials,
    imap_client: &dyn ImapClient,
    db_pool_manager: &db::pool::DbPoolManager,
    folder: &str,
    messages: Vec<(u32, Option<String>)>,
) -> usize {
    if messages.is_empty() {
        return 0;
    }
    let uids: Vec<u32> = messages.iter().map(|(u, _)| *u).collect();
    let archive = match archive_folder(user_hash, creds, imap_client, db_pool_manager).await {
        Ok(a) => a,
        Err(e) => {
            tracing::warn!(error = %e, "Mute: no archive folder, muted mail stays unread");
            return 0;
        }
    };
    if archive == folder {
        if let Err(e) = imap_client.add_flags_bulk(creds, folder, &uids, &["\\Seen"]).await {
            tracing::warn!(error = %e, "Mute: could not mark muted mail read");
        }
        return 0;
    }
    let pairs = match imap_client.move_message_bulk(creds, folder, &uids, &archive).await {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(error = %e, "Mute: could not archive muted mail, it stays unread");
            return 0;
        }
    };
    // Read in the archive: the UIDs the server gave them (COPYUID), else
    // found by Message-ID.
    let mut moved: Vec<u32> = Vec::new();
    for (uid, mid) in &messages {
        match crate::imap::copyuid::lookup(&pairs, *uid) {
            Some(new) => moved.push(new),
            None => {
                if let Some(mid) = mid.as_deref().filter(|m| !m.trim().is_empty()) {
                    moved.extend(imap_client.find_uids_by_message_id(creds, &archive, mid).await.unwrap_or_default());
                }
            }
        }
    }
    moved.sort_unstable();
    moved.dedup();
    if !moved.is_empty()
        && let Err(e) = imap_client.add_flags_bulk(creds, &archive, &moved, &["\\Seen"]).await
    {
        tracing::warn!(error = %e, "Mute: archived muted mail, but could not mark it read");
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

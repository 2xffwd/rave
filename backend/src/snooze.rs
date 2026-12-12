//! Snooze: a conversation is moved to the "Snoozed" folder and comes back to
//! the folder it was in, unread, at a set time, with a push notification.
//!
//! - Snoozing (routes/snooze.rs) moves the messages on the IMAP server and
//!   records each one by Message-ID (UIDs change with every move) in the
//!   user's `snoozed_messages` table, with the folder to return to.
//! - Waking happens in the user's sync worker after each cycle
//!   ([`wake_due`]). The worker runs while a Rave window is open, and without
//!   one while the background watch holds the user's login: users with
//!   pending snoozes are watched like push or vacation users, and the watch's
//!   minute tick rings the worker as soon as a snooze is due (also right after
//!   a server restart, from the stored login). Without a stored login the
//!   snooze wakes at the next sync of the user's next session.
//! - A message moved or deleted out of the Snoozed folder by hand loses its
//!   snooze (see `db::snooze::cancel_for_uids`); one that is gone from the
//!   folder when its time comes is forgotten.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use dashmap::DashMap;

use crate::db;
use crate::db::snooze::Snooze;
use crate::imap::client::{ImapClient, ImapCredentials};
use crate::realtime::events::{EventBus, MailEvent};
use crate::search::engine::SearchEngine;

/// Name of the folder snoozed mail waits in, when the user has none yet.
pub const FOLDER: &str = "Snoozed";

/// How long a woken message stays exempt from filter rules, the vacation
/// responder and new-mail notifications (it is not new mail).
const RETURNED_TTL: Duration = Duration::from_secs(30 * 60);

/// One wake-up at a time per user (the worker, and Unsnooze from a request).
static LOCKS: LazyLock<DashMap<String, Arc<tokio::sync::Mutex<()>>>> = LazyLock::new(DashMap::new);

/// Message-IDs per user that were just moved back, so the sync that finds
/// them in INBOX does not treat them as new mail.
static RETURNED: LazyLock<DashMap<String, HashMap<String, Instant>>> = LazyLock::new(DashMap::new);

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

pub(crate) fn mark_returned(user_hash: &str, message_ids: impl IntoIterator<Item = String>) {
    let mut entry = RETURNED.entry(user_hash.to_string()).or_default();
    entry.retain(|_, at| at.elapsed() < RETURNED_TTL);
    for mid in message_ids {
        entry.insert(mid, Instant::now());
    }
}

/// Whether this message just came back from snooze (and is no new mail).
pub fn was_returned(user_hash: &str, message_id: Option<&str>) -> bool {
    let Some(mid) = message_id else { return false };
    RETURNED
        .get(user_hash)
        .and_then(|m| m.get(mid).map(|at| at.elapsed() < RETURNED_TTL))
        .unwrap_or(false)
}

/// The user's Snoozed folder from the cached folder list: one named
/// "Snoozed", at the top level or under any parent (`INBOX.Snoozed`).
pub fn find_folder(conn: &rusqlite::Connection) -> Option<String> {
    let folders = db::folders::get_all_folders(conn).ok()?;
    if let Some(f) = folders.iter().find(|f| f.name == FOLDER) {
        return Some(f.name.clone());
    }
    folders
        .iter()
        .find(|f| {
            let leaf = match f.delimiter.as_deref().and_then(|d| d.chars().next()) {
                Some(d) => f.name.rsplit(d).next().unwrap_or(&f.name),
                None => &f.name,
            };
            leaf.eq_ignore_ascii_case(FOLDER)
        })
        .map(|f| f.name.clone())
}

/// Which snoozes to wake.
pub enum Wake {
    /// Those whose time has come: back unread, with a notification.
    Due,
    /// These (Unsnooze, Undo): back as they are, without a notification.
    Now { snoozed_folder: String, message_ids: Vec<String> },
}

/// Snoozes that go back together: same Snoozed folder and destination.
fn group(snoozes: Vec<Snooze>) -> BTreeMap<(String, String), Vec<Snooze>> {
    let mut groups: BTreeMap<(String, String), Vec<Snooze>> = BTreeMap::new();
    for s in snoozes {
        groups.entry((s.snoozed_folder.clone(), s.original_folder.clone())).or_default().push(s);
    }
    groups
}

/// What the wake-up needs.
pub struct Ctx<'a> {
    pub user_hash: &'a str,
    pub creds: &'a ImapCredentials,
    pub imap_client: &'a dyn ImapClient,
    pub db_pool_manager: &'a db::pool::DbPoolManager,
    pub event_bus: &'a EventBus,
    pub search_engine: &'a Arc<SearchEngine>,
}

/// Move snoozed messages back. Returns how many were moved. Errors are
/// logged; what could not be moved stays snoozed and is tried again on the
/// next call.
pub async fn wake(ctx: Ctx<'_>, which: Wake) -> usize {
    let lock = LOCKS.entry(ctx.user_hash.to_string()).or_default().clone();
    let _one_at_a_time = lock.lock().await;
    let scheduled = matches!(which, Wake::Due);

    let snoozes = db::pool::with_user_db(ctx.db_pool_manager, ctx.user_hash, move |conn| match which {
        Wake::Due => db::snooze::due(conn, now()),
        Wake::Now { snoozed_folder, message_ids } => {
            let found = db::snooze::wake_now(conn, &snoozed_folder, &message_ids)?;
            db::snooze::get_many(conn, &snoozed_folder, &found)
        }
    })
    .await;
    let snoozes = match snoozes {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(error = %e, "Snooze: could not read the snoozes");
            return 0;
        }
    };
    if snoozes.is_empty() {
        return 0;
    }

    let mut moved_total = 0;
    for ((snoozed_folder, original_folder), rows) in group(snoozes) {
        moved_total += wake_group(&ctx, &snoozed_folder, &original_folder, rows, scheduled).await;
    }
    moved_total
}

async fn wake_group(ctx: &Ctx<'_>, snoozed_folder: &str, original_folder: &str, rows: Vec<Snooze>, scheduled: bool) -> usize {
    // Find each message in the Snoozed folder.
    let mut present: Vec<(Snooze, Vec<u32>)> = Vec::new();
    let mut gone: Vec<String> = Vec::new();
    for s in rows {
        match ctx.imap_client.find_uids_by_message_id(ctx.creds, snoozed_folder, &s.message_id).await {
            Ok(uids) if uids.is_empty() => gone.push(s.message_id.clone()),
            Ok(uids) => present.push((s, uids)),
            Err(e) => {
                // The Snoozed folder was deleted: its snoozes went with it.
                let folder = snoozed_folder.to_string();
                let folder_gone = db::pool::with_user_db(ctx.db_pool_manager, ctx.user_hash, move |conn| {
                    if db::folders::get_folder(conn, &folder)?.is_some() {
                        return Ok(false);
                    }
                    conn.execute("DELETE FROM snoozed_messages WHERE snoozed_folder = ?1", [&folder])
                        .map_err(|e| e.to_string())?;
                    Ok(true)
                })
                .await
                .unwrap_or(false);
                if folder_gone {
                    tracing::info!("Snooze: the Snoozed folder is gone, its snoozes forgotten");
                } else {
                    tracing::warn!(error = %e, "Snooze: could not search the Snoozed folder, will retry");
                }
                return 0;
            }
        }
    }
    if !gone.is_empty() {
        tracing::info!(count = gone.len(), "Snooze: messages no longer in the Snoozed folder, forgotten");
        let folder = snoozed_folder.to_string();
        let _ = db::pool::with_user_db(ctx.db_pool_manager, ctx.user_hash, move |conn| {
            db::snooze::remove(conn, &folder, &gone)
        })
        .await;
    }
    if present.is_empty() {
        return 0;
    }

    let uids: Vec<u32> = present.iter().flat_map(|(_, u)| u.iter().copied()).collect();
    let message_ids: Vec<String> = present.iter().map(|(s, _)| s.message_id.clone()).collect();
    // Marked before they land, so a sync that finds them first neither takes
    // them for new mail nor archives them again (a muted conversation).
    mark_returned(ctx.user_hash, message_ids.iter().cloned());
    let mut dest = original_folder.to_string();
    let copied = match ctx.imap_client.move_message_bulk(ctx.creds, snoozed_folder, &uids, &dest).await {
        Ok(pairs) => pairs,
        // The folder it came from may have been deleted or renamed since.
        Err(e) if dest == "INBOX" => {
            tracing::warn!(error = %e, "Snooze: could not move messages back, will retry");
            return 0;
        }
        Err(e) => {
            tracing::warn!(error = %e, folder = %dest, "Snooze: could not move back, trying INBOX");
            dest = "INBOX".to_string();
            match ctx.imap_client.move_message_bulk(ctx.creds, snoozed_folder, &uids, &dest).await {
                Ok(pairs) => pairs,
                Err(e) => {
                    tracing::warn!(error = %e, "Snooze: could not move messages back, will retry");
                    return 0;
                }
            }
        }
    };

    mark_returned(ctx.user_hash, message_ids.iter().cloned());

    // Unread again, and the new UIDs for the notification's link: from the
    // server's COPYUID, or else found by Message-ID.
    let mut new_uid: HashMap<String, u32> = HashMap::new();
    let mut new_uids: Vec<u32> = Vec::new();
    for (s, old) in &present {
        let mapped: Option<Vec<u32>> = old.iter().map(|u| crate::imap::copyuid::lookup(&copied, *u)).collect();
        let found = match mapped {
            Some(found) => found,
            None => ctx.imap_client.find_uids_by_message_id(ctx.creds, &dest, &s.message_id).await.unwrap_or_default(),
        };
        if let Some(&uid) = found.iter().max() {
            new_uid.insert(s.message_id.clone(), uid);
            new_uids.extend(found);
        }
    }
    if scheduled
        && !new_uids.is_empty()
        && let Err(e) = ctx.imap_client.remove_flags_bulk(ctx.creds, &dest, &new_uids, &["\\Seen"]).await
    {
        tracing::warn!(error = %e, "Snooze: could not mark woken messages unread");
    }

    {
        let snoozed_folder = snoozed_folder.to_string();
        let dest = dest.clone();
        let message_ids = message_ids.clone();
        let uids = uids.clone();
        let result = db::pool::with_user_db(ctx.db_pool_manager, ctx.user_hash, move |conn| {
            db::snooze::remove(conn, &snoozed_folder, &message_ids)?;
            for uid in &uids {
                db::messages::delete_message(conn, &snoozed_folder, *uid)?;
            }
            db::folders::refresh_unread_count(conn, &snoozed_folder)?;
            db::folders::invalidate_folder_freshness(conn, &dest)?;
            Ok(())
        })
        .await;
        if let Err(e) = result {
            tracing::warn!(error = %e, "Snooze: could not update the cache after waking");
        }
    }
    // The moved copies are indexed again when their folder syncs.
    crate::routes::messages::remove_from_search_index(ctx.search_engine, ctx.user_hash, snoozed_folder, uids.clone()).await;

    ctx.event_bus.publish(ctx.user_hash, MailEvent::FolderUpdated { folder: Some(snoozed_folder.to_string()) }).await;
    ctx.event_bus.publish(ctx.user_hash, MailEvent::FolderUpdated { folder: Some(dest.clone()) }).await;

    if scheduled && let Some(push) = crate::web_push::global() {
        // One notification per conversation.
        let mut seen_groups = std::collections::HashSet::new();
        for (s, _) in &present {
            if !seen_groups.insert(s.group_id.clone()) {
                continue;
            }
            let uid = new_uid.get(&s.message_id).copied();
            if let Err(e) = push.push_snoozed(ctx.user_hash, &s.group_id, &dest, uid, &s.subject).await {
                tracing::warn!(error = %e, "Snooze: push failed");
            }
        }
    }

    tracing::info!(count = uids.len(), scheduled, "Snooze: messages moved back");
    uids.len()
}

/// The sync worker's check after each cycle: wake what is due.
pub async fn wake_due(ctx: Ctx<'_>) -> usize {
    let user_hash = ctx.user_hash.to_string();
    let due = db::pool::with_user_db(ctx.db_pool_manager, &user_hash, |conn| Ok(db::snooze::has_due(conn, now())))
        .await
        .unwrap_or(false);
    if !due {
        return 0;
    }
    wake(ctx, Wake::Due).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(mid: &str, from: &str, to: &str) -> Snooze {
        Snooze {
            message_id: mid.into(),
            snoozed_folder: from.into(),
            original_folder: to.into(),
            wake_at: 0,
            subject: String::new(),
            group_id: "g".into(),
        }
    }

    #[test]
    fn groups_by_snoozed_and_original_folder() {
        let g = group(vec![s("a", "Snoozed", "INBOX"), s("b", "Snoozed", "Work"), s("c", "Snoozed", "INBOX")]);
        assert_eq!(g.len(), 2);
        assert_eq!(g[&("Snoozed".to_string(), "INBOX".to_string())].len(), 2);
    }

    #[test]
    fn returned_messages_are_not_new_mail() {
        mark_returned("u1", ["<a@x>".to_string()]);
        assert!(was_returned("u1", Some("<a@x>")));
        assert!(!was_returned("u1", Some("<b@x>")));
        assert!(!was_returned("u2", Some("<a@x>")));
        assert!(!was_returned("u1", None));
    }

    #[test]
    fn finds_a_nested_snoozed_folder() {
        let conn = crate::db::pool::open_test_db();
        db::folders::insert_folder_if_new(&conn, "INBOX", Some("."), "").unwrap();
        assert_eq!(find_folder(&conn), None);
        db::folders::insert_folder_if_new(&conn, "INBOX.Snoozed", Some("."), "").unwrap();
        assert_eq!(find_folder(&conn).as_deref(), Some("INBOX.Snoozed"));
        db::folders::insert_folder_if_new(&conn, "Snoozed", Some("."), "").unwrap();
        assert_eq!(find_folder(&conn).as_deref(), Some("Snoozed"));
    }
}

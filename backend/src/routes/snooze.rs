//! Snooze endpoints (see `crate::snooze`).
//!
//! - `GET  /api/snooze`           the user's Snoozed folder and snoozes
//! - `POST /api/snooze`           snooze conversations until a time
//! - `POST /api/snooze/unsnooze`  move snoozed conversations back now

use std::collections::HashSet;
use std::sync::Arc;

use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};

use crate::auth::session::SessionState;
use crate::db;
use crate::db::snooze::Snooze;
use crate::error::AppError;
use crate::folder_cipher::{FolderCipher, FolderId};
use crate::imap::client::ImapClient;
use crate::realtime::events::{EventBus, MailEvent};
use crate::routes::messages::{build_creds, remove_from_search_index};
use crate::search::engine::SearchEngine;
use crate::snooze;

#[derive(Deserialize)]
pub struct SnoozeRequest {
    /// The folder the messages are in.
    pub folder_id: FolderId,
    /// One UID per conversation (the list row); the whole conversation in
    /// that folder is snoozed.
    pub uids: Vec<u32>,
    /// When to wake, RFC 3339 (the client sends UTC).
    pub until: String,
}

#[derive(Deserialize)]
pub struct UnsnoozeRequest {
    /// Conversations in the Snoozed folder (list rows).
    #[serde(default)]
    pub uids: Vec<u32>,
    /// Or the Message-IDs a snooze answered with (Undo).
    #[serde(default)]
    pub message_ids: Vec<String>,
}

#[derive(Serialize)]
struct SnoozeItem {
    /// UID in the Snoozed folder, when the cache has the message.
    uid: Option<u32>,
    message_id: String,
    original_folder: String,
    /// RFC 3339, UTC.
    wake_at: String,
}

#[derive(Serialize)]
struct SnoozeListResponse {
    /// The Snoozed folder, once there is one.
    folder: Option<String>,
    items: Vec<SnoozeItem>,
}

fn rfc3339(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0)
        .unwrap_or_default()
        .format("%Y-%m-%dT%H:%M:%SZ")
        .to_string()
}

fn db_err(e: String) -> AppError {
    AppError::InternalError(format!("Database error: {e}"))
}

/// Parse the wake time; it must lie ahead.
pub(crate) fn parse_until(until: &str, now: i64) -> Result<i64, AppError> {
    let at = chrono::DateTime::parse_from_rfc3339(until)
        .map_err(|_| AppError::BadRequest("Invalid snooze time".to_string()))?
        .timestamp();
    if at <= now {
        return Err(AppError::BadRequest("The snooze time has already passed".to_string()));
    }
    Ok(at)
}

/// `GET /api/snooze`
pub async fn list_snoozes(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    let (folder, rows) = db::pool::with_user_db(&db_pool_manager, &session.user_hash, |conn| {
        Ok((snooze::find_folder(conn), db::snooze::list(conn)?))
    })
    .await
    .map_err(db_err)?;
    let items = rows
        .into_iter()
        .map(|(s, uid)| SnoozeItem {
            uid,
            message_id: s.message_id,
            original_folder: s.original_folder,
            wake_at: rfc3339(s.wake_at),
        })
        .collect();
    Ok(Json(SnoozeListResponse { folder, items }).into_response())
}

/// Where a new Snoozed folder goes: at the top level, or under INBOX on
/// servers that keep every folder there (`INBOX.Archive`, …).
fn new_folder_name(folders: &[db::folders::CachedFolder]) -> String {
    new_folder_named(folders, snooze::FOLDER)
}

/// Where a new folder `leaf` goes (the Snoozed folder, or an Archive Rave
/// makes): at the top level, or under INBOX on servers that keep every
/// folder there.
pub(crate) fn new_folder_named(folders: &[db::folders::CachedFolder], leaf: &str) -> String {
    let others: Vec<&db::folders::CachedFolder> = folders.iter().filter(|f| f.name != "INBOX").collect();
    if let Some(d) = folders.iter().find(|f| f.name == "INBOX").and_then(|f| f.delimiter.clone())
        && !others.is_empty()
        && others.iter().all(|f| f.name.starts_with(&format!("INBOX{d}")))
    {
        return format!("INBOX{d}{leaf}");
    }
    leaf.to_string()
}

/// `POST /api/snooze`
pub async fn snooze_messages(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Extension(search_engine): Extension<Arc<SearchEngine>>,
    Extension(event_bus): Extension<Arc<EventBus>>,
    Json(body): Json<SnoozeRequest>,
) -> Result<Response, AppError> {
    let now = snooze::now();
    let until = parse_until(&body.until, now)?;
    if body.uids.is_empty() {
        return Err(AppError::BadRequest("Nothing to snooze".to_string()));
    }
    let folder = FolderCipher::new(&session.folder_key).decrypt(&body.folder_id)?;
    let creds = build_creds(&session);

    // Each conversation's messages in the folder, and the Snoozed folder.
    let (threads, snoozed, folders) = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let folder = folder.clone();
        let uids = body.uids.clone();
        move |conn| {
            let mut seen = HashSet::new();
            let mut threads = Vec::new();
            for uid in uids {
                if seen.contains(&uid) {
                    continue;
                }
                let members: Vec<db::snooze::Member> = db::snooze::conversation(conn, &folder, uid)?
                    .into_iter()
                    .filter(|m| seen.insert(m.uid))
                    .collect();
                if !members.is_empty() {
                    threads.push(members);
                }
            }
            Ok((threads, snooze::find_folder(conn), db::folders::get_all_folders(conn)?))
        }
    })
    .await
    .map_err(db_err)?;

    // Messages without a Message-ID could never be found again: left where they are.
    let mut rows: Vec<Snooze> = Vec::new();
    let mut uids: Vec<u32> = Vec::new();
    for members in &threads {
        let group_id = uuid::Uuid::new_v4().to_string();
        let subject = members.first().map(|m| m.subject.clone()).unwrap_or_default();
        for m in members {
            let Some(mid) = &m.message_id else { continue };
            uids.push(m.uid);
            rows.push(Snooze {
                message_id: mid.clone(),
                snoozed_folder: String::new(),
                original_folder: folder.clone(),
                wake_at: until,
                subject: subject.clone(),
                group_id: group_id.clone(),
            });
        }
    }
    if rows.is_empty() {
        return Err(AppError::BadRequest("This message cannot be snoozed (it has no Message-ID)".to_string()));
    }

    // Snoozed again from the Snoozed folder: only the time changes.
    if snoozed.as_deref() == Some(folder.as_str()) {
        let message_ids: Vec<String> = rows.iter().map(|r| r.message_id.clone()).collect();
        db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
            let folder = folder.clone();
            let message_ids = message_ids.clone();
            move |conn| {
                let existing = db::snooze::get_many(conn, &folder, &message_ids)?;
                let updated: Vec<Snooze> = rows
                    .into_iter()
                    .map(|mut r| {
                        let old = existing.iter().find(|e| e.message_id == r.message_id);
                        r.original_folder = old.map(|e| e.original_folder.clone()).unwrap_or_else(|| "INBOX".to_string());
                        if let Some(old) = old {
                            r.group_id = old.group_id.clone();
                        }
                        r.snoozed_folder = folder.clone();
                        r
                    })
                    .collect();
                db::snooze::add(conn, &updated, now)
            }
        })
        .await
        .map_err(db_err)?;
        return Ok(Json(serde_json::json!({ "folder": folder, "message_ids": message_ids, "until": rfc3339(until) })).into_response());
    }

    // Create (and subscribe) the Snoozed folder on first use.
    let snoozed = match snoozed {
        Some(f) => f,
        None => {
            let name = new_folder_name(&folders);
            if let Err(e) = imap_client.create_folder(&creds, &name).await {
                // It may exist without being in the cached list (not subscribed).
                tracing::info!(error = %e, "Snooze: creating the Snoozed folder failed, subscribing instead");
                imap_client
                    .subscribe_folder(&creds, &name, true)
                    .await
                    .map_err(|e| AppError::ServiceUnavailable(format!("Could not create the Snoozed folder: {e}")))?;
            }
            let delimiter = folders.iter().find(|f| f.name == "INBOX").and_then(|f| f.delimiter.clone());
            db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
                let name = name.clone();
                move |conn| db::folders::insert_folder_if_new(conn, &name, delimiter.as_deref(), "")
            })
            .await
            .map_err(db_err)?;
            name
        }
    };
    if snoozed == folder {
        return Err(AppError::BadRequest("Already snoozed".to_string()));
    }

    imap_client
        .move_message_bulk(&creds, &folder, &uids, &snoozed)
        .await
        .map_err(|e| AppError::ServiceUnavailable(format!("IMAP error: {e}")))?;

    remove_from_search_index(&search_engine, &session.user_hash, &folder, uids.clone()).await;

    let message_ids: Vec<String> = rows.iter().map(|r| r.message_id.clone()).collect();
    db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let folder = folder.clone();
        let snoozed = snoozed.clone();
        let uids = uids.clone();
        let user = session.user_hash.clone();
        move |conn| {
            let rows: Vec<Snooze> = rows.into_iter().map(|mut r| { r.snoozed_folder = snoozed.clone(); r }).collect();
            db::snooze::add(conn, &rows, now)?;
            crate::webhooks::note_left(conn, &user, &folder, &uids);
            for uid in &uids {
                db::messages::delete_message(conn, &folder, *uid)?;
            }
            db::folders::refresh_unread_count(conn, &folder)?;
            db::folders::invalidate_folder_freshness(conn, &snoozed)?;
            Ok(())
        }
    })
    .await
    .map_err(db_err)?;

    db_pool_manager.stats().add(&session.user_hash, crate::internal_stats::Key::Snoozed, message_ids.len() as u64);
    event_bus.publish(&session.user_hash, MailEvent::FolderUpdated { folder: Some(snoozed.clone()) }).await;

    Ok(Json(serde_json::json!({ "folder": snoozed, "message_ids": message_ids, "until": rfc3339(until) })).into_response())
}

/// `POST /api/snooze/unsnooze`
pub async fn unsnooze_messages(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Extension(search_engine): Extension<Arc<SearchEngine>>,
    Extension(event_bus): Extension<Arc<EventBus>>,
    Json(body): Json<UnsnoozeRequest>,
) -> Result<Response, AppError> {
    let creds = build_creds(&session);
    let (snoozed_folder, message_ids) = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        let Some(folder) = snooze::find_folder(conn) else {
            return Ok((None, Vec::new()));
        };
        let mut ids: Vec<String> = body.message_ids;
        let mut from_rows: Vec<(String, String)> = Vec::new();
        for uid in body.uids {
            for m in db::snooze::conversation(conn, &folder, uid)? {
                if let Some(mid) = m.message_id {
                    from_rows.push((mid, m.subject));
                }
            }
        }
        // A message put in the Snoozed folder by hand has no snooze: it goes to INBOX.
        let row_ids: Vec<String> = from_rows.iter().map(|(m, _)| m.clone()).collect();
        let known: HashSet<String> = db::snooze::get_many(conn, &folder, &row_ids)?.into_iter().map(|s| s.message_id).collect();
        let group_id = uuid::Uuid::new_v4().to_string();
        let missing: Vec<Snooze> = from_rows
            .iter()
            .filter(|(m, _)| !known.contains(m))
            .map(|(m, subject)| Snooze {
                message_id: m.clone(),
                snoozed_folder: folder.clone(),
                original_folder: "INBOX".to_string(),
                wake_at: 0,
                subject: subject.clone(),
                group_id: group_id.clone(),
            })
            .collect();
        db::snooze::add(conn, &missing, snooze::now())?;
        ids.extend(row_ids);
        ids.sort();
        ids.dedup();
        Ok((Some(folder), ids))
    })
    .await
    .map_err(db_err)?;

    let Some(snoozed_folder) = snoozed_folder else {
        return Ok(Json(serde_json::json!({ "moved": 0 })).into_response());
    };
    let moved = snooze::wake(
        snooze::Ctx {
            user_hash: &session.user_hash,
            creds: &creds,
            imap_client: imap_client.as_ref(),
            db_pool_manager: &db_pool_manager,
            event_bus: &event_bus,
            search_engine: &search_engine,
        },
        snooze::Wake::Now { snoozed_folder, message_ids },
    )
    .await;
    Ok(Json(serde_json::json!({ "moved": moved })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str, delimiter: &str) -> db::folders::CachedFolder {
        db::folders::CachedFolder {
            name: name.to_string(),
            delimiter: Some(delimiter.to_string()),
            parent: None,
            flags: String::new(),
            is_subscribed: true,
            total_count: 0,
            unread_count: 0,
            uid_validity: 0,
            highest_modseq: 0,
        }
    }

    #[test]
    fn wake_time_must_lie_ahead() {
        let now = 1_765_000_000;
        assert!(parse_until("2025-12-06T07:00:00Z", now).is_ok());
        assert!(parse_until("2020-01-01T00:00:00Z", now).is_err());
        assert!(parse_until("tomorrow", now).is_err());
    }

    #[test]
    fn new_snoozed_folder_follows_the_server_layout() {
        assert_eq!(new_folder_name(&[folder("INBOX", "/"), folder("Archive", "/")]), "Snoozed");
        assert_eq!(new_folder_name(&[folder("INBOX", "."), folder("INBOX.Archive", ".")]), "INBOX.Snoozed");
        assert_eq!(new_folder_name(&[folder("INBOX", ".")]), "Snoozed");
    }
}

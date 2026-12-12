//! Mute endpoints (see `crate::mute`).
//!
//! - `GET  /api/mute`         muted conversations, with their cached messages
//! - `POST /api/mute`         mute conversations (list rows); in the inbox they are archived
//! - `POST /api/mute/unmute`  unmute, optionally moving archived messages back (Undo)

use std::collections::HashSet;
use std::sync::Arc;

use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};

use crate::auth::session::SessionState;
use crate::db;
use crate::error::AppError;
use crate::folder_cipher::{FolderCipher, FolderId};
use crate::imap::client::ImapClient;
use crate::realtime::events::{EventBus, MailEvent};
use crate::routes::messages::{build_creds, remove_from_search_index};
use crate::search::engine::SearchEngine;

/// The most cached messages of muted conversations listed (newest first).
const MAX_LISTED: u32 = 2000;

#[derive(Deserialize)]
pub struct MuteRequest {
    /// The folder the rows are in.
    pub folder_id: FolderId,
    /// One UID per conversation (the list row).
    pub uids: Vec<u32>,
}

#[derive(Deserialize)]
pub struct UnmuteRequest {
    /// Conversations by key (from `GET /api/mute`).
    #[serde(default)]
    pub thread_ids: Vec<String>,
    /// Or by list rows of this folder.
    pub folder_id: Option<FolderId>,
    #[serde(default)]
    pub uids: Vec<u32>,
    /// Undo: these messages (Message-IDs a mute answered with) go back from
    /// the archive to `folder_id` (INBOX without one).
    #[serde(default)]
    pub restore_message_ids: Vec<String>,
}

#[derive(Serialize)]
struct MutedMessage {
    folder: String,
    uid: u32,
}

#[derive(Serialize)]
struct MutedItem {
    thread_id: String,
    subject: String,
    /// RFC 3339, UTC.
    muted_at: String,
    messages: Vec<MutedMessage>,
}

fn db_err(e: String) -> AppError {
    AppError::InternalError(format!("Database error: {e}"))
}

fn rfc3339(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0).unwrap_or_default().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

/// `GET /api/mute`
pub async fn list_muted(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    let (threads, messages) = db::pool::with_user_db(&db_pool_manager, &session.user_hash, |conn| {
        Ok((db::mute::list(conn)?, db::mute::muted_messages(conn, MAX_LISTED)?))
    })
    .await
    .map_err(db_err)?;
    let items: Vec<MutedItem> = threads
        .into_iter()
        .map(|t| MutedItem {
            messages: messages
                .iter()
                .filter(|(id, _, _)| *id == t.thread_id)
                .map(|(_, folder, uid)| MutedMessage { folder: folder.clone(), uid: *uid })
                .collect(),
            thread_id: t.thread_id,
            subject: t.subject,
            muted_at: rfc3339(t.created_at),
        })
        .collect();
    Ok(Json(serde_json::json!({ "threads": items })).into_response())
}

/// `POST /api/mute`
pub async fn mute_conversations(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Extension(search_engine): Extension<Arc<SearchEngine>>,
    Extension(event_bus): Extension<Arc<EventBus>>,
    Json(body): Json<MuteRequest>,
) -> Result<Response, AppError> {
    if body.uids.is_empty() {
        return Err(AppError::BadRequest("Nothing to mute".to_string()));
    }
    let folder = FolderCipher::new(&session.folder_key).decrypt(&body.folder_id)?;
    let now = chrono::Utc::now().timestamp();

    // Each row's conversation, muted; and in the inbox, its messages there.
    let (thread_ids, members, leaves) = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let folder = folder.clone();
        let uids = body.uids.clone();
        move |conn| {
            let leaves = crate::mute::leaves(conn, &folder);
            let mut thread_ids: Vec<String> = Vec::new();
            let mut members: Vec<db::snooze::Member> = Vec::new();
            let mut seen = HashSet::new();
            for uid in uids {
                let Some((thread, subject)) = db::mute::thread_of(conn, &folder, uid)? else { continue };
                db::mute::mute(conn, &thread, &subject, now)?;
                if !thread_ids.contains(&thread) {
                    thread_ids.push(thread);
                }
                if leaves {
                    members.extend(db::snooze::conversation(conn, &folder, uid)?.into_iter().filter(|m| seen.insert(m.uid)));
                }
            }
            Ok((thread_ids, members, leaves))
        }
    })
    .await
    .map_err(db_err)?;
    if thread_ids.is_empty() {
        return Err(AppError::BadRequest("This conversation cannot be muted (its messages have no Message-ID)".to_string()));
    }

    let mut archived: Vec<String> = Vec::new();
    if leaves && !members.is_empty() {
        let creds = build_creds(&session);
        let uids: Vec<u32> = members.iter().map(|m| m.uid).collect();
        let messages = members.iter().map(|m| (m.uid, m.message_id.clone())).collect();
        let moved = crate::mute::archive(&session.user_hash, &creds, imap_client.as_ref(), &db_pool_manager, &folder, messages).await;
        if moved > 0 {
            archived = members.iter().filter_map(|m| m.message_id.clone()).collect();
            remove_from_search_index(&search_engine, &session.user_hash, &folder, uids).await;
            event_bus.publish(&session.user_hash, MailEvent::FolderUpdated { folder: Some(folder.clone()) }).await;
        }
    }
    Ok(Json(serde_json::json!({ "thread_ids": thread_ids, "archived_message_ids": archived })).into_response())
}

/// `POST /api/mute/unmute`
pub async fn unmute_conversations(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Extension(event_bus): Extension<Arc<EventBus>>,
    Json(body): Json<UnmuteRequest>,
) -> Result<Response, AppError> {
    let folder = body.folder_id.as_ref().map(|f| FolderCipher::new(&session.folder_key).decrypt(f)).transpose()?;
    let restore = body.restore_message_ids;
    let (unmuted, archive) = db::pool::with_user_db(&db_pool_manager, &session.user_hash, {
        let folder = folder.clone();
        let mut ids = body.thread_ids;
        let uids = body.uids;
        let want_archive = !restore.is_empty();
        move |conn| {
            if let Some(folder) = &folder {
                for uid in uids {
                    if let Some((thread, _)) = db::mute::thread_of(conn, folder, uid)? {
                        ids.push(thread);
                    }
                }
            }
            ids.sort();
            ids.dedup();
            let archive = if want_archive { crate::tag_jobs::find_archive(&db::folders::get_all_folders(conn)?) } else { None };
            Ok((db::mute::unmute(conn, &ids)?, archive))
        }
    })
    .await
    .map_err(db_err)?;

    let mut restored = 0;
    if let Some(archive) = archive {
        let dest = folder.unwrap_or_else(|| "INBOX".to_string());
        let creds = build_creds(&session);
        let mut uids: Vec<u32> = Vec::new();
        for mid in restore.iter().take(500) {
            match imap_client.find_uids_by_message_id(&creds, &archive, mid).await {
                Ok(found) => uids.extend(found),
                Err(e) => tracing::warn!(error = %e, "Unmute: could not search the archive"),
            }
        }
        uids.sort_unstable();
        uids.dedup();
        if !uids.is_empty() && dest != archive {
            imap_client
                .move_message_bulk(&creds, &archive, &uids, &dest)
                .await
                .map_err(|e| AppError::ServiceUnavailable(format!("IMAP error: {e}")))?;
            restored = uids.len();
            let (a, d) = (archive.clone(), dest.clone());
            db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
                for uid in &uids {
                    db::messages::delete_message(conn, &a, *uid)?;
                }
                db::folders::refresh_unread_count(conn, &a)?;
                db::folders::invalidate_folder_freshness(conn, &d)
            })
            .await
            .map_err(db_err)?;
            event_bus.publish(&session.user_hash, MailEvent::FolderUpdated { folder: Some(archive) }).await;
            event_bus.publish(&session.user_hash, MailEvent::FolderUpdated { folder: Some(dest) }).await;
        }
    }
    Ok(Json(serde_json::json!({ "unmuted": unmuted, "restored": restored })).into_response())
}

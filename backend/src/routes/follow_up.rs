//! Follow-up reminder endpoints (see `crate::follow_up`).
//!
//! - `GET    /api/follow-ups`       the reminders, waiting or brought back
//! - `POST   /api/follow-ups`       remind about a sent message if no reply in N days
//! - `DELETE /api/follow-ups/{id}`  cancel a reminder, or dismiss its note

use std::sync::Arc;

use axum::extract::Path;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};

use crate::auth::session::SessionState;
use crate::db;
use crate::db::follow_up::{DAY, FollowUp, SentCopy, SentFollowUp};
use crate::error::AppError;
use crate::folder_cipher::{FolderCipher, FolderId};

#[derive(Deserialize)]
pub struct FollowUpRequest {
    /// The folder the sent message is in.
    pub folder_id: FolderId,
    pub uid: u32,
    /// Remind if no reply in this many days (1 to `follow_up::MAX_DAYS`).
    pub days: i64,
}

#[derive(Serialize)]
pub struct FollowUpItem {
    id: String,
    message_id: Option<String>,
    subject: String,
    days: i64,
    /// RFC 3339, UTC.
    remind_at: Option<String>,
    /// When the message came back to the inbox (RFC 3339); None while waiting.
    returned_at: Option<String>,
    /// Where the cached message is: the inbox once back, else where it was
    /// sent from (for the list's labels).
    folder: Option<String>,
    uid: Option<u32>,
}

fn rfc3339(secs: i64) -> String {
    chrono::DateTime::from_timestamp(secs, 0).unwrap_or_default().format("%Y-%m-%dT%H:%M:%SZ").to_string()
}

fn db_err(e: String) -> AppError {
    AppError::InternalError(format!("Database error: {e}"))
}

fn item(conn: &rusqlite::Connection, f: FollowUp, own: &[String]) -> FollowUpItem {
    let at = match db::follow_up::locate(conn, &f, own) {
        db::follow_up::Located::At(folder, uid) => Some((folder, uid)),
        _ => None,
    };
    FollowUpItem {
        id: f.id,
        message_id: f.message_id,
        subject: f.subject,
        days: f.days,
        remind_at: f.remind_at.map(rfc3339),
        returned_at: f.returned_at.map(rfc3339),
        folder: at.as_ref().map(|(folder, _)| folder.clone()),
        uid: at.map(|(_, uid)| uid),
    }
}

/// `GET /api/follow-ups`
pub async fn list_follow_ups(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    let login = session.email.clone();
    let items = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        let own = db::follow_up::own_addresses(conn, &login);
        Ok(db::follow_up::list(conn)?.into_iter().map(|f| item(conn, f, &own)).collect::<Vec<_>>())
    })
    .await
    .map_err(db_err)?;
    Ok(Json(serde_json::json!({ "items": items })).into_response())
}

/// `POST /api/follow-ups`
pub async fn add_follow_up(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Json(body): Json<FollowUpRequest>,
) -> Result<Response, AppError> {
    let days = crate::routes::send::follow_up_days(Some(body.days))?.unwrap_or(1);
    let folder = FolderCipher::new(&session.folder_key).decrypt(&body.folder_id)?;
    let now = chrono::Utc::now().timestamp();
    let login = session.email.clone();
    let saved = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        let folder_row = db::folders::get_folder(conn, &folder)?;
        let flags = folder_row.as_ref().map_or("", |f| f.flags.as_str());
        if crate::folder_kind::flags_mark_junk_or_trash(flags) || crate::folder_kind::is_junk_or_trash_name(&folder) {
            return Ok(Err("A message in the trash or spam folder cannot get a reminder"));
        }
        let row: Option<(Option<String>, Option<String>, String, i64)> = conn
            .query_row(
                "SELECT message_id, thread_id, subject, COALESCE(arrived_epoch, date_epoch) FROM messages WHERE folder = ?1 AND uid = ?2",
                rusqlite::params![folder, body.uid],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        let Some((Some(mid), thread, subject, sent)) = row.filter(|r| r.0.as_deref().is_some_and(|m| !m.trim().is_empty())) else {
            return Ok(Err("This message cannot get a reminder (it has no Message-ID)"));
        };
        // About this very message: where it is now.
        let copy = SentCopy { folder: folder.clone(), uid: body.uid, uid_validity: folder_row.map_or(0, |f| f.uid_validity) };
        // Replies already there count from when the message was sent.
        let sent_at = if sent > 0 && sent <= now { sent } else { now };
        let f = db::follow_up::add_sent(conn, &SentFollowUp { message_id: &mid, thread_id: thread.as_deref(), subject: &subject, days, sent_at, remind_at: now + days * DAY, copy: Some(&copy) }, now)?;
        let own = db::follow_up::own_addresses(conn, &login);
        Ok(Ok(item(conn, f, &own)))
    })
    .await
    .map_err(db_err)?;
    let saved = saved.map_err(|why| AppError::BadRequest(why.to_string()))?;
    db_pool_manager.stats().bump(&session.user_hash, crate::internal_stats::Key::FollowUps);
    Ok(Json(saved).into_response())
}

/// `DELETE /api/follow-ups/{id}`
pub async fn remove_follow_up(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let n = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| db::follow_up::remove(conn, &id))
        .await
        .map_err(db_err)?;
    if n == 0 {
        return Err(AppError::NotFound("No such reminder".to_string()));
    }
    Ok(Json(serde_json::json!({ "removed": n })).into_response())
}

//! Settings of "Empty Trash and Junk automatically" (see `crate::auto_empty`).

use std::sync::Arc;

use axum::extract::Query;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;

use crate::auth::session::SessionState;
use crate::auto_empty::Kind;
use crate::db;
use crate::error::AppError;
use crate::imap::client::ImapClient;

/// Both periods in days; absent or null: off.
#[derive(Debug, Deserialize)]
pub struct Periods {
    #[serde(default)]
    pub trash_days: Option<u32>,
    #[serde(default)]
    pub junk_days: Option<u32>,
}

fn check(p: &Periods) -> Result<(), AppError> {
    if db::auto_empty::valid_days(p.trash_days) && db::auto_empty::valid_days(p.junk_days) {
        Ok(())
    } else {
        Err(AppError::BadRequest(format!("Days must be one of {:?}", db::auto_empty::DAYS)))
    }
}

/// `GET /api/settings/auto-empty`: both periods and what the last run did.
pub async fn get_settings(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
) -> Result<Response, AppError> {
    let s = db::pool::with_user_db(&db_pool_manager, &session.user_hash, db::auto_empty::get)
        .await
        .map_err(AppError::InternalError)?;
    Ok(Json(s).into_response())
}

/// `PUT /api/settings/auto-empty` `{trash_days, junk_days}`. The web app
/// shows the preview and asks first when a folder is turned on or shortened.
pub async fn update_settings(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Json(body): Json<Periods>,
) -> Result<Response, AppError> {
    check(&body)?;
    let s = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        db::auto_empty::set(conn, body.trash_days, body.junk_days)
    })
    .await
    .map_err(AppError::InternalError)?;
    Ok(Json(s).into_response())
}

/// `GET /api/settings/auto-empty/preview?trash_days=7&junk_days=30`: per
/// folder given a period, how many messages would be deleted for good now
/// with it. Read-only; the same folders, dates and cutoff as the daily job.
pub async fn preview(
    Extension(session): Extension<SessionState>,
    Extension(imap_client): Extension<Arc<dyn ImapClient>>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Query(q): Query<Periods>,
) -> Result<Response, AppError> {
    check(&q)?;
    let periods: Vec<(Kind, u32)> = [(Kind::Trash, q.trash_days), (Kind::Junk, q.junk_days)]
        .into_iter()
        .filter_map(|(k, d)| d.map(|d| (k, d)))
        .collect();
    let creds = session.imap_creds();
    let folders = crate::auto_empty::preview(imap_client.as_ref(), &creds, &db_pool_manager, &session.user_hash, &periods, chrono::Utc::now())
        .await
        .map_err(AppError::InternalError)?;
    Ok(Json(serde_json::json!({ "folders": folders })).into_response())
}

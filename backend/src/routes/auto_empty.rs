//! Settings of "Empty Trash and Junk automatically" (see `crate::auto_empty`).

use std::sync::Arc;

use axum::extract::Query;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;

use crate::auth::session::SessionState;
use crate::auto_empty::Kind;
use crate::db;
use crate::error::{codes, AppError};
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

/// The preview's cutoff day per folder (see `FolderPreview::cutoff`).
#[derive(Debug, Default, Deserialize)]
pub struct Previewed {
    #[serde(default)]
    pub trash: Option<String>,
    #[serde(default)]
    pub junk: Option<String>,
}

/// A change: the new periods, the stored ones it was made from, and for
/// each folder turned on or shortened the cutoff of the preview shown.
#[derive(Debug, Deserialize)]
pub struct Update {
    #[serde(flatten)]
    pub periods: Periods,
    #[serde(default)]
    pub was: Option<Periods>,
    #[serde(default)]
    pub previewed: Previewed,
}

enum Refused {
    /// The stored periods are not the ones the change was made from.
    Changed,
    /// A folder turned on or shortened without its preview.
    NotPreviewed,
}

/// `PUT /api/settings/auto-empty` `{trash_days, junk_days, was: {trash_days,
/// junk_days}, previewed: {trash?, junk?}}`. Taken only when `was` is what is
/// stored (409 `AUTO_EMPTY_CHANGED`: a page left open with old settings),
/// and a folder turned on or shortened only with the cutoff day of today's
/// preview for that period (409 `AUTO_EMPTY_NOT_PREVIEWED`): the web app
/// shows the preview and asks first.
pub async fn update_settings(
    Extension(session): Extension<SessionState>,
    Extension(db_pool_manager): Extension<Arc<db::pool::DbPoolManager>>,
    Json(body): Json<Update>,
) -> Result<Response, AppError> {
    check(&body.periods)?;
    let was = body.was.ok_or_else(|| AppError::BadRequest("The settings the change was made from are missing".into()))?;
    let now = chrono::Utc::now();
    let (trash, junk) = (body.periods.trash_days, body.periods.junk_days);
    let previewed = body.previewed;
    let r = db::pool::with_user_db(&db_pool_manager, &session.user_hash, move |conn| {
        let tx = db::write_tx(conn).map_err(|e| format!("Transaction error: {e}"))?;
        let cur = db::auto_empty::get(&tx)?;
        if (cur.trash_days, cur.junk_days) != (was.trash_days, was.junk_days) {
            return Ok(Err(Refused::Changed));
        }
        for (old, new, seen) in [(cur.trash_days, trash, &previewed.trash), (cur.junk_days, junk, &previewed.junk)] {
            if let Some(days) = new.filter(|_| db::auto_empty::tightened(old, new))
                && !crate::auto_empty::previewed(seen.as_deref(), now, days)
            {
                return Ok(Err(Refused::NotPreviewed));
            }
        }
        let s = db::auto_empty::set(&tx, trash, junk)?;
        tx.commit().map_err(|e| format!("Transaction commit error: {e}"))?;
        Ok(Ok(s))
    })
    .await
    .map_err(AppError::InternalError)?;
    match r {
        Ok(s) => Ok(Json(s).into_response()),
        Err(Refused::Changed) => Err(AppError::Status {
            status: StatusCode::CONFLICT,
            code: codes::AUTO_EMPTY_CHANGED,
            message: "The settings were changed meanwhile (in another window?); look at them again".into(),
        }),
        Err(Refused::NotPreviewed) => Err(AppError::Status {
            status: StatusCode::CONFLICT,
            code: codes::AUTO_EMPTY_NOT_PREVIEWED,
            message: "Look at what would be deleted right away first".into(),
        }),
    }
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

//! Imports into Files (issue #79, `crate::files_import`): a Google
//! account's Drive, or a Google Takeout archive. Behind the Files switch
//! (`routes::files::guard`).
//!
//! - `GET    /api/files/import`               the imports with their progress and summaries
//! - `POST   /api/files/import/drive`         import (or run again) a Google account's Drive
//!   (`account_id`, `shared`, `folder`, `shared_folder`); `needs_scope`: approve
//!   access at Google first (`/api/calendar/google/connect?drive=1`)
//! - `POST   /api/files/import/takeout?name=&folder=` a Takeout archive as the raw body
//!   (at most `FILES_MAX_UPLOAD_MB`), unpacked in the background
//! - `POST   /api/files/import/{id}/stop`     stop (what was imported stays)
//! - `POST   /api/files/import/{id}/resume`   go on where it stood
//! - `DELETE /api/files/import/{id}`          forget a finished or stopped import (its archive goes)

use axum::body::Body;
use axum::extract::{Path, Query};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};

use super::AppServices;
use crate::auth::session::SessionState;
use crate::error::AppError;
use crate::files::names;
use crate::files_import::{self as fi, FilesImportView, codes, db as idb};

fn status(status: StatusCode, code: &'static str, message: impl Into<String>) -> AppError {
    AppError::Status { status, code, message: message.into() }.with_code(code)
}

fn env(services: &AppServices) -> fi::Env {
    fi::Env::new(services.config.clone(), services.db_pool_manager.clone(), services.server_db.clone(), services.event_bus.clone())
}

async fn db<T: Send + 'static>(
    services: &AppServices,
    session: &SessionState,
    f: impl FnOnce(&rusqlite::Connection) -> Result<T, String> + Send + 'static,
) -> Result<T, AppError> {
    if services.db_pool_manager.gate().is_deleted(&session.user_hash) {
        return Err(AppError::NotFound("This user's data is being removed".into()));
    }
    crate::db::pool::with_user_db(&services.db_pool_manager, &session.user_hash, f).await.map_err(AppError::InternalError)
}

fn busy() -> AppError {
    status(StatusCode::CONFLICT, codes::BUSY, "Another import is running; one at a time")
}

fn not_found() -> AppError {
    status(StatusCode::NOT_FOUND, crate::routes::files::codes::NOT_FOUND, "No such import")
}

/// A folder name from the browser (in the user's language), or the default.
fn folder_name(raw: Option<&str>, default: String) -> Result<String, AppError> {
    match raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(n) => names::clean_name(n)
            .map_err(|e| AppError::BadRequest("This name cannot be used".into()).with_code(crate::routes::files::codes::BAD_NAME).with_detail(e.detail())),
        None => Ok(default),
    }
}

/// Make `files/import` (marks the user for the resume at start), never the
/// user's directory itself, nor theirs in a `FILES_DIR` that is not there
/// ([`crate::files::store::Store::ensure_root`]).
async fn ensure_import_dir(services: &AppServices, session: &SessionState) {
    if let Some(store) = crate::files::store::Store::of(&services.config, &session.user_hash)
        && store.ensure_root().await.is_ok()
    {
        let _ = tokio::fs::create_dir_all(store.root().join(crate::files_import::DIR)).await;
    }
}

async fn view_of(services: &AppServices, session: &SessionState, id: i64) -> Result<FilesImportView, AppError> {
    db(services, session, move |c| match idb::job(c, id)? {
        Some(j) => fi::view(c, &j).map(Some),
        None => Ok(None),
    })
    .await?
    .ok_or_else(not_found)
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FilesImportListResponse {
    pub jobs: Vec<FilesImportView>,
    /// Google accounts are set up on this server (the Drive import needs them).
    pub google_configured: bool,
    /// The largest Takeout archive one upload may bring (`FILES_MAX_UPLOAD_MB`).
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub max_archive_bytes: u64,
}

pub async fn list(Extension(session): Extension<SessionState>, services: AppServices) -> Result<Response, AppError> {
    let jobs = db(&services, &session, fi::views).await?;
    Ok(Json(FilesImportListResponse {
        jobs,
        google_configured: crate::calendar::google::global().is_some(),
        max_archive_bytes: crate::files::max_upload_bytes(&services.config),
    })
    .into_response())
}

#[derive(Debug, Deserialize, Default)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct DriveImportBody {
    /// The connected Google account (`/api/calendar/google`).
    #[cfg_attr(feature = "ts-export", ts(type = "number"))]
    pub account_id: i64,
    /// Also bring "Shared with me" (into a folder of its own).
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub shared: Option<bool>,
    /// The top folder's name ("Google Drive (imported 2026-12-14)"), in the user's language.
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub folder: Option<String>,
    /// The Shared with me folder's name.
    #[serde(default)]
    #[cfg_attr(feature = "ts-export", ts(optional))]
    pub shared_folder: Option<String>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct FilesImportStartResponse {
    /// Google has not granted Drive access yet: approve it at Google, then start again.
    pub needs_scope: bool,
    pub job: Option<FilesImportView>,
}

/// `POST /api/files/import/drive`: import a connected Google account's
/// Drive, or run its import again (only what is new or changed comes).
pub async fn start_drive(Extension(session): Extension<SessionState>, services: AppServices, Json(body): Json<DriveImportBody>) -> Result<Response, AppError> {
    if crate::calendar::google::global().is_none() {
        return Err(status(StatusCode::SERVICE_UNAVAILABLE, codes::NO_GOOGLE, "Google accounts are not set up on this server"));
    }
    let now = fi::now();
    let root = folder_name(body.folder.as_deref(), fi::default_root_name(now))?;
    let shared_root = folder_name(body.shared_folder.as_deref(), fi::SHARED_NAME.to_string())?;
    let account = body.account_id;
    let found = db(&services, &session, move |c| {
        use rusqlite::OptionalExtension;
        c.query_row("SELECT email, scopes FROM google_accounts WHERE id = ?1", [account], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))
            .optional()
            .map_err(|e| e.to_string())
    })
    .await?;
    let Some((email, scopes)) = found else { return Err(AppError::NotFound("No such Google account".into())) };
    if scopes.is_some() && !fi::drive::has_drive_scope(scopes.as_deref()) {
        return Ok(Json(FilesImportStartResponse { needs_scope: true, job: None }).into_response());
    }
    ensure_import_dir(&services, &session).await;
    let shared = body.shared.unwrap_or(false);
    let job = db(&services, &session, move |c| idb::start_drive(c, account, &email, shared, (&root, &shared_root), now)).await?.ok_or_else(busy)?;
    fi::ensure(&env(&services), &session.user_hash, job.id);
    let job = view_of(&services, &session, job.id).await?;
    Ok(Json(FilesImportStartResponse { needs_scope: false, job: Some(job) }).into_response())
}

#[derive(Debug, Deserialize, Default)]
pub struct TakeoutQuery {
    /// The archive's file name (shown with the import).
    name: Option<String>,
    /// The top folder's name, in the user's language.
    folder: Option<String>,
}

/// `POST /api/files/import/takeout?name=&folder=`: the archive as the raw
/// body, streamed to disk (at most `FILES_MAX_UPLOAD_MB`), then unpacked in
/// the background.
pub async fn takeout(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Query(q): Query<TakeoutQuery>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, AppError> {
    let max = crate::files::max_upload_bytes(&services.config);
    let too_large = || status(StatusCode::PAYLOAD_TOO_LARGE, crate::routes::files::codes::TOO_LARGE, "The archive is too large");
    let declared = headers.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
    if declared.is_some_and(|n| n > max) {
        return Err(too_large());
    }
    let now = fi::now();
    let root = folder_name(q.folder.as_deref(), fi::default_root_name(now))?;
    let name = names::sanitize(q.name.as_deref().unwrap_or("takeout.zip"), "takeout.zip");
    let env = env(&services);
    ensure_import_dir(&services, &session).await;
    let id = db(&services, &session, move |c| idb::create_takeout(c, &name, &root, now)).await?.ok_or_else(busy)?;
    // Kept archives are outside the quota: a new one replaces those of
    // stopped or failed imports (what they brought stays, and uploading
    // one again brings only what is missing).
    let _ = fi::takeout::sweep(&env, &session.user_hash, fi::takeout::Keep::Running, now).await;
    let path = fi::takeout::archive_path(&env, &session.user_hash, id).ok_or_else(|| AppError::BadRequest("Not a user".into()))?;
    let received = fi::takeout::receive(&path, body.into_data_stream(), max).await;
    if received.is_ok() && db(&services, &session, move |c| idb::job(c, id)).await?.is_none() {
        // Removed while it was uploading.
        let _ = tokio::fs::remove_file(&path).await;
        return Err(not_found());
    }
    let size = match received {
        Ok(size) => size,
        Err(e) => {
            let _ = db(&services, &session, move |c| crate::db::write_atomic(c, |c| c.execute("DELETE FROM files_import_jobs WHERE id = ?1", [id]).map(|_| ()).map_err(|e| e.to_string()))).await;
            return Err(match e {
                fi::takeout::UploadError::TooLarge => too_large(),
                fi::takeout::UploadError::Body(e) => status(StatusCode::BAD_REQUEST, crate::routes::files::codes::UPLOAD_FAILED, format!("The upload broke off: {e}")),
                fi::takeout::UploadError::Io(e) => AppError::InternalError(format!("Files import: could not store the archive: {e}")),
            });
        }
    };
    db(&services, &session, move |c| idb::set_archive_size(c, id, size)).await?;
    fi::ensure(&env, &session.user_hash, id);
    let job = view_of(&services, &session, id).await?;
    Ok((StatusCode::CREATED, Json(job)).into_response())
}

fn parse_id(raw: &str) -> Result<i64, AppError> {
    raw.parse::<i64>().ok().filter(|id| *id > 0).ok_or_else(not_found)
}

pub async fn stop(Extension(session): Extension<SessionState>, services: AppServices, Path(id): Path<String>) -> Result<Response, AppError> {
    let id = parse_id(&id)?;
    let now = fi::now();
    db(&services, &session, move |c| idb::stop(c, id, now)).await?;
    fi::signal_stop(&session.user_hash, id);
    Ok(Json(view_of(&services, &session, id).await?).into_response())
}

pub async fn resume(Extension(session): Extension<SessionState>, services: AppServices, Path(id): Path<String>) -> Result<Response, AppError> {
    let id = parse_id(&id)?;
    let job = db(&services, &session, move |c| idb::job(c, id)).await?.ok_or_else(not_found)?;
    if job.state == idb::state::DONE {
        // A Drive is run again with POST /drive; a Takeout archive is gone once done.
        return Err(status(StatusCode::CONFLICT, codes::FAILED, "This import is done"));
    }
    let now = fi::now();
    if !db(&services, &session, move |c| idb::resume(c, id, now)).await? {
        return Err(busy());
    }
    ensure_import_dir(&services, &session).await;
    fi::ensure(&env(&services), &session.user_hash, id);
    Ok(Json(view_of(&services, &session, id).await?).into_response())
}

pub async fn delete(Extension(session): Extension<SessionState>, services: AppServices, Path(id): Path<String>) -> Result<Response, AppError> {
    let id = parse_id(&id)?;
    if !db(&services, &session, move |c| idb::delete_job(c, id)).await? {
        return Err(status(StatusCode::CONFLICT, codes::BUSY, "Stop the import first, or it is gone"));
    }
    if let Some(path) = fi::takeout::archive_path(&env(&services), &session.user_hash, id) {
        let _ = tokio::fs::remove_file(path.with_extension("zip.part")).await;
        let _ = tokio::fs::remove_file(path).await;
    }
    Ok(Json(serde_json::json!({ "status": "ok" })).into_response())
}

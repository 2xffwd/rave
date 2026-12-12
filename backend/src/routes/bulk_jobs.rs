//! "Select all N matching": count every message of a folder list or a search,
//! and run one action over all of them as a background job (see
//! `crate::bulk_jobs`). Progress, Stop and dismissing go through the tag job
//! routes (`/api/tag-jobs`), as the job is one of them; a move can be undone
//! here (`POST /api/tag-jobs/{id}/undo`).

use std::sync::Arc;

use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};

use crate::auth::session::SessionState;
use crate::bulk_jobs::{self, BulkAction, BulkPlan, MAX_MESSAGES};
use crate::db;
use crate::db::tag_jobs as store;
use crate::error::{codes, AppError};
use crate::folder_cipher::{FolderCipher, FolderId};
use crate::imap::client::ImapClient;
use crate::search::engine::SearchEngine;
use crate::routes::messages::types::{ListMessagesQuery, ListSource};
use crate::routes::tag_admin::{db_err, job_ctx, start_job};
use crate::routes::AppServices;
use crate::tag_jobs::{self, JobPlan};

/// Which messages: a folder's list (as the list asks for it) or a search.
#[derive(Deserialize, Clone, Debug)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct MatchingSet {
    /// The folder (its id), for a folder's list.
    #[serde(default)]
    pub folder: Option<FolderId>,
    /// The list's query string, as `GET /api/folders/{folder}/messages`
    /// takes it (`year=2024&tz_offset=60&unread=1`); empty for the whole folder.
    #[serde(default)]
    pub list: String,
    /// A search, with its operators, as `POST /api/search` takes `q`.
    #[serde(default)]
    pub query: Option<String>,
}

/// `POST /api/bulk-jobs/count`
#[derive(Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct MatchingCount {
    /// Messages in the set (at most the cap).
    pub count: u32,
    /// There are more than one job acts on: it takes the first `count`.
    pub capped: bool,
}

/// What to do with every message of the set.
#[derive(Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub enum BulkActionKind {
    Read,
    Unread,
    Star,
    Unstar,
    Archive,
    Move,
    Trash,
    Spam,
    /// Delete for good: only messages in the trash (or an account without
    /// one), and only with `confirmed`.
    Delete,
    Tag,
    Untag,
}

impl BulkActionKind {
    fn name(self) -> &'static str {
        match self {
            BulkActionKind::Read => "read",
            BulkActionKind::Unread => "unread",
            BulkActionKind::Star => "star",
            BulkActionKind::Unstar => "unstar",
            BulkActionKind::Archive => "archive",
            BulkActionKind::Move => "move",
            BulkActionKind::Trash => "trash",
            BulkActionKind::Spam => "spam",
            BulkActionKind::Delete => "delete",
            BulkActionKind::Tag => "tag",
            BulkActionKind::Untag => "untag",
        }
    }

    fn moves(self) -> bool {
        matches!(self, BulkActionKind::Archive | BulkActionKind::Move | BulkActionKind::Trash | BulkActionKind::Spam)
    }
}

/// `POST /api/bulk-jobs`
#[derive(Deserialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct BulkStartBody {
    pub set: MatchingSet,
    pub action: BulkActionKind,
    /// The destination of archive, move, trash and spam (a folder id).
    #[serde(default)]
    pub to: Option<FolderId>,
    /// The tag of tag and untag.
    #[serde(default)]
    pub tag_id: Option<String>,
    /// Delete: the user confirmed deleting for good.
    #[serde(default)]
    pub confirmed: bool,
}

/// A bulk job started.
#[derive(Serialize)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct BulkJobStarted {
    pub job_id: String,
    /// Messages it acts on.
    pub total: u32,
}

fn bulk_busy() -> AppError {
    AppError::Status { status: StatusCode::CONFLICT, code: codes::BULK_JOB_BUSY, message: "A job over many messages is running already".into() }
}

/// The list filter a folder list's query string asks for, with the source
/// resolved to the cached `fetched_from` (None: an account no longer there).
fn list_filter(conn: &rusqlite::Connection, query: &ListMessagesQuery) -> Result<Option<db::messages::ListFilter>, String> {
    let range = query.date_range().map_err(|e| e.to_string())?;
    let source = match query.list_source().map_err(|e| e.to_string())? {
        None => None,
        Some(ListSource::Direct) => Some(String::new()),
        Some(ListSource::Account(id)) => match db::fetch_accounts::get_account(conn, id)? {
            Some(a) => Some(crate::fetch::deliver::fetched_from_value(&a.name)),
            None => return Ok(None),
        },
    };
    Ok(Some(db::messages::ListFilter {
        range,
        source,
        unread: query.unread,
        flagged: query.flagged,
        has_attachments: query.has_attachment,
    }))
}

fn parse_list(list: &str) -> Result<ListMessagesQuery, AppError> {
    let uri: axum::http::Uri = format!("/?{list}").parse().map_err(|_| AppError::BadRequest("Invalid list query".into()))?;
    let axum::extract::Query(query) = axum::extract::Query::<ListMessagesQuery>::try_from_uri(&uri)
        .map_err(|e| AppError::BadRequest(format!("Invalid list query: {e}")))?;
    // Checked here so a bad value is a 400, not a database error.
    query.date_range()?;
    query.list_source()?;
    Ok(query)
}

/// [`resolve_matching`] with the app's services.
async fn resolve(services: &AppServices, session: &SessionState, set: &MatchingSet, limit: usize, exact: bool) -> Result<Vec<(String, u32)>, AppError> {
    resolve_matching(&services.imap_client, &services.db_pool_manager, &services.search_engine, session, set, limit, exact).await
}

/// Every message of the set, (folder, UID), newest first, at most `limit`.
/// `exact` asks the server for a whole folder (acting on it); otherwise the
/// cache answers. Also the mbox export of "Select all N matching".
pub(crate) async fn resolve_matching(
    imap_client: &Arc<dyn ImapClient>,
    db_pool_manager: &Arc<db::pool::DbPoolManager>,
    search_engine: &Arc<SearchEngine>,
    session: &SessionState,
    set: &MatchingSet,
    limit: usize,
    exact: bool,
) -> Result<Vec<(String, u32)>, AppError> {
    let cipher = FolderCipher::new(&session.folder_key);
    match (&set.folder, &set.query) {
        (Some(folder_id), None) => {
            let folder = cipher.decrypt(folder_id)?;
            let query = parse_list(&set.list)?;
            let f = folder.clone();
            let cached = db::pool::with_user_db(db_pool_manager, &session.user_hash, move |conn| {
                let Some(filter) = list_filter(conn, &query)? else { return Ok(None) };
                if filter.is_all() {
                    return Ok(Some(None));
                }
                Ok(Some(Some(db::messages::uids_in(conn, &f, filter, limit)?)))
            })
            .await
            .map_err(db_err)?
            .ok_or_else(|| AppError::NotFound("No such account".to_string()))?;
            let uids = match cached {
                Some(uids) => uids,
                // The whole folder: the server's list when acting (the cache
                // may not have every message yet), the cache when counting.
                None if exact => {
                    let creds = crate::routes::messages::build_creds(session);
                    let mut uids: Vec<u32> = imap_client
                        .fetch_uids_and_flags(&creds, &folder)
                        .await
                        .map_err(|e| AppError::ServiceUnavailable(format!("IMAP error: {e}")))?
                        .into_iter()
                        .map(|(uid, _)| uid)
                        .collect();
                    // Newest first, as the cache's list.
                    uids.sort_unstable_by(|a, b| b.cmp(a));
                    uids.truncate(limit);
                    uids
                }
                None => {
                    let f = folder.clone();
                    db::pool::with_user_db(db_pool_manager, &session.user_hash, move |conn| {
                        db::messages::uids_in(conn, &f, db::messages::ListFilter::default(), limit)
                    })
                    .await
                    .map_err(db_err)?
                }
            };
            Ok(uids.into_iter().map(|uid| (folder.clone(), uid)).collect())
        }
        (None, Some(q)) => {
            crate::routes::search::matching_messages(search_engine, db_pool_manager, &session.user_hash, q, limit).await
        }
        _ => Err(AppError::BadRequest("Give either a folder or a search".into())),
    }
}

/// `POST /api/bulk-jobs/count`: how many messages "Select all N matching"
/// would take.
pub async fn count_handler(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Json(set): Json<MatchingSet>,
) -> Result<Response, AppError> {
    let found = resolve(&services, &session, &set, MAX_MESSAGES + 1, false).await?;
    let capped = found.len() > MAX_MESSAGES;
    Ok(Json(MatchingCount { count: found.len().min(MAX_MESSAGES) as u32, capped }).into_response())
}

/// `POST /api/bulk-jobs`: run the action over every message of the set, in
/// the background. 409 while another job runs.
pub async fn start_handler(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Json(body): Json<BulkStartBody>,
) -> Result<Response, AppError> {
    if tag_jobs::running(&session.user_hash).is_some() {
        return Err(bulk_busy());
    }
    let cipher = FolderCipher::new(&session.folder_key);
    let folders = db::pool::with_user_db(&services.db_pool_manager, &session.user_hash, db::folders::get_all_folders)
        .await
        .map_err(db_err)?;

    // The destination of a move, and the tag of tag/untag.
    let to = if body.action.moves() {
        let id = body.to.as_ref().ok_or_else(|| AppError::BadRequest("A destination folder is required".into()))?;
        let to = cipher.decrypt(id)?;
        if !folders.iter().any(|f| f.name == to && !f.flags.contains("\\Noselect")) {
            return Err(AppError::NotFound(format!("Folder '{to}' not found")));
        }
        Some(to)
    } else {
        None
    };
    let tag = match body.action {
        BulkActionKind::Tag | BulkActionKind::Untag => {
            let id = body.tag_id.clone().ok_or_else(|| AppError::BadRequest("A tag is required".into()))?;
            let tag = db::pool::with_user_db(&services.db_pool_manager, &session.user_hash, {
                let id = id.clone();
                move |conn| db::tags::get_tag(conn, &id)
            })
            .await
            .map_err(db_err)?;
            Some(tag.ok_or_else(|| AppError::NotFound(format!("Tag '{id}' not found")))?)
        }
        _ => None,
    };

    let messages = resolve(&services, &session, &body.set, MAX_MESSAGES, true).await?;
    let steps = bulk_jobs::plan_steps(&messages, to.as_deref());

    if body.action == BulkActionKind::Delete {
        // Never expunge without the user's yes, and only what is in the
        // trash already (or an account without one): elsewhere Delete moves
        // to the trash, as everywhere in Rave.
        let has_trash = folders.iter().any(|f| crate::folder_kind::is_trash(&f.name, &f.flags));
        let flags_of = |name: &str| folders.iter().find(|f| f.name == name).map_or("", |f| f.flags.as_str());
        let outside = steps.iter().any(|s| !crate::folder_kind::is_trash(&s.folder, flags_of(&s.folder)));
        if !body.confirmed || (has_trash && outside) {
            return Err(AppError::BadRequest("Deleting for good needs confirmation and only applies to the trash".into())
                .with_code(codes::DELETE_NOT_CONFIRMED));
        }
    }

    let action = match body.action {
        BulkActionKind::Read => BulkAction::Flag { flag: "\\Seen".into(), add: true },
        BulkActionKind::Unread => BulkAction::Flag { flag: "\\Seen".into(), add: false },
        BulkActionKind::Star => BulkAction::Flag { flag: "\\Flagged".into(), add: true },
        BulkActionKind::Unstar => BulkAction::Flag { flag: "\\Flagged".into(), add: false },
        BulkActionKind::Archive | BulkActionKind::Move | BulkActionKind::Trash | BulkActionKind::Spam => BulkAction::Move,
        BulkActionKind::Delete => BulkAction::Delete,
        BulkActionKind::Tag | BulkActionKind::Untag => BulkAction::Tag {
            tag_id: tag.as_ref().map(|t| t.id.clone()).unwrap_or_default(),
            add: body.action == BulkActionKind::Tag,
        },
    };
    let title = match (&to, &tag) {
        (Some(to), _) => crate::imap_utf7::decode(to),
        (_, Some(tag)) => tag.name.clone(),
        _ => String::new(),
    };
    let total = bulk_jobs::count(&steps);
    let plan = JobPlan::Bulk(BulkPlan { action, steps, undo: Vec::new(), undone: false });
    let kind = format!("{}{}", bulk_jobs::KIND_PREFIX, body.action.name());
    let ctx = job_ctx(&services, &session)?;
    let job_id = start_job(ctx, &kind, &title, &plan, total).await.map_err(busy_as_bulk)?;
    Ok(Json(BulkJobStarted { job_id, total }).into_response())
}

/// The tag jobs' 409 with the bulk jobs' code (the message names the action).
fn busy_as_bulk(e: AppError) -> AppError {
    match e {
        AppError::Status { status: StatusCode::CONFLICT, .. } => bulk_busy(),
        other => other,
    }
}

/// `POST /api/tag-jobs/{id}/undo`: move the messages a bulk move took back
/// where they came from (a new job). Offered once, for a move that ended.
pub async fn undo_handler(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    if tag_jobs::running(&session.user_hash).is_some() {
        return Err(bulk_busy());
    }
    let undo = db::pool::with_user_db(&services.db_pool_manager, &session.user_hash, {
        let id = id.clone();
        move |conn| {
            let Some(row) = store::get_job(conn, &id)? else { return Ok(None) };
            if !row.job.undoable {
                return Ok(None);
            }
            let Ok(JobPlan::Bulk(mut plan)) = serde_json::from_str::<JobPlan>(&row.plan) else { return Ok(None) };
            let back = plan.undo_plan();
            plan.undone = true;
            let json = serde_json::to_string(&JobPlan::Bulk(plan)).map_err(|e| e.to_string())?;
            store::save_plan(conn, &id, &json)?;
            Ok(Some((back, row.job.title)))
        }
    })
    .await
    .map_err(db_err)?;
    let Some((back, title)) = undo else {
        return Err(AppError::NotFound("No such job to undo".into()));
    };
    let total = bulk_jobs::count(&back.steps);
    let ctx = job_ctx(&services, &session)?;
    let started = start_job(ctx, bulk_jobs::KIND_UNDO, &title, &JobPlan::Bulk(back), total).await.map_err(busy_as_bulk);
    let job_id = match started {
        Ok(id) => id,
        Err(e) => {
            // Not started: the undo stays on offer.
            let _ = db::pool::with_user_db(&services.db_pool_manager, &session.user_hash, move |conn| {
                let Some(row) = store::get_job(conn, &id)? else { return Ok(()) };
                if let Ok(JobPlan::Bulk(mut plan)) = serde_json::from_str::<JobPlan>(&row.plan) {
                    plan.undone = false;
                    let json = serde_json::to_string(&JobPlan::Bulk(plan)).map_err(|e| e.to_string())?;
                    store::save_plan(conn, &id, &json)?;
                }
                Ok(())
            })
            .await;
            return Err(e);
        }
    };
    Ok(Json(BulkJobStarted { job_id, total }).into_response())
}

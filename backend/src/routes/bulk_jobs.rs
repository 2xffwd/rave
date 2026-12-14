//! "Select all N matching": count every message of a folder list or a search,
//! and run one action over all of them as a background job (see
//! `crate::bulk_jobs`). Progress, Stop and dismissing go through the tag job
//! routes (`/api/tag-jobs`), as the job is one of them; a move can be undone
//! here (`POST /api/tag-jobs/{id}/undo`).

use std::collections::HashSet;
use std::sync::Arc;

use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::{Deserialize, Serialize};

use crate::auth::session::SessionState;
use crate::bulk_jobs::{self, BulkAction, BulkPlan, MAX_MESSAGES};
use crate::db;
use crate::db::filters::{FilterAction, FilterCondition};
use crate::db::tag_jobs as store;
use crate::error::{codes, AppError};
use crate::folder_cipher::{FolderCipher, FolderId};
use crate::imap::client::ImapClient;
use crate::search::engine::SearchEngine;
use crate::routes::messages::types::{ListMessagesQuery, ListSource};
use crate::routes::tag_admin::{db_err, job_ctx, start_job};
use crate::routes::AppServices;
use crate::tag_jobs::{self, JobPlan};

/// Which messages: a folder's list (as the list asks for it), a search, or
/// the messages a filter rule's conditions match (within a search, if given).
/// A filter's set (`rule`, or `as_filter`) only takes what the filter would
/// have seen on arrival: see `db::filters::FilterScope`.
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
    /// A filter's conditions: the cached messages they match, as the filter
    /// judges them (within `query`'s results when it is given; the trash and
    /// junk left out), in the inbox (and the folder `query` names with
    /// `in:`) and not from the user's own addresses. Not with `folder`.
    #[serde(default)]
    pub rule: Option<RuleMatch>,
    /// A search's results taken as a filter's ("Also apply" while the
    /// conditions are still the search's): only those in the inbox (and the
    /// folder the search names with `in:`), none from the user's own
    /// addresses, as with `rule`. Always so for the `filter` action.
    #[serde(default)]
    pub as_filter: bool,
}

/// The conditions of a filter rule ("Also apply to the messages that match now").
#[derive(Deserialize, Clone, Debug)]
#[cfg_attr(feature = "ts-export", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts-export", ts(export))]
pub struct RuleMatch {
    pub conditions: Vec<FilterCondition>,
    /// "all" (the default) or "any".
    #[serde(default)]
    pub match_mode: String,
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
    /// A filter rule's actions (`actions`): flags and tags, then a move
    /// (Delete moves to the trash, as the filter does). Forwarding is left
    /// to new mail.
    Filter,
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
            BulkActionKind::Filter => "filter",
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
    /// The filter's actions, for `filter`.
    #[serde(default)]
    pub actions: Vec<FilterAction>,
    /// The filter's name, for `filter` (the job's title).
    #[serde(default)]
    pub filter_name: Option<String>,
    /// Delete: the user confirmed deleting for good.
    #[serde(default)]
    pub confirmed: bool,
    /// How many messages the user saw and agreed to act on (`count` of
    /// `POST /api/bulk-jobs/count`). When the set has changed since, the job
    /// does not start (409 `BULK_SET_CHANGED` with the new count). Required
    /// for deleting for good.
    #[serde(default)]
    pub expected: Option<u32>,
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
pub(crate) fn list_filter(conn: &rusqlite::Connection, query: &ListMessagesQuery) -> Result<Option<db::messages::ListFilter>, String> {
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

pub(crate) fn parse_list(list: &str) -> Result<ListMessagesQuery, AppError> {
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
    if set.rule.is_some() || set.as_filter {
        if set.folder.is_some() {
            return Err(AppError::BadRequest("A filter's messages are found in a search, not a folder's list".into()));
        }
        let scope = filter_scope(db_pool_manager, session, set.query.as_deref()).await?;
        if let Some(rule) = &set.rule {
            return rule_matches(db_pool_manager, search_engine, session, set.query.as_deref(), rule, &scope, limit).await;
        }
        let q = set.query.as_deref().ok_or_else(|| AppError::BadRequest("Give a filter's conditions or a search".into()))?;
        // The search's own results, then those the filter would have seen.
        let found = crate::routes::search::matching_messages(search_engine, db_pool_manager, &session.user_hash, q, MAX_MESSAGES + 1).await?;
        let mut kept = db::pool::with_user_db(db_pool_manager, &session.user_hash, move |conn| db::filters::within_scope(conn, found, &scope))
            .await
            .map_err(db_err)?;
        kept.truncate(limit);
        return Ok(kept);
    }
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

/// What a filter would have seen of the mail already there: the inbox, the
/// folder the search names with `in:`, none of the user's own mail.
async fn filter_scope(
    db_pool_manager: &Arc<db::pool::DbPoolManager>,
    session: &SessionState,
    query: Option<&str>,
) -> Result<db::filters::FilterScope, AppError> {
    let named = query.and_then(crate::routes::search::named_folder);
    let login = session.email.clone();
    db::pool::with_user_db(db_pool_manager, &session.user_hash, move |conn| {
        Ok(db::filters::FilterScope::new(named, db::follow_up::own_addresses(conn, &login)))
    })
    .await
    .map_err(db_err)
}

/// The messages a filter rule's conditions match now, within a search's
/// results when one is given, and within `scope`.
async fn rule_matches(
    db_pool_manager: &Arc<db::pool::DbPoolManager>,
    search_engine: &Arc<SearchEngine>,
    session: &SessionState,
    query: Option<&str>,
    rule: &RuleMatch,
    scope: &db::filters::FilterScope,
    limit: usize,
) -> Result<Vec<(String, u32)>, AppError> {
    if rule.conditions.is_empty() {
        return Err(AppError::BadRequest("A filter without conditions takes no messages already there".into()));
    }
    // "From contains nothing" would take every message.
    if let Some(c) = rule.conditions.iter().find(|c| !matches!(c.field.as_str(), "has_attachment" | "is_reply") && c.value.trim().is_empty()) {
        return Err(AppError::BadRequest(format!("The condition on \"{}\" needs a value", c.field)));
    }
    let only = match query.map(str::trim).filter(|q| !q.is_empty()) {
        Some(q) => Some(
            crate::routes::search::matching_messages(search_engine, db_pool_manager, &session.user_hash, q, MAX_MESSAGES + 1)
                .await?
                .into_iter()
                .collect::<HashSet<_>>(),
        ),
        None => None,
    };
    let (rule, scope) = (rule.clone(), scope.clone());
    db::pool::with_user_db(db_pool_manager, &session.user_hash, move |conn| {
        db::filters::cached_matches(conn, &rule.conditions, &rule.match_mode, &scope, only.as_ref(), limit)
    })
    .await
    .map_err(db_err)
}

/// What a filter does to mail already there, checked against the account:
/// the flags it sets, the tags it adds (ids) and where it moves the messages.
struct FilterPlan {
    flags: Vec<String>,
    tags: Vec<String>,
    to: Option<String>,
}

/// The filter's actions as a [`FilterPlan`]. Forwarding is left out (it is
/// for new mail; old mail is not sent on); the first move or delete is where
/// the messages go, as the filter stops there too.
fn filter_plan(conn: &rusqlite::Connection, folders: &[db::folders::CachedFolder], actions: &[FilterAction]) -> Result<FilterPlan, AppError> {
    let mut plan = FilterPlan { flags: Vec::new(), tags: Vec::new(), to: None };
    for action in actions {
        let value = action.action_value.as_deref().unwrap_or("");
        match action.action_type.as_str() {
            "mark_read" | "mark_starred" => {
                let flag = if action.action_type == "mark_read" { "\\Seen" } else { "\\Flagged" };
                if !plan.flags.iter().any(|f| f == flag) {
                    plan.flags.push(flag.to_string());
                }
            }
            "tag" => {
                if db::tags::get_tag(conn, value).map_err(db_err)?.is_none() {
                    return Err(AppError::NotFound(format!("Tag '{value}' not found")));
                }
                if !plan.tags.iter().any(|t| t == value) {
                    plan.tags.push(value.to_string());
                }
            }
            "move" | "delete" if plan.to.is_none() => {
                let to = if action.action_type == "move" {
                    value.to_string()
                } else {
                    db::folders::find_folder_by_attribute(conn, "\\Trash").map_err(db_err)?.unwrap_or_else(|| "Trash".to_string())
                };
                if !folders.iter().any(|f| f.name == to && !f.flags.contains("\\Noselect")) {
                    return Err(AppError::NotFound(format!("Folder '{to}' not found")));
                }
                plan.to = Some(to);
            }
            "move" | "delete" | "forward" => {}
            other => return Err(AppError::BadRequest(format!("Invalid action_type: {other}"))),
        }
    }
    if plan.flags.is_empty() && plan.tags.is_empty() && plan.to.is_none() {
        return Err(AppError::BadRequest("The filter does nothing to mail already there (forwarding is for new mail only)".into()));
    }
    Ok(plan)
}

/// `POST /api/bulk-jobs/count`: how many messages "Select all N matching"
/// would take.
pub async fn count_handler(
    Extension(session): Extension<SessionState>,
    services: AppServices,
    Json(set): Json<MatchingSet>,
) -> Result<Response, AppError> {
    // A whole folder: the server's count (the cache may not have every
    // message yet), as the job takes the server's list.
    if let Some(exists) = whole_folder_count(&services, &session, &set).await? {
        let n = exists as usize;
        return Ok(Json(MatchingCount { count: n.min(MAX_MESSAGES) as u32, capped: n > MAX_MESSAGES }).into_response());
    }
    let found = resolve(&services, &session, &set, MAX_MESSAGES + 1, false).await?;
    let capped = found.len() > MAX_MESSAGES;
    Ok(Json(MatchingCount { count: found.len().min(MAX_MESSAGES) as u32, capped }).into_response())
}

/// The server's message count when the set is a whole folder (no filter);
/// None for anything else, or when the server cannot be asked.
async fn whole_folder_count(services: &AppServices, session: &SessionState, set: &MatchingSet) -> Result<Option<u32>, AppError> {
    let (Some(folder_id), None, None, false) = (&set.folder, &set.query, &set.rule, set.as_filter) else { return Ok(None) };
    let folder = FolderCipher::new(&session.folder_key).decrypt(folder_id)?;
    let query = parse_list(&set.list)?;
    let all = db::pool::with_user_db(&services.db_pool_manager, &session.user_hash, move |conn| {
        Ok(list_filter(conn, &query)?.is_some_and(|f| f.is_all()))
    })
    .await
    .map_err(db_err)?;
    if !all {
        return Ok(None);
    }
    let creds = crate::routes::messages::build_creds(session);
    Ok(services.imap_client.folder_status_extended(&creds, &folder).await.ok().map(|s| s.exists))
}

/// Each step's folder's UIDVALIDITY on the server, kept in the step so the
/// job can tell when it changes. 409 when it is not what the cache (where
/// the UIDs came from) has: the UIDs may name other messages.
async fn pin_validity(
    services: &AppServices,
    session: &SessionState,
    folders: &[db::folders::CachedFolder],
    steps: &mut [bulk_jobs::BulkStep],
) -> Result<(), AppError> {
    let creds = crate::routes::messages::build_creds(session);
    for step in steps {
        let status = services
            .imap_client
            .folder_status_extended(&creds, &step.folder)
            .await
            .map_err(|e| AppError::ServiceUnavailable(format!("IMAP error: {e}")))?;
        let cached = folders.iter().find(|f| f.name == step.folder).map_or(0, |f| f.uid_validity);
        if cached != 0 && status.uid_validity != cached {
            return Err(renumbered_error(&step.folder));
        }
        step.uid_validity = status.uid_validity;
    }
    Ok(())
}

fn renumbered_error(folder: &str) -> AppError {
    AppError::Status { status: StatusCode::CONFLICT, code: codes::BULK_FOLDER_RENUMBERED, message: bulk_jobs::renumbered(folder) }
        .with_code(codes::BULK_FOLDER_RENUMBERED)
        .with_detail(crate::imap_utf7::decode(folder))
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
    let filter = if body.action == BulkActionKind::Filter {
        let (list, actions) = (folders.clone(), body.actions.clone());
        let plan = db::pool::with_user_db(&services.db_pool_manager, &session.user_hash, move |conn| Ok(filter_plan(conn, &list, &actions)))
            .await
            .map_err(db_err)??;
        Some(plan)
    } else {
        None
    };

    // A filter's actions only ever reach what the filter would have seen.
    let mut set = body.set.clone();
    if body.action == BulkActionKind::Filter {
        set.as_filter = true;
    }
    let messages = resolve(&services, &session, &set, MAX_MESSAGES, true).await?;
    let mut steps = bulk_jobs::plan_steps(&messages, to.as_deref());
    if let Some(FilterPlan { flags, tags, to: Some(dest) }) = &filter {
        // Messages in the destination already stay there (and only need
        // the flags and tags, if any).
        for step in steps.iter_mut().filter(|s| &s.folder != dest) {
            step.to = Some(dest.clone());
        }
        if flags.is_empty() && tags.is_empty() {
            steps.retain(|s| s.to.is_some());
        }
    }

    if body.action == BulkActionKind::Delete {
        // Never expunge without the user's yes, and only what is in the
        // trash already (or an account without one): elsewhere Delete moves
        // to the trash, as everywhere in Rave. The trash is what the web app
        // offers to empty (`folder_kind::emptiable`): a leaf name such as
        // `Work/Trash` is not enough.
        let list: Vec<(String, String)> = folders.iter().map(|f| (f.name.clone(), f.flags.clone())).collect();
        let is_trash = |name: &str| crate::folder_kind::emptiable(name, &list) == Some(crate::folder_kind::Emptiable::Trash);
        let has_trash = folders.iter().any(|f| is_trash(&f.name));
        let outside = steps.iter().any(|s| !is_trash(&s.folder));
        if !body.confirmed || (has_trash && outside) {
            return Err(AppError::BadRequest("Deleting for good needs confirmation and only applies to the trash".into())
                .with_code(codes::DELETE_NOT_CONFIRMED));
        }
    }

    // The set the user agreed to: the same number of messages (always
    // asked before deleting for good).
    let found = messages.len() as u32;
    if body.expected.is_some_and(|n| n != found) || (body.action == BulkActionKind::Delete && body.expected.is_none()) {
        return Err(AppError::Status {
            status: StatusCode::CONFLICT,
            code: codes::BULK_SET_CHANGED,
            message: format!("The selection changed: it now has {found} messages"),
        }
        .with_code(codes::BULK_SET_CHANGED)
        .with_detail(found.to_string()));
    }

    pin_validity(&services, &session, &folders, &mut steps).await?;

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
        BulkActionKind::Filter => {
            let plan = filter.as_ref().ok_or_else(|| AppError::InternalError("No filter plan".into()))?;
            BulkAction::Filter { flags: plan.flags.clone(), tags: plan.tags.clone() }
        }
    };
    let title = match (&to, &tag, &body.filter_name) {
        (_, _, Some(name)) if body.action == BulkActionKind::Filter => name.clone(),
        (Some(to), _, _) => crate::imap_utf7::decode(to),
        (_, Some(tag), _) => tag.name.clone(),
        _ => String::new(),
    };
    let total = bulk_jobs::count(&steps);
    let plan = JobPlan::Bulk(BulkPlan::new(action, steps));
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
    // Moving back by UID only while the folders' UIDs are the ones noted.
    let noted = db::pool::with_user_db(&services.db_pool_manager, &session.user_hash, {
        let id = id.clone();
        move |conn| {
            let Some(row) = store::get_job(conn, &id)? else { return Ok(None) };
            match serde_json::from_str::<JobPlan>(&row.plan) {
                Ok(JobPlan::Bulk(plan)) if row.job.undoable => Ok(Some(plan.undo)),
                _ => Ok(None),
            }
        }
    })
    .await
    .map_err(db_err)?;
    let Some(noted) = noted else {
        return Err(AppError::NotFound("No such job to undo".into()));
    };
    let creds = crate::routes::messages::build_creds(&session);
    for step in noted.iter().filter(|s| s.uid_validity != 0) {
        let status = services
            .imap_client
            .folder_status_extended(&creds, &step.folder)
            .await
            .map_err(|e| AppError::ServiceUnavailable(format!("IMAP error: {e}")))?;
        if status.uid_validity != step.uid_validity {
            return Err(renumbered_error(&step.folder));
        }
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

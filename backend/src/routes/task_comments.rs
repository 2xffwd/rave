//! Comments on tasks and cards (`crate::tasks::comments`, docs/tasks.md
//! "Comments"). Below `/api/tasks`:
//!
//! - `GET /{id}/comments` → `{shared, room, account, thread, comments}`,
//!   oldest first. On a shared board (`shared`: true) the comments are the
//!   card's thread in the board's room (`room`, `account`; `thread` its root
//!   or null before the first comment), in the shape of the chat's timeline
//!   messages (`event_id, sender, sender_name, sender_avatar, own, ts, kind,
//!   body, formatted, msgtype, filename, media`) plus `mentions` (Matrix
//!   IDs), `via` (`agent` or null) and `root`; files come from
//!   `GET /api/chat/rooms/{room}/media/{event_id}`. On any other list they
//!   are Rave's own: `{event_id (the comment's id), own: true, ts, kind:
//!   "message", body, via}`.
//! - `POST /{id}/comments` `{body, formatted?, plain?, mentions?}` → 201
//!   `{comment}` (another list) or `{event_id, thread}` (a shared board: sent
//!   into the card's thread, which is started when it has none). `body` is
//!   Markdown (`formatted`: the chat composer's HTML, `body` then its plain
//!   fallback; `plain`: as typed); at most 4 000 characters.
//! - `DELETE /{id}/comments/{comment}`: a comment of a list that is not
//!   shared (a board's comment is deleted as a chat message:
//!   `DELETE /api/chat/rooms/{room}/events/{event_id}`).
//! - `POST /{id}/comments/thread` → `{room, account, thread}`: the card's
//!   thread root, started when it has none (attachments are sent with the
//!   chat's `POST /api/chat/rooms/{room}/attachments`, `thread` = this root).
//! - `GET /{id}/history` → `{history: [{event_id, sender, sender_name, ts,
//!   action, ...}]}`, oldest first (`crate::tasks::comments::history`); empty
//!   for a list that is not shared.
//! - `GET /lists/{id}/activity?from=&limit=&kinds=&sender=` → `{entries:
//!   [{event_id, sender, sender_name, own, ts, action, kind, card, task_id,
//!   title, via, ...}], next}`: a shared board's activity log, newest first
//!   (`crate::tasks::activity`): the card history's entries and comments
//!   (`action` `comment`, `body` clipped, `utd` when not decrypted), of
//!   every card; `task_id` null for a card no longer on the board. `kinds`
//!   (comma-separated `created, moved, comment, assigned, deleted, edited,
//!   archived`) and `sender` (a Matrix ID) filter it; `next` is the `from`
//!   for older entries (null: the start of the board).
//! - `GET`/`PUT /lists/{id}/notify` `{level}`: a shared board's
//!   notifications for the user, `off`, `me` (what concerns them: the
//!   default) or `all` (also everyone else's changes, bundled); `GET` also
//!   gives `enabled` (any level but off), and `PUT {enabled}` still works
//!   (on is `me`).

use std::sync::Arc;

use axum::extract::Path;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};

use super::tasks::task_error;
use crate::auth::session::SessionState;
use crate::db;
use crate::error::AppError;
use crate::tasks::comments::{self, CardAt, LocalComment};
use crate::tasks::TaskError;

fn db_err(e: String) -> AppError {
    AppError::InternalError(format!("Database error: {e}"))
}

// Without chat only `body` is read (comments of lists that are not shared).
#[cfg_attr(not(feature = "matrix"), allow(dead_code))]
#[derive(Deserialize, Default)]
pub struct CommentBody {
    pub body: String,
    #[serde(default)]
    pub formatted: Option<String>,
    #[serde(default)]
    pub plain: bool,
    #[serde(default)]
    pub mentions: Vec<String>,
}

/// Where a task's comments live: its card on a shared board, else Rave.
#[cfg_attr(not(feature = "matrix"), allow(dead_code))]
enum Place {
    Card(CardAt),
    Local,
}

async fn place_of(pool: &db::pool::DbPoolManager, user: &str, task: &str) -> Result<Place, AppError> {
    let t = task.to_string();
    let (exists, card) = db::pool::with_user_db(pool, user, move |c| {
        let exists = crate::tasks::store::task(c, &t)?.is_some();
        Ok((exists, comments::card_at(c, &t)?))
    })
    .await
    .map_err(db_err)?;
    match (exists, card) {
        (false, _) => Err(task_error(TaskError::NotFound)),
        (true, Some(c)) => Ok(Place::Card(c)),
        (true, None) => Ok(Place::Local),
    }
}

fn local_json(c: &LocalComment) -> Value {
    json!({ "event_id": c.id, "sender": null, "sender_name": null, "own": true, "ts": c.ts, "kind": "message", "body": c.body, "formatted": null, "via": c.via })
}

#[cfg(not(feature = "matrix"))]
fn no_chat() -> AppError {
    AppError::ServiceUnavailable("Chat is not available on this server".to_string())
}

/// The board's room and its account's client.
#[cfg(feature = "matrix")]
async fn room_of(user: &str, at: &CardAt) -> Result<(Arc<crate::matrix::UserClient>, matrix_sdk::Room), AppError> {
    super::chat::joined(user, &at.room_id).await
}

/// A task's comments (as `GET /{id}/comments` gives them).
pub async fn list_for(pool: &db::pool::DbPoolManager, user: &str, task: &str) -> Result<Value, AppError> {
    match place_of(pool, user, task).await? {
        Place::Local => {
            let t = task.to_string();
            let list = db::pool::with_user_db(pool, user, move |c| comments::local_comments(c, &t)).await.map_err(db_err)?;
            Ok(json!({ "shared": false, "room": null, "account": null, "thread": null, "comments": list.iter().map(local_json).collect::<Vec<_>>() }))
        }
        #[cfg(feature = "matrix")]
        Place::Card(at) => {
            let (list, card) = (at.list_id, at.card.clone());
            let roots = db::pool::with_user_db(pool, user, move |c| comments::roots(c, list, &card)).await.map_err(db_err)?;
            let (c, room) = room_of(user, &at).await?;
            let (found, whole) = crate::matrix::board_comments::read_comments(&c, &room, &roots).await;
            if whole {
                // What was read is what the card's count is.
                let (list, card, seen) = (at.list_id, at.card.clone(), comments::counted(&found));
                if let Err(e) = db::pool::with_user_db(pool, user, move |c| comments::reindex_card(c, list, &card, &seen)).await {
                    tracing::debug!(error = %e, "Boards: a card's comment count not kept");
                }
            }
            Ok(json!({ "shared": true, "room": at.room_id, "account": at.account, "thread": roots.first(), "comments": found }))
        }
        #[cfg(not(feature = "matrix"))]
        Place::Card(_) => Err(no_chat()),
    }
}

/// Add a comment (as `POST /{id}/comments`); `agent`: an MCP agent's, marked
/// as such.
pub async fn add_for(pool: &db::pool::DbPoolManager, user: &str, task: &str, b: CommentBody, agent: bool) -> Result<Value, AppError> {
    let added = add_in(pool, user, task, b, agent).await;
    if added.is_ok() {
        pool.stats().bump(user, crate::internal_stats::Key::TasksCommented);
    }
    added
}

async fn add_in(pool: &db::pool::DbPoolManager, user: &str, task: &str, b: CommentBody, agent: bool) -> Result<Value, AppError> {
    let via = agent.then_some("agent");
    match place_of(pool, user, task).await? {
        Place::Local => {
            let t = task.to_string();
            let c = db::pool::with_user_db(pool, user, move |c| comments::add_local(c, &t, &b.body, via)).await.map_err(db_err)?.map_err(task_error)?;
            Ok(json!({ "comment": local_json(&c) }))
        }
        #[cfg(feature = "matrix")]
        Place::Card(at) => {
            // The same limits as on any other list, on the text as typed.
            comments::clean_body(&b.body).map_err(task_error)?;
            let (c, room) = room_of(user, &at).await?;
            let root = crate::matrix::board_comments::ensure_root(&c, &room, pool, user, &at).await.map_err(|e| {
                tracing::warn!(error = %e, "Boards: no comment thread");
                AppError::ServiceUnavailable("The comment could not be sent".to_string())
            })?;
            let new = crate::matrix::board_comments::NewComment { body: b.body, formatted: b.formatted, plain: b.plain, mentions: b.mentions, agent };
            let event_id = crate::matrix::board_comments::send_comment(&room, &root, new).await?;
            // Counted at once (the sync's echo brings its server time too).
            let (list, card, ev, r) = (at.list_id, at.card.clone(), event_id.clone(), root.clone());
            let _ = db::pool::with_user_db(pool, user, move |c| comments::index_reply(c, list, &card, Some(&r), &ev, chrono::Utc::now().timestamp_millis())).await;
            Ok(json!({ "event_id": event_id, "thread": root }))
        }
        #[cfg(not(feature = "matrix"))]
        Place::Card(_) => {
            let _ = (b, via);
            Err(no_chat())
        }
    }
}

pub async fn list(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    Ok(Json(list_for(&pool, &session.user_hash, &id).await?).into_response())
}

pub async fn add(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
    Json(b): Json<CommentBody>,
) -> Result<Response, AppError> {
    let v = add_for(&pool, &session.user_hash, &id, b, false).await?;
    Ok((StatusCode::CREATED, Json(v)).into_response())
}

pub async fn delete(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path((id, comment)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let gone = db::pool::with_user_db(&pool, &session.user_hash, move |c| comments::delete_local(c, &id, &comment)).await.map_err(db_err)?;
    if !gone {
        return Err(AppError::NotFound("No such comment".to_string()));
    }
    Ok(Json(json!({ "status": "deleted" })).into_response())
}

pub async fn thread(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    match place_of(&pool, &session.user_hash, &id).await? {
        Place::Local => Err(AppError::BadRequest("This list is not shared".to_string())),
        #[cfg(feature = "matrix")]
        Place::Card(at) => {
            let (c, room) = room_of(&session.user_hash, &at).await?;
            let root = crate::matrix::board_comments::ensure_root(&c, &room, &pool, &session.user_hash, &at).await.map_err(|e| {
                tracing::warn!(error = %e, "Boards: no comment thread");
                AppError::ServiceUnavailable("The comment thread could not be started".to_string())
            })?;
            Ok(Json(json!({ "room": at.room_id, "account": at.account, "thread": root })).into_response())
        }
        #[cfg(not(feature = "matrix"))]
        Place::Card(_) => Err(no_chat()),
    }
}

pub async fn history(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    match place_of(&pool, &session.user_hash, &id).await? {
        Place::Local => Ok(Json(json!({ "history": [] })).into_response()),
        #[cfg(feature = "matrix")]
        Place::Card(at) => {
            let (c, room) = room_of(&session.user_hash, &at).await?;
            let h = crate::matrix::board_comments::read_history(&c, &room, &pool, &session.user_hash, &at).await.map_err(db_err)?;
            Ok(Json(json!({ "history": h })).into_response())
        }
        #[cfg(not(feature = "matrix"))]
        Place::Card(_) => Err(no_chat()),
    }
}

/// What `GET /lists/{id}/activity` takes.
#[derive(Deserialize, Default)]
pub struct ActivityQuery {
    pub from: Option<String>,
    pub limit: Option<usize>,
    pub kinds: Option<String>,
    pub sender: Option<String>,
}

/// Entries per page of the activity log by default.
#[cfg_attr(not(feature = "matrix"), allow(dead_code))]
pub const ACTIVITY_LIMIT: usize = 50;

/// A shared board's activity log (as `GET /lists/{id}/activity` gives it).
pub async fn activity_for(pool: &db::pool::DbPoolManager, user: &str, list: i64, q: ActivityQuery) -> Result<Value, AppError> {
    shared_list(pool, user, list).await?;
    let filter = crate::tasks::activity::Filter::parse(q.kinds.as_deref(), q.sender.as_deref()).map_err(AppError::BadRequest)?;
    #[cfg(feature = "matrix")]
    {
        use crate::matrix::board_activity::{self as act, ActivityError};
        let limit = q.limit.unwrap_or(ACTIVITY_LIMIT).clamp(1, act::MAX_LIMIT);
        let room = db::pool::with_user_db(pool, user, move |c| crate::tasks::shared::room(c, list)).await.map_err(db_err)?;
        let room = room.ok_or_else(|| AppError::NotFound("No such shared board".to_string()))?;
        let (c, room) = super::chat::joined(user, &room.room_id).await?;
        let from = q.from.filter(|f| !f.is_empty());
        let page = act::read_activity(&c, &room, pool, user, list, act::Ask { filter, from, limit }).await.map_err(|e| match e {
            ActivityError::BadToken => AppError::BadRequest("The activity page token is not valid".to_string()),
            ActivityError::Failed(e) => {
                tracing::debug!(error = %e, "Boards: the activity log not read");
                AppError::ServiceUnavailable("The board's activity could not be read".to_string())
            }
        })?;
        Ok(json!({ "entries": page.entries, "next": page.next }))
    }
    #[cfg(not(feature = "matrix"))]
    {
        let _ = (filter, q.from, q.limit);
        Err(no_chat())
    }
}

pub async fn activity(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(list): Path<i64>,
    axum::extract::Query(q): axum::extract::Query<ActivityQuery>,
) -> Result<Response, AppError> {
    Ok(Json(activity_for(&pool, &session.user_hash, list, q).await?).into_response())
}

/// A shared board of the user's, or 404.
async fn shared_list(pool: &db::pool::DbPoolManager, user: &str, list: i64) -> Result<(), AppError> {
    let is = db::pool::with_user_db(pool, user, move |c| Ok(crate::tasks::store::list_kind(c, list)?.as_deref() == Some("matrix"))).await.map_err(db_err)?;
    if is { Ok(()) } else { Err(AppError::NotFound("No such shared board".to_string())) }
}

fn notify_json(level: comments::Level) -> Value {
    json!({ "level": level, "enabled": level != comments::Level::Off })
}

/// The board's notification level for the user: `{level: off|me|all,
/// enabled}` (`enabled`: any level but off, as before levels).
pub async fn get_notify(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(list): Path<i64>,
) -> Result<Response, AppError> {
    shared_list(&pool, &session.user_hash, list).await?;
    let level = db::pool::with_user_db(&pool, &session.user_hash, move |c| comments::notify_level(c, list)).await.map_err(db_err)?;
    Ok(Json(notify_json(level)).into_response())
}

/// `{level}`, or (as before levels) `{enabled}`: on is `me`.
#[derive(Deserialize)]
pub struct NotifyBody {
    pub level: Option<comments::Level>,
    pub enabled: Option<bool>,
}

pub async fn set_notify(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(list): Path<i64>,
    Json(b): Json<NotifyBody>,
) -> Result<Response, AppError> {
    let level = match (b.level, b.enabled) {
        (Some(l), _) => l,
        (None, Some(true)) => comments::Level::Me,
        (None, Some(false)) => comments::Level::Off,
        (None, None) => return Err(AppError::BadRequest("level: off, me or all".to_string())),
    };
    shared_list(&pool, &session.user_hash, list).await?;
    db::pool::with_user_db(&pool, &session.user_hash, move |c| comments::set_notify_level(c, list, level)).await.map_err(db_err)?;
    Ok(Json(notify_json(level)).into_response())
}

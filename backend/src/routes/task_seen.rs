//! What others changed on shared boards since the user last looked
//! (`crate::tasks::seen`, docs/tasks.md "Changes since you last looked").
//! Below `/api/tasks`:
//!
//! - `POST /{id}/seen` → `{seen}`: the user opened the card; its changes are
//!   seen (`seen`: it had some).
//! - `POST /lists/{id}/seen` → `{seen: true}`: *Mark all as seen* on a shared
//!   board.
//! - `POST /lists/{id}/visit` → `{previous}`: the user has the shared board
//!   open; `previous` is the last visit before (ms, from any device; null:
//!   the first), where the activity log's "since your last visit" divider
//!   goes.
//!
//! The changes themselves come with the tasks (`change`) and the lists
//! (`shared.changed`). Both tell the user's other windows and devices
//! (`BoardUpdate` `seen`).

use std::sync::Arc;

use axum::extract::Path;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use serde_json::json;

use crate::auth::session::SessionState;
use crate::db;
use crate::error::AppError;
use crate::realtime::events::{EventBus, MailEvent};
use crate::tasks::seen;

fn db_err(e: String) -> AppError {
    AppError::InternalError(format!("Database error: {e}"))
}

async fn tell(bus: &EventBus, user: &str, list_id: i64) {
    bus.publish(user, MailEvent::BoardUpdate { list_id, kind: "seen".into(), cards: Vec::new(), by: None, column: None, title: None, joined: false }).await;
}

pub async fn card_seen(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Extension(bus): Extension<Arc<EventBus>>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let list = db::pool::with_user_db(&pool, &session.user_hash, move |c| seen::card_seen(c, &id)).await.map_err(db_err)?;
    if let Some(list) = list {
        tell(&bus, &session.user_hash, list).await;
    }
    Ok(Json(json!({ "seen": list.is_some() })).into_response())
}

pub async fn board_seen(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Extension(bus): Extension<Arc<EventBus>>,
    Path(list): Path<i64>,
) -> Result<Response, AppError> {
    let found = db::pool::with_user_db(&pool, &session.user_hash, move |c| seen::board_seen(c, list)).await.map_err(db_err)?;
    if !found {
        return Err(AppError::NotFound("No such shared board".to_string()));
    }
    tell(&bus, &session.user_hash, list).await;
    Ok(Json(json!({ "seen": true })).into_response())
}

pub async fn board_visit(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Path(list): Path<i64>,
) -> Result<Response, AppError> {
    let previous = db::pool::with_user_db(&pool, &session.user_hash, move |c| seen::visit_now(c, list)).await.map_err(db_err)?;
    let Some(previous) = previous else {
        return Err(AppError::NotFound("No such shared board".to_string()));
    };
    Ok(Json(json!({ "previous": previous })).into_response())
}

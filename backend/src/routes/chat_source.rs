//! `GET /api/chat/rooms/{id}/events/{event}/source` (feature `matrix`): a
//! message's event as JSON, decrypted, for looking into what a bridge sent
//! ("View source" in the message's menu) → `{event, edit, encrypted}`:
//! `event` the event as the homeserver has it (an encrypted one as
//! decrypted, attachment keys left out), `edit` its latest edit the same way
//! or null, `encrypted` whether it came encrypted.

use axum::extract::Path;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use matrix_sdk::ruma::OwnedEventId;
use serde_json::{json, Value};

use crate::auth::session::SessionState;
use crate::error::AppError;
use crate::matrix::special::without_keys;

use super::chat::joined;

/// Longest wait for an event the homeserver must be asked for.
const FETCH: std::time::Duration = std::time::Duration::from_secs(5);

pub async fn source(Extension(session): Extension<SessionState>, Path((id, event)): Path<(String, String)>) -> Result<Response, AppError> {
    let (c, room) = joined(&session.user_hash, &id).await?;
    super::chat_actions::check_visible(&session.user_hash, &c, &id, &event).await?;
    let eid = OwnedEventId::try_from(event.as_str()).map_err(|_| AppError::BadRequest("bad event id".to_string()))?;
    let ev = tokio::time::timeout(FETCH, room.load_or_fetch_event(&eid, None))
        .await
        .map_err(|_| AppError::NotFound("No such message".to_string()))?
        .map_err(|_| AppError::NotFound("No such message".to_string()))?;
    let mut v: Value = ev.raw().deserialize_as().map_err(|e| AppError::InternalError(format!("event source: {e}")))?;
    without_keys(&mut v);
    // The latest edit, when the room's timeline has the message.
    let mut edit = Value::Null;
    if let Ok(t) = c.timeline(room.room_id()).await
        && let Some(item) = t.item_by_event_id(&eid).await
        && let Some(latest) = item.latest_edit_json()
        && let Ok(mut l) = latest.deserialize_as::<Value>()
    {
        without_keys(&mut l);
        edit = l;
    }
    Ok(Json(json!({ "event": v, "edit": edit, "encrypted": ev.encryption_info().is_some() })).into_response())
}

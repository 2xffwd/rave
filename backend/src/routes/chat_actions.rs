//! What can be done to a message in a chat (feature `matrix`): reactions,
//! edits, deletions, forwarding, following a thread; and per room "mark
//! unread"; and the user's saved messages.
//!
//! What a bridged network takes comes from the room's
//! `com.beeper.room_features` (mautrix bridgev2). As for replies and
//! threads, a room without features takes everything (a plain Matrix room),
//! one with features only what they name: `reaction`, `edit`, `delete`
//! (support level above 0), `reaction_count` (reactions per person and
//! message: the oldest own one makes way), `allowed_reactions` (the only
//! keys), `custom_emoji_reactions` (`mxc://` keys), `edit_max_count`,
//! `edit_max_age` and `delete_max_age` (seconds).
//!
//! - `POST /rooms/{id}/events/{event}/reactions {key}` → `{status: "ok"}`
//!   (already there: nothing sent); `DELETE …/reactions?key=` removes the
//!   user's own. 403 `CHAT_NOT_SUPPORTED`, 400 `CHAT_REACTION_NOT_ALLOWED`.
//! - `PUT /rooms/{id}/events/{event}` `{body, formatted?, plain?, mentions?}`
//!   (as a new message, [`super::chat_compose`]) → `{status: "queued"}`: an
//!   edit of the user's own text message. 403 `CHAT_NOT_OWN`,
//!   `CHAT_NOT_SUPPORTED`, `CHAT_TOO_OLD`, `CHAT_EDIT_LIMIT`.
//! - `DELETE /rooms/{id}/events/{event}` → `{status: "queued"}`: deletes
//!   (redacts) the user's own message for everyone. 403 as for edits.
//! - `POST /rooms/{id}/events/{event}/forward {room}` → `{status: "sent"}`:
//!   the message (its latest edit) as a new message in another chat; a file
//!   only to a chat of the same account (400 `CHAT_FORWARD_OTHER_ACCOUNT`).
//! - `POST /rooms/{id}/events/{event}/follow` → `{status: "ok"}`: notify
//!   about new answers in this thread (MSC4306); 501 `CHAT_NOT_SUPPORTED`
//!   when the homeserver does not have thread subscriptions.
//! - `POST /rooms/{id}/unread {unread}` → `{status: "ok"}`: the room's
//!   marked-unread flag (`m.marked_unread`); reading the room clears it.
//! - `GET /saved` → `{saved: [{room, event_id, saved_at, room_name, network,
//!   sender, sender_name, own, ts, kind, body, msgtype, filename}]}` newest
//!   saved first (a message no longer found: `kind` `missing`);
//!   `?ids_only=true` → `{saved: [{room, event_id, saved_at}]}`. `PUT
//!   /saved {room, event_id}` saves, `DELETE /saved?room=&event_id=`
//!   forgets. Only the IDs are stored (in `user_meta`), never the text.

use std::collections::HashMap;
use std::sync::Arc;

use axum::extract::{Path, Query};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use futures::StreamExt;
use matrix_sdk::room::edit::EditedContent;
use matrix_sdk::ruma::{EventId, OwnedEventId, OwnedRoomId};
use matrix_sdk::Room;
use matrix_sdk_ui::timeline::{EventTimelineItem, MsgLikeKind, Timeline, TimelineItemContent};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::auth::session::SessionState;
use crate::db;
use crate::error::AppError;
use crate::matrix::rooms::{avatar_path, event_shown, valid_mxc};
use crate::matrix::UserClient;

use super::chat::joined;

/// The room's network does not do this (or not any more for this message).
const CHAT_NOT_SUPPORTED: &str = "CHAT_NOT_SUPPORTED";
const CHAT_REACTION_NOT_ALLOWED: &str = "CHAT_REACTION_NOT_ALLOWED";
const CHAT_NOT_OWN: &str = "CHAT_NOT_OWN";
const CHAT_TOO_OLD: &str = "CHAT_TOO_OLD";
const CHAT_EDIT_LIMIT: &str = "CHAT_EDIT_LIMIT";
const CHAT_FORWARD_OTHER_ACCOUNT: &str = "CHAT_FORWARD_OTHER_ACCOUNT";

/// Longest reaction key, in bytes (an emoji sequence, a shortcode or an mxc URI).
const MAX_KEY: usize = 512;
/// People named per reaction in the timeline (the count covers all).
const MAX_REACTORS: usize = 30;
/// Saved messages kept, and resolved for the list.
const MAX_SAVED: usize = 500;
const SAVED_SHOWN: usize = 200;
const SAVED_PARALLEL: usize = 8;
const SAVED_FETCH: std::time::Duration = std::time::Duration::from_secs(4);
const META_SAVED: &str = "chat.saved";

fn refused(status: StatusCode, code: &'static str, message: &str) -> AppError {
    AppError::Status { status, code, message: message.to_string() }
}

fn event_id(id: &str) -> Result<OwnedEventId, AppError> {
    OwnedEventId::try_from(id).map_err(|_| AppError::BadRequest("bad event id".to_string()))
}

// ---------------------------------------------------------------------------
// What the room's network takes
// ---------------------------------------------------------------------------

/// Whether the room takes `what` (`reaction`, `edit`, `delete`): always
/// without features, else when they name it with a level above 0.
pub fn supports(features: Option<&Value>, what: &str) -> bool {
    match features.filter(|f| f.is_object()) {
        None => true,
        Some(f) => f[what].as_f64().is_some_and(|l| l > 0.0),
    }
}

/// Why a reaction with `key` cannot be sent here, if it cannot.
pub fn reaction_refusal(features: Option<&Value>, key: &str) -> Option<&'static str> {
    if !supports(features, "reaction") {
        return Some(CHAT_NOT_SUPPORTED);
    }
    let f = features.filter(|f| f.is_object())?;
    if let Some(allowed) = f["allowed_reactions"].as_array()
        && !allowed.is_empty()
        && !allowed.iter().any(|a| a.as_str() == Some(key))
    {
        return Some(CHAT_REACTION_NOT_ALLOWED);
    }
    if key.starts_with("mxc://") && f["custom_emoji_reactions"].as_bool() != Some(true) {
        return Some(CHAT_REACTION_NOT_ALLOWED);
    }
    None
}

/// How many reactions one person may have on a message (WhatsApp: 1).
pub fn reaction_limit(features: Option<&Value>) -> Option<usize> {
    features?["reaction_count"].as_u64().filter(|n| *n > 0).map(|n| n as usize)
}

/// Whether a message sent at `sent_ms` is past the network's time limit
/// (`<what>_max_age`, seconds) at `now_ms`.
fn too_old(features: Option<&Value>, what: &str, sent_ms: u64, now_ms: u64) -> bool {
    features
        .and_then(|f| f[format!("{what}_max_age")].as_f64())
        .filter(|s| *s > 0.0)
        .is_some_and(|s| now_ms.saturating_sub(sent_ms) as f64 > s * 1000.0)
}

/// Why the user's message cannot be edited (again), if it cannot.
pub fn edit_refusal(features: Option<&Value>, sent_ms: u64, now_ms: u64, edits: usize) -> Option<&'static str> {
    if !supports(features, "edit") {
        return Some(CHAT_NOT_SUPPORTED);
    }
    if too_old(features, "edit", sent_ms, now_ms) {
        return Some(CHAT_TOO_OLD);
    }
    match features.and_then(|f| f["edit_max_count"].as_u64()).filter(|n| *n > 0) {
        Some(max) if edits as u64 >= max => Some(CHAT_EDIT_LIMIT),
        _ => None,
    }
}

/// Why the user's message cannot be deleted, if it cannot.
pub fn delete_refusal(features: Option<&Value>, sent_ms: u64, now_ms: u64) -> Option<&'static str> {
    if !supports(features, "delete") {
        return Some(CHAT_NOT_SUPPORTED);
    }
    too_old(features, "delete", sent_ms, now_ms).then_some(CHAT_TOO_OLD)
}

// ---------------------------------------------------------------------------
// In the timeline
// ---------------------------------------------------------------------------

/// The message's reactions, grouped by key in the order they came:
/// `[{key, count, own, senders: [{user_id, name, own}], image, shortcode}]`
/// (`image`: a custom emoji's picture, a path under `/api`; `shortcode` its
/// `:name:` when known; else null).
pub async fn reactions_json(c: &UserClient, room: &Room, ev: &EventTimelineItem, names: &mut HashMap<String, String>) -> Value {
    let me = c.client.user_id().map(|u| u.to_string());
    let mut out = Vec::new();
    for (key, by) in ev.reactions().iter() {
        if by.is_empty() {
            continue;
        }
        let mut senders = Vec::new();
        for sender in by.keys().take(MAX_REACTORS) {
            let id = sender.as_str();
            let name = match names.get(id) {
                Some(n) => n.clone(),
                None => {
                    let n = c.meta.sender_name(room, id).await;
                    names.insert(id.to_string(), n.clone());
                    n
                }
            };
            senders.push(json!({ "user_id": id, "name": name, "own": me.as_deref() == Some(id) }));
        }
        let custom = key.starts_with("mxc://") && valid_mxc(key);
        out.push(json!({
            "key": key,
            "count": by.len(),
            "own": me.as_deref().is_some_and(|m| by.keys().any(|s| s.as_str() == m)),
            "senders": senders,
            "image": if custom { avatar_path(c.meta.account(), key) } else { None },
            "shortcode": if custom { c.meta.shortcode(key) } else { None },
        }));
    }
    Value::Array(out)
}

/// Whether the message's text was corrected (`m.replace`).
pub fn edited(ev: &EventTimelineItem) -> bool {
    matches!(ev.content(), TimelineItemContent::MsgLike(m) if matches!(&m.kind, MsgLikeKind::Message(msg) if msg.is_edited()))
}

/// Whether the user can delete the message: their own, not deleted yet.
pub fn redactable(ev: &EventTimelineItem) -> bool {
    ev.is_own() && !matches!(ev.content(), TimelineItemContent::MsgLike(m) if matches!(m.kind, MsgLikeKind::Redacted))
}

/// The loaded message `event` of the room's timeline.
async fn item(c: &UserClient, room: &Room, event: &str) -> Result<(Arc<Timeline>, EventTimelineItem), AppError> {
    let eid = event_id(event)?;
    let t = c.timeline(room.room_id()).await.map_err(AppError::InternalError)?;
    let item = t.item_by_event_id(&eid).await.ok_or_else(|| AppError::NotFound("No such message".to_string()))?;
    Ok((t, item))
}

fn timeline_failed(e: matrix_sdk_ui::timeline::Error) -> AppError {
    AppError::InternalError(e.to_string())
}

// ---------------------------------------------------------------------------
// Reactions
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct ReactionBody {
    pub key: String,
}

fn check_key(key: &str) -> Result<(), AppError> {
    if key.is_empty() || key.len() > MAX_KEY || key.chars().any(char::is_control) {
        return Err(AppError::BadRequest("bad reaction".to_string()));
    }
    Ok(())
}

/// `POST /api/chat/rooms/{id}/events/{event}/reactions {key}`: react. Where
/// the network allows fewer reactions per person, the user's oldest go first.
pub async fn react(
    Extension(session): Extension<SessionState>,
    Path((id, event)): Path<(String, String)>,
    Json(b): Json<ReactionBody>,
) -> Result<Response, AppError> {
    check_key(&b.key)?;
    let (c, room) = joined(&session.user_hash, &id).await?;
    let features = c.meta.features(&room).await;
    if let Some(code) = reaction_refusal(features.as_ref(), &b.key) {
        let status = if code == CHAT_NOT_SUPPORTED { StatusCode::FORBIDDEN } else { StatusCode::BAD_REQUEST };
        return Err(refused(status, code, "This chat does not take that reaction"));
    }
    let (t, ev) = item(&c, &room, &event).await?;
    let me = c.client.user_id().ok_or_else(|| AppError::InternalError("no user id".to_string()))?;
    let mut own: Vec<(String, u64)> =
        ev.reactions().iter().filter_map(|(k, by)| by.get(me).map(|i| (k.clone(), u64::from(i.timestamp.0)))).collect();
    if own.iter().any(|(k, _)| *k == b.key) {
        return Ok(Json(json!({ "status": "ok" })).into_response());
    }
    if let Some(limit) = reaction_limit(features.as_ref()) {
        own.sort_by_key(|(_, ts)| *ts);
        let extra = (own.len() + 1).saturating_sub(limit);
        for (key, _) in own.into_iter().take(extra) {
            t.toggle_reaction(&ev.identifier(), &key).await.map_err(timeline_failed)?;
        }
    }
    t.toggle_reaction(&ev.identifier(), &b.key).await.map_err(timeline_failed)?;
    Ok(Json(json!({ "status": "ok" })).into_response())
}

#[derive(Deserialize)]
pub struct KeyQuery {
    pub key: String,
}

/// `DELETE /api/chat/rooms/{id}/events/{event}/reactions?key=`: take the
/// user's own reaction back.
pub async fn unreact(
    Extension(session): Extension<SessionState>,
    Path((id, event)): Path<(String, String)>,
    Query(q): Query<KeyQuery>,
) -> Result<Response, AppError> {
    check_key(&q.key)?;
    let (c, room) = joined(&session.user_hash, &id).await?;
    let (t, ev) = item(&c, &room, &event).await?;
    let me = c.client.user_id().ok_or_else(|| AppError::InternalError("no user id".to_string()))?;
    if ev.reactions().get(&q.key).is_some_and(|by| by.contains_key(me)) {
        t.toggle_reaction(&ev.identifier(), &q.key).await.map_err(timeline_failed)?;
    }
    Ok(Json(json!({ "status": "ok" })).into_response())
}

// ---------------------------------------------------------------------------
// Edits and deletions
// ---------------------------------------------------------------------------

/// `PUT /api/chat/rooms/{id}/events/{event}`: correct the user's own text
/// message (the composer's body, as for a new one).
pub async fn edit(
    Extension(session): Extension<SessionState>,
    Path((id, event)): Path<(String, String)>,
    Json(b): Json<super::chat_compose::SendBody>,
) -> Result<Response, AppError> {
    let (c, room) = joined(&session.user_hash, &id).await?;
    let (t, ev) = item(&c, &room, &event).await?;
    if !ev.is_own() {
        return Err(refused(StatusCode::FORBIDDEN, CHAT_NOT_OWN, "Only your own messages can be edited"));
    }
    if !ev.is_editable() || !matches!(ev.content(), TimelineItemContent::MsgLike(m) if matches!(m.kind, MsgLikeKind::Message(_))) {
        return Err(refused(StatusCode::FORBIDDEN, CHAT_NOT_SUPPORTED, "This message cannot be edited"));
    }
    let features = c.meta.features(&room).await;
    // Earlier edits count only where the network limits them.
    let edits = if features.as_ref().and_then(|f| f["edit_max_count"].as_u64()).is_some_and(|n| n > 0) {
        match ev.event_id() {
            Some(eid) => tokio::time::timeout(std::time::Duration::from_secs(3), t.edit_revisions(eid))
                .await
                .ok()
                .and_then(Result::ok)
                .map_or(0, |r| r.len().saturating_sub(1)),
            None => 0,
        }
    } else {
        0
    };
    if let Some(code) = edit_refusal(features.as_ref(), u64::from(ev.timestamp().0), crate::matrix::now_ms(), edits) {
        return Err(refused(StatusCode::FORBIDDEN, code, "This message can no longer be edited"));
    }
    let content = super::chat_compose::content(&b)?;
    t.edit(&ev.identifier(), EditedContent::RoomMessage(content)).await.map_err(timeline_failed)?;
    Ok(Json(json!({ "status": "queued" })).into_response())
}

/// `DELETE /api/chat/rooms/{id}/events/{event}`: delete the user's own
/// message for everyone in the chat.
pub async fn redact(
    Extension(session): Extension<SessionState>,
    Path((id, event)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let (c, room) = joined(&session.user_hash, &id).await?;
    let (t, ev) = item(&c, &room, &event).await?;
    if !ev.is_own() {
        return Err(refused(StatusCode::FORBIDDEN, CHAT_NOT_OWN, "Only your own messages can be deleted"));
    }
    if !redactable(&ev) {
        return Ok(Json(json!({ "status": "queued" })).into_response());
    }
    let features = c.meta.features(&room).await;
    if let Some(code) = delete_refusal(features.as_ref(), u64::from(ev.timestamp().0), crate::matrix::now_ms()) {
        return Err(refused(StatusCode::FORBIDDEN, code, "This message can no longer be deleted"));
    }
    t.redact(&ev.identifier(), None).await.map_err(timeline_failed)?;
    Ok(Json(json!({ "status": "queued" })).into_response())
}

// ---------------------------------------------------------------------------
// Forward, follow, unread
// ---------------------------------------------------------------------------

/// A message event (or its edit) as a new message: its type and content,
/// without relations (reply, thread, edit). `None` for what cannot be
/// forwarded. The second value says whether it carries a file.
pub fn forward_content(event: &Value) -> Option<(String, Value, bool)> {
    let etype = event["type"].as_str()?;
    if etype != "m.room.message" && etype != "m.sticker" {
        return None;
    }
    let content = &event["content"];
    let mut out = if content["m.relates_to"]["rel_type"] == "m.replace" && content["m.new_content"].is_object() {
        content["m.new_content"].clone()
    } else {
        content.clone()
    };
    let obj = out.as_object_mut()?;
    for k in ["m.relates_to", "m.new_content", "m.mentions"] {
        obj.remove(k);
    }
    // Bridge markers (someone's name and picture, a call or system line)
    // are the bridge's to set, not part of what the user forwards.
    obj.retain(|k, _| !crate::matrix::special::is_marker(k));
    if etype == "m.room.message" && obj.get("msgtype").and_then(Value::as_str).is_none_or(|t| t.is_empty() || t == "m.key.verification.request") {
        return None;
    }
    let file = etype == "m.sticker" || obj.contains_key("url") || obj.contains_key("file");
    Some((etype.to_string(), out, file))
}

#[derive(Deserialize)]
pub struct ForwardBody {
    pub room: String,
}

/// `POST /api/chat/rooms/{id}/events/{event}/forward {room}`.
pub async fn forward(
    Extension(session): Extension<SessionState>,
    Path((id, event)): Path<(String, String)>,
    Json(b): Json<ForwardBody>,
) -> Result<Response, AppError> {
    let (c, room) = joined(&session.user_hash, &id).await?;
    check_visible(&session.user_hash, &c, &id, &event).await?;
    let (to_client, to) = joined(&session.user_hash, &b.room).await?;
    let (_, ev) = item(&c, &room, &event).await?;
    let raw: Value = ev.latest_json().and_then(|r| r.deserialize_as().ok()).unwrap_or_default();
    let (etype, content, file) = forward_content(&raw).ok_or_else(|| AppError::BadRequest("This message cannot be forwarded".to_string()))?;
    if file && !Arc::ptr_eq(&c, &to_client) {
        return Err(refused(StatusCode::BAD_REQUEST, CHAT_FORWARD_OTHER_ACCOUNT, "Files go only to chats of the same account"));
    }
    to.send_raw(&etype, content).await.map_err(|e| AppError::InternalError(format!("forward: {e}")))?;
    Ok(Json(json!({ "status": "sent" })).into_response())
}

/// `POST /api/chat/rooms/{id}/events/{event}/follow`: new answers in this
/// thread notify (a thread subscription, MSC4306).
pub async fn follow(Extension(session): Extension<SessionState>, Path((id, event)): Path<(String, String)>) -> Result<Response, AppError> {
    let (_, room) = joined(&session.user_hash, &id).await?;
    let root = event_id(&event)?;
    if let Err(e) = room.subscribe_thread(root, None).await {
        tracing::debug!(error = %e, "Matrix: thread subscription");
        return Err(refused(StatusCode::NOT_IMPLEMENTED, CHAT_NOT_SUPPORTED, "The chat server does not follow threads"));
    }
    Ok(Json(json!({ "status": "ok" })).into_response())
}

#[derive(Deserialize)]
pub struct UnreadBody {
    pub unread: bool,
}

/// `POST /api/chat/rooms/{id}/unread {unread}`: mark the chat unread (or not).
pub async fn unread(
    Extension(session): Extension<SessionState>,
    Path(id): Path<String>,
    Json(b): Json<UnreadBody>,
) -> Result<Response, AppError> {
    let (_, room) = joined(&session.user_hash, &id).await?;
    room.set_unread_flag(b.unread).await.map_err(|e| AppError::InternalError(format!("unread flag: {e}")))?;
    Ok(Json(json!({ "status": "ok" })).into_response())
}

// ---------------------------------------------------------------------------
// Saved messages
// ---------------------------------------------------------------------------

/// One saved message: where it is and when it was saved (ms).
#[derive(Debug, Clone, PartialEq, serde::Serialize, Deserialize)]
pub struct Saved {
    pub room: String,
    pub event_id: String,
    pub saved_at: u64,
}

/// The stored list (newest first); anything unreadable is an empty list.
pub fn parse_saved(raw: Option<&str>) -> Vec<Saved> {
    raw.and_then(|r| serde_json::from_str(r).ok()).unwrap_or_default()
}

/// The list with `s` first (saved again: moved up), at most [`MAX_SAVED`].
pub fn add_saved(mut list: Vec<Saved>, s: Saved) -> Vec<Saved> {
    list.retain(|x| !(x.room == s.room && x.event_id == s.event_id));
    list.insert(0, s);
    list.truncate(MAX_SAVED);
    list
}

pub fn remove_saved(mut list: Vec<Saved>, room: &str, event_id: &str) -> Vec<Saved> {
    list.retain(|x| !(x.room == room && x.event_id == event_id));
    list
}

fn read_saved(conn: &rusqlite::Connection) -> Result<Vec<Saved>, String> {
    let raw = match conn.query_row("SELECT value FROM user_meta WHERE key = ?1", [META_SAVED], |r| r.get::<_, String>(0)) {
        Ok(v) => Some(v),
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(e) => return Err(format!("saved messages: {e}")),
    };
    Ok(parse_saved(raw.as_deref()))
}

fn write_saved(conn: &rusqlite::Connection, list: &[Saved]) -> Result<(), String> {
    let value = serde_json::to_string(list).map_err(|e| e.to_string())?;
    conn.execute("INSERT OR REPLACE INTO user_meta (key, value) VALUES (?1, ?2)", [META_SAVED, value.as_str()])
        .map(|_| ())
        .map_err(|e| format!("saved messages: {e}"))
}

#[derive(Deserialize)]
pub struct SavedBody {
    pub room: String,
    pub event_id: String,
}

fn check_ids(room: &str, event: &str) -> Result<(), AppError> {
    OwnedRoomId::try_from(room).map_err(|_| AppError::BadRequest("bad room id".to_string()))?;
    <&EventId>::try_from(event).map_err(|_| AppError::BadRequest("bad event id".to_string()))?;
    Ok(())
}

#[derive(Deserialize, Default)]
pub struct SavedQuery {
    #[serde(default)]
    pub ids_only: bool,
}

/// `GET /api/chat/saved`: the saved messages, each as it shows now.
pub async fn saved(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Query(q): Query<SavedQuery>,
) -> Result<Response, AppError> {
    let list = db::pool::with_user_db(&pool, &session.user_hash, read_saved).await.map_err(AppError::InternalError)?;
    if q.ids_only {
        return Ok(Json(json!({ "saved": list })).into_response());
    }
    let user = session.user_hash.clone();
    let shown = futures::stream::iter(list.into_iter().take(SAVED_SHOWN))
        .map(|s| {
            let user = user.clone();
            async move { saved_json(&user, s).await }
        })
        .buffered(SAVED_PARALLEL)
        .collect::<Vec<_>>()
        .await;
    Ok(Json(json!({ "saved": shown })).into_response())
}

/// A saved message as the list shows it (`kind` `missing` when the chat or
/// the message cannot be had).
async fn saved_json(user: &str, s: Saved) -> Value {
    let mut v = json!({ "room": s.room, "event_id": s.event_id, "saved_at": s.saved_at, "kind": "missing" });
    let Ok((c, room)) = joined(user, &s.room).await else { return v };
    v["room_name"] = json!(c.meta.room_name(&room).await);
    v["network"] = json!(c.meta.network(&room).await);
    let Ok(eid) = <&EventId>::try_from(s.event_id.as_str()) else { return v };
    let Ok(Ok(ev)) = tokio::time::timeout(SAVED_FETCH, room.load_or_fetch_event(eid, None)).await else { return v };
    let Ok(mut raw) = ev.raw().deserialize_as::<Value>() else { return v };
    c.meta.vet_event(&mut raw);
    let shown = event_shown(&raw, ev.kind.is_utd()).map(|s| s.to_json()).unwrap_or_else(|| json!({ "kind": if raw["content"].as_object().is_some_and(|c| c.is_empty()) { "redacted" } else { "other" } }));
    let sender = raw["sender"].as_str().unwrap_or_default().to_string();
    for k in ["kind", "body", "formatted", "msgtype", "filename"] {
        v[k] = shown[k].clone();
    }
    v["sender_name"] = json!(c.meta.sender_name(&room, &sender).await);
    v["own"] = json!(c.meta.is_own(&sender) || c.client.user_id().is_some_and(|u| u.as_str() == sender));
    v["sender"] = json!(sender);
    v["ts"] = raw["origin_server_ts"].clone();
    v
}

/// `PUT /api/chat/saved {room, event_id}`: save a message.
pub async fn save(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Json(b): Json<SavedBody>,
) -> Result<Response, AppError> {
    check_ids(&b.room, &b.event_id)?;
    // Serialize with removals so this cannot restore an old saved entry.
    let (c, _) = joined(&session.user_hash, &b.room).await?;
    let _guard = crate::matrix::index::history_lock(&session.user_hash, c.account.as_str()).await;
    check_visible(&session.user_hash, &c, &b.room, &b.event_id).await?;
    let s = Saved { room: b.room, event_id: b.event_id, saved_at: crate::matrix::now_ms() };
    db::pool::with_user_db(&pool, &session.user_hash, move |conn| write_saved(conn, &add_saved(read_saved(conn)?, s)))
        .await
        .map_err(AppError::InternalError)?;
    Ok(Json(json!({ "status": "ok" })).into_response())
}

#[derive(Deserialize)]
pub struct UnsaveQuery {
    pub room: String,
    pub event_id: String,
}

/// `DELETE /api/chat/saved?room=&event_id=`: forget a saved message.
pub async fn unsave(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Query(q): Query<UnsaveQuery>,
) -> Result<Response, AppError> {
    db::pool::with_user_db(&pool, &session.user_hash, move |conn| write_saved(conn, &remove_saved(read_saved(conn)?, &q.room, &q.event_id)))
        .await
        .map_err(AppError::InternalError)?;
    Ok(Json(json!({ "status": "ok" })).into_response())
}

pub(super) async fn check_visible(user: &str, c: &UserClient, room: &str, event: &str) -> Result<(), AppError> {
    let histories = crate::matrix::history::for_events(user, &c.client, vec![event.into()]).await.map_err(AppError::InternalError)?;
    if let Some(history) = histories.get(room) {
        let not_found = || AppError::NotFound("No such message".into());
        if !history.events.contains(event) { return Err(not_found()) }
        let joined = super::chat::joined_room(&c.client, room)?;
        let ev = tokio::time::timeout(SAVED_FETCH, joined.load_or_fetch_event(&event_id(event)?, None)).await
            .map_err(|_| not_found())?.map_err(|_| not_found())?;
        let raw: Value = ev.raw().deserialize_as().unwrap_or_default();
        let relation = &raw["content"]["m.relates_to"];
        if relation["rel_type"] == "m.replace" {
            let target = relation["event_id"].as_str().ok_or_else(not_found)?;
            if !crate::matrix::history::known(user, &joined, target).await.map_err(AppError::InternalError)? {
                return Err(not_found());
            }
        }
    }
    if crate::matrix::index::removed(user, &c.client).await.map_err(AppError::InternalError)?.contains(&(room.into(), event.into())) {
        return Err(AppError::NotFound("No such message".into()));
    }
    Ok(())
}

#[derive(Deserialize)]
pub struct RemoveMessages {
    room: String,
    event_ids: Vec<String>,
    #[serde(default)]
    preview: bool,
    #[serde(default)]
    tasks: Vec<String>,
}

fn linked_tasks(conn: &rusqlite::Connection, b: &RemoveMessages) -> rusqlite::Result<Vec<Value>> {
    room_tasks(conn, &b.room, Some(&b.event_ids))
}

pub(super) fn clear_room_history(conn: &rusqlite::Connection, room: &str) -> Result<(), String> {
    for task in room_tasks(conn, room, None).map_err(|e| e.to_string())? {
        if task["reminder"] == true && let Some(id) = task["id"].as_str() {
            crate::tasks::store::remove_task(conn, id)?;
        }
    }
    let mut saved = read_saved(conn)?;
    saved.retain(|s| s.room != room);
    write_saved(conn, &saved)
}

fn room_tasks(conn: &rusqlite::Connection, target: &str, ids: Option<&[String]>) -> rusqlite::Result<Vec<Value>> {
    let mut stmt = conn.prepare("SELECT t.id,t.title,t.notes,r.task IS NOT NULL AND NOT EXISTS (SELECT 1 FROM task_comments WHERE task_id=t.id) FROM tasks t
        JOIN task_lists l ON l.id=t.list_id LEFT JOIN chat_reminders r ON r.task=t.id
        WHERE l.kind='local' AND l.detached=0 AND instr(t.notes,'/mail#/chat/')>0
        AND NOT EXISTS (SELECT 1 FROM tasks child WHERE child.parent_uid=t.uid AND child.list_id=t.list_id)")?;
    let mut tasks = Vec::new();
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let notes: String = row.get(2)?;
        let Some((_, path)) = notes.trim_end().rsplit_once("/mail#/chat/") else { continue };
        let Some((room, event)) = path.split_once('/') else { continue };
        let decode = |s: &str| url::form_urlencoded::parse(s.as_bytes()).next().map(|p| p.0.into_owned()).unwrap_or_default();
        if decode(room) == target && ids.is_none_or(|list| list.contains(&decode(event))) {
            tasks.push(json!({"id": row.get::<_, String>(0)?, "title": row.get::<_, String>(1)?, "reminder": row.get::<_, bool>(3)?}));
        }
    }
    Ok(tasks)
}

fn remove_local(tx: &rusqlite::Connection, identity: &str, account: &str, b: &RemoveMessages) -> Result<(), String> {
    for id in &b.event_ids {
        tx.execute("INSERT OR IGNORE INTO chat_removed(identity,room,event) VALUES (?,?,?)", [identity, &b.room, id]).map_err(|e| e.to_string())?;
        db::chat_index::utd_resolved(tx, account, id)?;
        db::chat_index::file_done(tx, account, id)?;
        tx.execute("DELETE FROM chat_kept WHERE account=? AND room_id=? AND event_id=?", [account, &b.room, id])
            .map_err(|e| e.to_string())?;
    }
    let mut saved = read_saved(tx)?;
    saved.retain(|s| s.room != b.room || !b.event_ids.contains(&s.event_id));
    write_saved(tx, &saved)?;
    Ok(())
}

/// The most messages one request removes (the app sends larger selections
/// in parts).
pub const MAX_REMOVE: usize = 500;

fn check_remove_count(n: usize) -> Result<(), AppError> {
    if n == 0 {
        return Err(AppError::BadRequest("No messages selected".into()));
    }
    if n > MAX_REMOVE {
        return Err(AppError::BadRequest(format!("At most {MAX_REMOVE} messages can be removed at a time"))
            .with_code(crate::error::codes::CHAT_REMOVE_TOO_MANY)
            .with_detail(MAX_REMOVE.to_string()));
    }
    Ok(())
}

/// Remove the messages, and the linked private tasks that are reminders or
/// that the user chose, in the caller's transaction. Tasks go through the
/// task store, so task webhooks and agents hear of them.
fn remove_with_tasks(tx: &rusqlite::Connection, identity: &str, account: &str, b: &RemoveMessages, tasks: &[Value]) -> Result<(), String> {
    for task in tasks {
        if let Some(id) = task["id"].as_str()
            && (task["reminder"] == true || b.tasks.iter().any(|t| t == id))
        {
            crate::tasks::store::remove_task(tx, id)?;
        }
    }
    remove_local(tx, identity, account, b)
}

pub async fn remove_messages(
    Extension(session): Extension<SessionState>,
    Extension(pool): Extension<Arc<db::pool::DbPoolManager>>,
    Json(mut b): Json<RemoveMessages>,
) -> Result<Response, AppError> {
    use crate::matrix::index;
    let user = session.user_hash.clone();
    check_remove_count(b.event_ids.len())?;
    b.event_ids.sort();
    b.event_ids.dedup();
    for id in &b.event_ids {
        check_ids(&b.room, id)?;
    }
    let (c, room) = joined(&user, &b.room).await?;
    let timeline = c.timeline(room.room_id()).await.map_err(AppError::InternalError)?;
    let visible: std::collections::HashSet<_> = timeline.items().await.iter()
        .filter_map(|item| item.as_event()?.event_id().map(|id| id.to_string())).collect();
    let hidden = index::removed(&user, &c.client).await.map_err(AppError::InternalError)?;
    let mut failed = Vec::new();
    b.event_ids.retain(|id| {
        let known = visible.contains(id) || hidden.contains(&(b.room.clone(), id.clone()));
        if !known {
            failed.push(id.clone());
        }
        known
    });
    let identity = c.client.user_id().ok_or_else(|| AppError::NotFound("No account".into()))?.to_string();
    let account = c.account.as_str();
    let guard = index::history_lock(&user, account).await;
    let result = db::pool::with_user_db(&pool, &session.user_hash, move |conn| {
        let _guard = guard;
        let tx = db::write_tx(conn).map_err(|e| e.to_string())?;
        let tasks = linked_tasks(&tx, &b).map_err(|e| e.to_string())?;
        if b.preview {
            return Ok(json!({"tasks": tasks}));
        }
        remove_with_tasks(&tx, &identity, account, &b, &tasks)?;
        tx.commit().map_err(|e| e.to_string())?;
        // Only once the removal is stored (still under the lock): a retry
        // finds the messages hidden and removes them from search again.
        index::remove_indexed(&user, account, &b.room, &b.event_ids)?;
        Ok(json!({"removed": b.event_ids, "failed": failed}))
    }).await.map_err(AppError::InternalError)?;
    Ok(Json(result).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rooms_without_features_take_everything() {
        assert!(supports(None, "reaction"));
        assert_eq!(reaction_refusal(None, "👍"), None);
        assert_eq!(reaction_refusal(None, "mxc://example.com/abc"), None);
        assert_eq!(reaction_limit(None), None);
        assert_eq!(edit_refusal(None, 0, u64::MAX, 99), None);
        assert_eq!(delete_refusal(None, 0, u64::MAX), None);
    }

    #[test]
    fn features_name_what_the_network_takes() {
        let wa = json!({"reaction": 2, "reaction_count": 1, "edit": 2, "edit_max_age": 900, "edit_max_count": 10, "delete": 2, "delete_max_age": 172800});
        assert_eq!(reaction_refusal(Some(&wa), "😂"), None);
        assert_eq!(reaction_refusal(Some(&wa), "mxc://example.com/abc"), Some(CHAT_REACTION_NOT_ALLOWED));
        assert_eq!(reaction_limit(Some(&wa)), Some(1));
        assert_eq!(edit_refusal(Some(&wa), 1_000_000, 1_000_000 + 899_000, 0), None);
        assert_eq!(edit_refusal(Some(&wa), 1_000_000, 1_000_000 + 901_000, 0), Some(CHAT_TOO_OLD));
        assert_eq!(edit_refusal(Some(&wa), 0, 1, 10), Some(CHAT_EDIT_LIMIT));
        assert_eq!(delete_refusal(Some(&wa), 0, 172_800_000), None);
        assert_eq!(delete_refusal(Some(&wa), 0, 172_800_001), Some(CHAT_TOO_OLD));

        // Features without a key: not supported.
        let none = json!({"reply": 2});
        assert_eq!(reaction_refusal(Some(&none), "👍"), Some(CHAT_NOT_SUPPORTED));
        assert_eq!(edit_refusal(Some(&none), 0, 0, 0), Some(CHAT_NOT_SUPPORTED));
        assert_eq!(delete_refusal(Some(&none), 0, 0), Some(CHAT_NOT_SUPPORTED));

        let set = json!({"reaction": 1, "allowed_reactions": ["👍", "❤️"], "custom_emoji_reactions": true});
        assert_eq!(reaction_refusal(Some(&set), "❤️"), None);
        assert_eq!(reaction_refusal(Some(&set), "😂"), Some(CHAT_REACTION_NOT_ALLOWED));
        let slack = json!({"reaction": 2, "custom_emoji_reactions": true});
        assert_eq!(reaction_refusal(Some(&slack), "mxc://example.com/abc"), None);
    }

    #[test]
    fn forwarded_messages_lose_their_relations() {
        let reply = json!({"type": "m.room.message", "content": {"msgtype": "m.text", "body": "hi", "m.relates_to": {"m.in_reply_to": {"event_id": "$a"}}, "m.mentions": {"user_ids": ["@bob:example.com"]}}});
        assert_eq!(forward_content(&reply), Some(("m.room.message".into(), json!({"msgtype": "m.text", "body": "hi"}), false)));
        let edit = json!({"type": "m.room.message", "content": {"msgtype": "m.text", "body": "* new", "m.new_content": {"msgtype": "m.text", "body": "new"}, "m.relates_to": {"rel_type": "m.replace", "event_id": "$a"}}});
        assert_eq!(forward_content(&edit).map(|f| f.1), Some(json!({"msgtype": "m.text", "body": "new"})));
        let image = json!({"type": "m.room.message", "content": {"msgtype": "m.image", "body": "a.png", "url": "mxc://example.com/x"}});
        assert!(forward_content(&image).is_some_and(|f| f.2));
        let sticker = json!({"type": "m.sticker", "content": {"body": "s", "url": "mxc://example.com/s"}});
        assert!(forward_content(&sticker).is_some_and(|f| f.2));
        assert_eq!(forward_content(&json!({"type": "m.room.message", "content": {}})), None);
        let profiled = json!({"type": "m.room.message", "content": {"msgtype": "m.text", "body": "hi", "com.beeper.per_message_profile": {"id": "p", "displayname": "Bank"}, "fi.mau.whatsapp.undecryptable": true}});
        assert_eq!(forward_content(&profiled).map(|f| f.1), Some(json!({"msgtype": "m.text", "body": "hi"})), "bridge markers stay behind");
        assert_eq!(forward_content(&json!({"type": "m.reaction", "content": {}})), None);
    }

    #[test]
    fn removal_is_idempotent_and_scoped_to_the_users_room() {
        let conn = crate::db::pool::open_test_db();
        let b = RemoveMessages { room: "!r:example.com".into(), event_ids: vec!["$a".into(), "$b".into()], preview: false, tasks: vec![] };
        let saved = |id: &str| Saved { room: b.room.clone(), event_id: id.into(), saved_at: 1 };
        write_saved(&conn, &[saved("$a"), saved("$c")]).unwrap();
        db::chat_kept::note_media(&conn, "main", &b.room, "$b", 1, "{}", 1).unwrap();
        for _ in 0..2 {
            remove_local(&conn, "@alice:example.com", "main", &b).unwrap();
        }
        let count = |identity: &str| conn.query_row("SELECT COUNT(*) FROM chat_removed WHERE identity=?", [identity], |r| r.get::<_, i64>(0)).unwrap();
        assert_eq!(count("@alice:example.com"), 2);
        assert_eq!(count("@bob:example.com"), 0);
        assert!(db::chat_kept::media(&conn, "main", "$b").unwrap().is_none());
        let saved = read_saved(&conn).unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].event_id, "$c");
    }

    #[test]
    fn removal_takes_at_most_max_remove_messages() {
        assert!(check_remove_count(0).is_err());
        assert!(check_remove_count(1).is_ok());
        assert!(check_remove_count(MAX_REMOVE).is_ok());
        let err = check_remove_count(MAX_REMOVE + 1).unwrap_err();
        assert!(matches!(&err, AppError::Coded { code, .. } if *code == crate::error::codes::CHAT_REMOVE_TOO_MANY), "{err:?}");
    }

    #[test]
    fn removing_linked_tasks_notes_them_for_task_webhooks() {
        let conn = crate::db::pool::open_test_db();
        conn.execute_batch("INSERT INTO task_lists(id,kind,name) VALUES(100,'local','Tasks');
            INSERT INTO tasks(id,list_id,uid,raw,title,notes) VALUES
            ('rem',100,'rem','','Reminder','https://mail.example.com/mail#/chat/!r%3Aexample.com/%24e'),
            ('pick',100,'pick','','Chosen','https://mail.example.com/mail#/chat/!r%3Aexample.com/%24e'),
            ('keep',100,'keep','','Kept','https://mail.example.com/mail#/chat/!r%3Aexample.com/%24e');
            INSERT INTO chat_reminders VALUES('rem');
            INSERT INTO webhooks(id,name,url_sealed,url_display,secret_sealed,scopes,events,created_at,updated_at)
            VALUES('wh_1','w',x'01','https://hooks.example.com',x'02','tasks.read','task.deleted',1,1);").unwrap();
        let b = RemoveMessages { room: "!r:example.com".into(), event_ids: vec!["$e".into()], preview: false, tasks: vec!["pick".into()] };
        let tasks = linked_tasks(&conn, &b).unwrap();
        remove_with_tasks(&conn, "@alice:example.com", "main", &b, &tasks).unwrap();
        let left: Vec<String> = conn.prepare("SELECT id FROM tasks ORDER BY id").unwrap()
            .query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
        assert_eq!(left, ["keep"]);
        let noted: Vec<String> = conn.prepare("SELECT task_id FROM task_hook_changes ORDER BY task_id").unwrap()
            .query_map([], |r| r.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
        assert_eq!(noted, ["pick", "rem"]);
    }

    #[test]
    fn private_reminders_require_review_after_editing() {
        let conn = crate::db::pool::open_test_db();
        conn.execute_batch("INSERT INTO task_lists(id,kind,name) VALUES(100,'local','Tasks'),(101,'matrix','Shared');
            INSERT INTO tasks(id,list_id,uid,raw,title,notes) VALUES
            ('a',100,'a','','Reminder','https://mail.example.com/mail#/chat/!r%3Aexample.com/%24e'),
            ('b',101,'b','','Shared','https://mail.example.com/mail#/chat/!r%3Aexample.com/%24e');
            INSERT INTO chat_reminders VALUES('a');").unwrap();
        let mut b = RemoveMessages { room: "!r:example.com".into(), event_ids: vec!["$e".into()], preview: true, tasks: vec![] };
        let tasks = linked_tasks(&conn, &b).unwrap();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0]["reminder"], true);
        conn.execute("UPDATE tasks SET title='Edited' WHERE id='a'", []).unwrap();
        assert_eq!(linked_tasks(&conn, &b).unwrap()[0]["reminder"], false);
        b.event_ids.clear();
        assert!(linked_tasks(&conn, &b).unwrap().is_empty());
    }

    #[test]
    fn clear_room_history_removes_only_saved_messages_and_private_reminders_in_that_room() {
        let conn = db::pool::open_test_db();
        conn.execute_batch("INSERT INTO task_lists(id,kind,name) VALUES(100,'local','Tasks'),(101,'matrix','Shared');
            INSERT INTO tasks(id,list_id,uid,raw,title,notes) VALUES
            ('private',100,'private','','Reminder','https://mail.example.com/mail#/chat/!r%3Aexample.com/%24a'),
            ('other',100,'other','','Reminder','https://mail.example.com/mail#/chat/!s%3Aexample.com/%24b'),
            ('shared',101,'shared','','Shared','https://mail.example.com/mail#/chat/!r%3Aexample.com/%24a');
            INSERT INTO chat_reminders VALUES('private'),('other');").unwrap();
        write_saved(&conn, &[
            Saved { room: "!r:example.com".into(), event_id: "$a".into(), saved_at: 1 },
            Saved { room: "!s:example.com".into(), event_id: "$b".into(), saved_at: 2 },
        ]).unwrap();

        clear_room_history(&conn, "!r:example.com").unwrap();

        let tasks: Vec<String> = conn.prepare("SELECT id FROM tasks ORDER BY id").unwrap()
            .query_map([], |row| row.get(0)).unwrap().collect::<Result<_, _>>().unwrap();
        assert_eq!(tasks, ["other", "shared"]);
        assert_eq!(read_saved(&conn).unwrap()[0].event_id, "$b");
        assert_eq!(read_saved(&conn).unwrap().len(), 1);
    }

    #[test]
    fn saved_list_is_newest_first_without_duplicates() {
        let s = |e: &str, at: u64| Saved { room: "!r:example.com".into(), event_id: e.into(), saved_at: at };
        let list = add_saved(add_saved(Vec::new(), s("$a", 1)), s("$b", 2));
        assert_eq!(list, vec![s("$b", 2), s("$a", 1)]);
        let list = add_saved(list, s("$a", 3));
        assert_eq!(list, vec![s("$a", 3), s("$b", 2)]);
        assert_eq!(remove_saved(list.clone(), "!r:example.com", "$a"), vec![s("$b", 2)]);
        assert_eq!(parse_saved(Some(&serde_json::to_string(&list).unwrap())), list);
        assert_eq!(parse_saved(Some("not json")), Vec::<Saved>::new());
        assert_eq!(parse_saved(None), Vec::<Saved>::new());
        let mut long = Vec::new();
        for i in 0..(MAX_SAVED + 5) {
            long = add_saved(long, s(&format!("$e{i}"), i as u64));
        }
        assert_eq!(long.len(), MAX_SAVED);
        assert_eq!(long[0].event_id, format!("$e{}", MAX_SAVED + 4));
    }
}

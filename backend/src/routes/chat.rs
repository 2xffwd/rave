//! Matrix chat routes (feature `matrix`, spike): `/api/chat/*`. See
//! [`crate::matrix`].
//!
//! Contract (the web app codes against it):
//!
//! - `GET /state` → `{mode: "internal"|"external", server_name, connected,
//!   user_id, bridges_available, external_available, external,
//!   server_chat_off}`; `server_chat_off`: this server's own chat was turned
//!   off (no `MATRIX_MODE=internal`) while the user had it on, their account
//!   kept for when it is on again (also with `mode: null`); `external`
//!   (the user's own account on another homeserver, next to the internal
//!   one) is null or `{user_id, device_id, homeserver, server_name, auth
//!   ("password"|"oauth"), token_rejected}`.
//! - External account (`crate::matrix::external`): `POST /connect/discover
//!   {server}` (a Matrix ID, server name or URL) → `{homeserver,
//!   server_name, oauth: null|{issuer, device_code, registration}, password,
//!   sliding_sync, oauth_redirect (whether browser sign-in can come back
//!   here)}`; `POST /connect/password {homeserver, user, password}` →
//!   `{user_id}`; `POST /connect/oauth/start {server}` → `{url}` (open it;
//!   the homeserver sends the browser back to `GET /connect/oauth/callback`,
//!   which redirects to `/mail?chat_connect=connected|cancelled|expired|
//!   failed#/settings/chat`); `POST /connect/device-code {server}` and `GET`
//!   → `{status: "pending", user_code, verification_uri,
//!   verification_uri_complete, expires_at} | {status: "connected",
//!   user_id} | {status: "denied"|"expired"} | {status: "failed", error}`,
//!   `DELETE` cancels; `DELETE /connect/external` disconnects (signs the
//!   device out).
//! - Encryption, per account (`?account=main|external`, body `account` for
//!   POSTs; default main): `GET /crypto/state`, `POST /crypto/recover
//!   {recovery_key}`, `GET /crypto/verify` → the verification flow
//!   (`matrix::verify::Verifier::state`), `POST /crypto/verify {action:
//!   start|accept|confirm|mismatch|cancel}`.
//! - Invites: `GET /rooms` lists them in `invite_list` (`{id, name, inviter,
//!   inviter_name, direct, account, homeserver, network}`); `POST
//!   /rooms/{id}/join` accepts, `POST /rooms/{id}/leave` declines (or leaves
//!   a joined room).
//! - `GET /rooms` → `{rooms: [Room], invites, bridge_rooms: [Room]}`,
//!   newest first; `bridge_rooms` are the bridges' management rooms (the
//!   bot's notices, `bridge_room` the bridge's id), kept out of `rooms`.
//!   `Room` =
//!   `{id, name, encrypted, direct, is_group, network (null for the internal
//!   account's plain Matrix rooms, `matrix` for an external account's),
//!   account ("main"|"external"), homeserver (the external account's server
//!   name, else null), unread, notifications, notify ("all"|"mentions"|
//!   "off": the notification level, `off` while snoozed), notify_custom (the
//!   user's own level for the room, not the default), snoozed_until (ms or
//!   null), muted (`notify` is off), logins (the user's network logins the
//!   room is in, `whatsapp:46700000000`; see [`super::chat_notify`] and
//!   [`crate::matrix::mute`]), low_priority, ts, last,
//!   avatar (the room's picture, else in a chat with one person theirs: a
//!   path under `/api`, `/chat/avatar?account=…&mxc=…`, to which the web app
//!   adds `&size=48|96`; or null),
//!   features (the bridge's `com.beeper.room_features` content or null)}`;
//!   `last` = `{sender, sender_name, own, kind, body, formatted, msgtype,
//!   filename, type}` for the newest event with something to show (kinds as
//!   in the timeline: `message`, `media`, `sticker`, `poll`, `call`, `utd`;
//!   not reactions, state or redactions), or null. `is_group`: the
//!   bridge's room type, else not when direct, else more than two joined
//!   members besides bridge bots. `bridge_room`: the bridge id of a
//!   management room, else null.
//! - `GET /rooms/{id}/timeline?back=N` (older events loaded until there
//!   are at least N messages or the room's start; a total, not a step) →
//!   `{messages: [{event_id, sender, sender_name, sender_avatar, own, ts,
//!   body, formatted, msgtype, filename, kind}], utd, prev_available, stale,
//!   as_of}`, oldest first. `stale`: answered from Rave's copy of the room's
//!   newest page because the homeserver was slow (`as_of` when it was
//!   rendered, ms; else null); the fresh page follows as `ChatTimelineFresh`,
//!   see [`super::chat_timeline`]. Outgoing messages can include `delivery_status` with
//!   state, delivered and read counts, and total (null when unknown).
//!   `sender_avatar` as `avatar` below, or null. `kind`:
//!   `message` (`body` the text), `media` (`msgtype` m.image/m.file/m.video/
//!   m.audio, `filename`, `body` the caption or null), `sticker`, `poll`
//!   (`body` the question or null), `call`, `redacted`, `other` (not shown
//!   yet) or `utd:…` (could not be decrypted; the only kind that means so).
//!   `formatted` HTML (`org.matrix.custom.html`, unsanitized: the browser
//!   sanitizes) or null; `body` and `formatted` capped at 64 KiB. `media`
//!   for media and stickers (else null): `{msgtype (m.image/m.video/m.audio/
//!   m.file/m.sticker), mimetype, size, width, height, duration (ms), mxc,
//!   encrypted, thumbnail: {mimetype, width, height} | null}`; the bytes come
//!   from `GET /rooms/{id}/media/{event_id}` (`?thumbnail=1`, `?download=1`),
//!   never the file's key. `in_reply_to`: the answered message `{event_id,
//!   sender, sender_name, own, kind, body (300 bytes), msgtype, filename}`
//!   (sender null while it could not be loaded) or null; `thread_root`: the
//!   thread's root event ID for a message in a thread; `thread_replies`: on
//!   a root, how many answers the server counts (else null).
//!   `reactions`: `[{key, count, own, senders: [{user_id, name, own}], image,
//!   shortcode}]` (see [`super::chat_actions::reactions_json`]); `edited`:
//!   the text was corrected (`body`/`formatted` are the latest);
//!   `editable` / `redactable`: the user may edit / delete it (their own;
//!   the room's features may still say no, see [`super::chat_actions`]).
//!   `link_previews`: the bridge's previews of links in the message
//!   (`com.beeper.linkpreviews`) as `[{index, url, title, description, site,
//!   image: {width, height, mimetype} | null}]`; the picture from `GET
//!   /rooms/{id}/media/{previews_event}?preview=<index>` (`previews_event`:
//!   the message or its edit that carries them; null without previews).
//!   Bridge special messages ([`crate::matrix::special`]): more kinds
//!   `system` (`system` the icon: timer, history, calendar, pin, payment,
//!   security, info), `waiting`, `unsupported`, `view_once`; `call_type`,
//!   `call_missed`; `poll` `{question, options: [{id, text}],
//!   max_selections, disclosed}` or null; `contact` (a vCard file);
//!   `forwarded`; `disappearing`; `profile_id` (a bot's own profile, whose
//!   name and picture are `sender_name` / `sender_avatar`) or null.
//! - `GET /rooms/{id}/events/{event}/source` → the event's JSON, see
//!   [`super::chat_source`].
//! - `POST /rooms/{id}/attachments` (multipart: `file`, optional `caption`,
//!   `width`, `height`, `duration` (ms), `thumbnail` + `thumbnail_width` +
//!   `thumbnail_height`, `voice=1` + `waveform`, `reply_to`, `thread`) →
//!   `{status: "sent"}` once uploaded and sent; 413
//!   `CHAT_FILE_TOO_LARGE` / 415 `CHAT_FILE_NOT_ALLOWED` when the room's
//!   network (`features.file`) or the homeserver does not take it.
//!   `sender_name` falls back to the Matrix ID. `own`: sent by the user, here
//!   or from their phone through a bridge (double puppeting, else the ghost
//!   of their own network account).
//! - `POST /rooms/{id}/messages` `{body, formatted?, plain?, mentions?,
//!   room_mention?, reply_to?, thread?, also_in_room?}` → `{status:
//!   "queued"}`; see [`super::chat_compose`].
//! - `GET /rooms/{id}/members` → `{members: [{user_id, name, avatar}]}`
//!   (for mentions; `avatar` as in `Room`).
//! - `GET /rooms/{id}/members/{user}` → one person's profile (name, picture,
//!   network, bridge identifiers); see [`super::chat_profile`].
//! - `GET /avatar?account=main|external&mxc=mxc://…&size=48|96` → a square
//!   thumbnail (PNG/JPEG/WebP/GIF only) of an avatar, fetched by that
//!   account's client; see [`super::chat_media::avatar`].
//! - `POST /rooms/{id}/read` `{event_id}` → `{status: "ok"}`: read receipt
//!   and read marker up to that event.
//! - `POST /read-all` → `{rooms, failed}`: the same for every joined room
//!   with unread messages (all accounts), up to its newest event.
//! - `POST /viewing` `{room, open}` → `{status: "ok"}`: a window shows the
//!   room in front (repeated at least every minute) or stopped; no push for
//!   its messages while it does.
//! - Unknown or not joined room → 404 `NOT_FOUND`; a malformed room ID → 400.
//! - `GET /bridges/{id}/login` → while running `{login_id, step}`; for 10
//!   minutes after it ended `{login_id, finished: {result: "complete" |
//!   "error" | "cancelled", step (the last step, or `{type: "error",
//!   errcode, error}`), at (ms)}}`; 404 when there was none.
//! - WebSocket: `ChatMessage {room, room_name, sender, sender_name, own,
//!   network, body, formatted, msgtype, kind, filename, event_id, ts,
//!   bridge_room?}` for new messages (`bridge_room` in a management room) (`kind`: `message`, `media`, `edit` or `other`);
//!   `ChatRoomUpdate {room: Room}` when what the list shows of a room changed
//!   (at most one per room and second); `ChatBridgeLogin {bridge, login_id,
//!   step}`; `ChatTimelineChange {room, kind}` when a reaction came or went
//!   (`reaction`) or a message was deleted (`redaction`); `ChatTyping {room,
//!   users}` (see [`super::chat_typing`]); `ChatTimelineFresh {room, back,
//!   base, messages, utd, prev_available}` after a `stale` timeline (see
//!   [`super::chat_timeline`]).
//! - `PUT /rooms/{id}/typing` `{typing}`: see [`super::chat_typing`].
//! - Reactions, edits, deletions, forwarding, marked unread and saved
//!   messages: see [`super::chat_actions`].
//! - `POST /direct {user_id, room}` → `{room, created, joined}`: the
//!   one-to-one chat with someone mentioned in `room`, found or opened; see
//!   [`super::chat_direct`].

use axum::extract::{Path, Query};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Extension, Json};
use matrix_sdk::event_cache::PaginationStatus;
use matrix_sdk::ruma::{OwnedEventId, RoomId};
use matrix_sdk::room::Receipts;
use matrix_sdk::{Client, Room};
use matrix_sdk_ui::timeline::{MsgLikeKind, TimelineDetails, TimelineItemContent};
use serde::Deserialize;
use serde_json::json;

use crate::auth::session::SessionState;
use crate::error::AppError;
use crate::matrix::bridges::{BridgeLogins, LoginError};
use crate::matrix::media::media_info;
use crate::matrix::external::{self, DeviceLogin, OAuthOutcome};
use crate::matrix::rooms::{cap, message_shown, Shown, MAX_BODY, MEDIA_TYPES};
use crate::matrix::special;
use crate::matrix::{self, Account, MatrixManager, UserClient};

/// A bridge refused a login step or could not be reached.
const CHAT_BRIDGE_FAILED: &str = "CHAT_BRIDGE_FAILED";
/// The recovery key did not open secret storage.
const CHAT_RECOVERY_FAILED: &str = "CHAT_RECOVERY_FAILED";
/// A verification step could not be taken (none running, no identity, ...).
const CHAT_VERIFY_FAILED: &str = "CHAT_VERIFY_FAILED";

fn manager() -> Result<&'static std::sync::Arc<MatrixManager>, AppError> {
    matrix::global().ok_or_else(|| AppError::ServiceUnavailable("Chat is not set up".to_string()))
}

pub(crate) async fn client(user: &str) -> Result<std::sync::Arc<UserClient>, AppError> {
    manager()?.get(user).await.ok_or_else(|| AppError::NotFound("Matrix is not connected".to_string()))
}

pub(crate) async fn account_client(user: &str, account: Account) -> Result<std::sync::Arc<UserClient>, AppError> {
    manager()?
        .get_account(user, account)
        .await
        .ok_or_else(|| AppError::NotFound("Matrix is not connected".to_string()))
}

/// The joined room `id` among the user's accounts, with its account's client.
pub(crate) async fn joined(user: &str, id: &str) -> Result<(std::sync::Arc<UserClient>, Room), AppError> {
    let rid = room_id(id)?;
    let clients = manager()?.all(user).await;
    if clients.is_empty() {
        return Err(AppError::NotFound("Matrix is not connected".to_string()));
    }
    for c in clients {
        if let Ok(room) = joined_room(&c.client, rid.as_str()) {
            matrix::timing::note(&c.client, c.account, Some(rid.as_str()));
            return Ok((c, room));
        }
    }
    Err(AppError::NotFound("No such chat".to_string()))
}

/// A room the user is in or invited to, among their accounts.
async fn any_room(user: &str, id: &str) -> Result<(std::sync::Arc<UserClient>, Room), AppError> {
    let rid = room_id(id)?;
    for c in manager()?.all(user).await {
        if let Some(room) = c.client.get_room(rid) {
            return Ok((c, room));
        }
    }
    Err(AppError::NotFound("No such chat".to_string()))
}

#[derive(Deserialize, Default)]
pub struct AccountQuery {
    #[serde(default)]
    pub account: Account,
}

fn room_id(id: &str) -> Result<&RoomId, AppError> {
    <&RoomId>::try_from(id).map_err(|_| AppError::BadRequest("bad room id".to_string()))
}

/// A room the user has joined; 404 for one unknown, invited or left.
pub(crate) fn joined_room(client: &Client, id: &str) -> Result<Room, AppError> {
    client
        .get_room(room_id(id)?)
        .filter(|r| r.state() == matrix_sdk::RoomState::Joined)
        .ok_or_else(|| AppError::NotFound("No such chat".to_string()))
}

#[derive(Deserialize)]
pub struct PasswordBody {
    /// A Matrix ID, server name or homeserver URL.
    pub homeserver: String,
    pub user: String,
    pub password: String,
}

/// `POST /api/chat/connect/password`: connect an external account with a
/// password (legacy login); the password is used once and not kept.
/// Sign-ins to and lookups of other homeservers per user, per window: Rave
/// must not be a relay for guessing passwords or probing hosts.
const CONNECT_WINDOW: std::time::Duration = std::time::Duration::from_secs(600);
const MAX_PASSWORD_TRIES: usize = 10;
const MAX_LOOKUPS: usize = 30;

/// When each user tried, by user and kind (`password`, `lookup`).
type ConnectTries = std::collections::HashMap<(String, &'static str), std::collections::VecDeque<std::time::Instant>>;
static CONNECT_TRIES: std::sync::LazyLock<std::sync::Mutex<ConnectTries>> = std::sync::LazyLock::new(Default::default);

/// Counts a try of `kind` for `user`: refused (429) past `max` in
/// [`CONNECT_WINDOW`].
fn connect_try(user: &str, kind: &'static str, max: usize) -> Result<(), AppError> {
    let now = std::time::Instant::now();
    let mut tries = CONNECT_TRIES.lock().unwrap();
    tries.retain(|_, t| t.back().is_some_and(|last| now.duration_since(*last) < CONNECT_WINDOW));
    let mine = tries.entry((user.to_string(), kind)).or_default();
    if !within_limit(mine, now, max) {
        return Err(AppError::Status {
            status: StatusCode::TOO_MANY_REQUESTS,
            code: "CHAT_CONNECT_RATE_LIMITED",
            message: "Too many attempts; try again in a few minutes".to_string(),
        });
    }
    Ok(())
}

/// Drops tries older than the window and records this one when fewer than
/// `max` are left.
fn within_limit(tries: &mut std::collections::VecDeque<std::time::Instant>, now: std::time::Instant, max: usize) -> bool {
    while tries.front().is_some_and(|t| now.duration_since(*t) >= CONNECT_WINDOW) {
        tries.pop_front();
    }
    if tries.len() >= max {
        return false;
    }
    tries.push_back(now);
    true
}

pub async fn connect_password(
    Extension(session): Extension<SessionState>,
    Json(b): Json<PasswordBody>,
) -> Result<Response, AppError> {
    if b.user.trim().is_empty() || b.user.len() > 512 || b.password.is_empty() || b.password.len() > 1024 {
        return Err(AppError::BadRequest("Enter your Matrix user name and password".to_string()));
    }
    connect_try(&session.user_hash, "password", MAX_PASSWORD_TRIES)?;
    let user_id = manager()?
        .connect_external_password(&session.user_hash, &b.homeserver, &b.user, &b.password)
        .await
        .map_err(AppError::BadRequest)?;
    Ok(Json(json!({ "user_id": user_id })).into_response())
}

#[derive(Deserialize)]
pub struct ServerBody {
    /// A Matrix ID, server name or homeserver URL.
    pub server: String,
}

/// The address the homeserver sends the browser back to, before
/// [`external::CALLBACK_PATH`]: `MATRIX_PUBLIC_URL`, else
/// `WEBAUTHN_RP_ORIGIN` with the base path, else the browser's own origin
/// (the `Origin` of this same-origin request) with the base path. `None`
/// when it is not https (homeservers only send browsers back to https,
/// localhost aside).
fn oauth_public_url(config: &crate::config::AppConfig, headers: &axum::http::HeaderMap) -> Option<String> {
    let m = matrix::global()?;
    let base = config.base_path.clone().unwrap_or_default();
    let url = m.ext.public_url.clone().or_else(|| {
        let origin = config
            .webauthn_rp_origin
            .clone()
            .filter(|o| !o.trim().is_empty())
            .or_else(|| headers.get(axum::http::header::ORIGIN).and_then(|v| v.to_str().ok()).map(str::to_string))?;
        Some(format!("{}{}", origin.trim().trim_end_matches('/'), base.trim_end_matches('/')))
    })?;
    let parsed = url::Url::parse(&url).ok()?;
    let local = matches!(parsed.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    (parsed.scheme() == "https" || local).then_some(url)
}

/// `POST /api/chat/connect/discover` `{server}`: the homeserver behind a
/// Matrix ID or server name and how one signs in there.
pub async fn connect_discover(
    Extension(session): Extension<SessionState>,
    Extension(config): Extension<std::sync::Arc<crate::config::AppConfig>>,
    headers: axum::http::HeaderMap,
    Json(b): Json<ServerBody>,
) -> Result<Response, AppError> {
    let m = manager()?;
    if !m.ext.enabled {
        return Err(AppError::NotFound("Connecting Matrix accounts is turned off on this server".to_string()));
    }
    connect_try(&session.user_hash, "lookup", MAX_LOOKUPS)?;
    let (_, d) = external::discover(&m.ext.net, &b.server).await.map_err(AppError::BadRequest)?;
    let mut v = serde_json::to_value(&d).unwrap_or_default();
    v["oauth_redirect"] = json!(oauth_public_url(&config, &headers).is_some());
    Ok(Json(v).into_response())
}

/// `POST /api/chat/connect/oauth/start` `{server}`: the homeserver's sign-in
/// page to open, plus a nonce cookie (Lax, so it comes back with the
/// homeserver's top-level redirect) tying the sign-in to this browser.
pub async fn connect_oauth_start(
    Extension(session): Extension<SessionState>,
    Extension(config): Extension<std::sync::Arc<crate::config::AppConfig>>,
    super::SecureCookies(secure): super::SecureCookies,
    headers: axum::http::HeaderMap,
    Json(b): Json<ServerBody>,
) -> Result<Response, AppError> {
    let public = oauth_public_url(&config, &headers).ok_or_else(|| {
        AppError::BadRequest("Sign-in in the browser needs Rave on https; sign in with a code instead".to_string())
    })?;
    connect_try(&session.user_hash, "lookup", MAX_LOOKUPS)?;
    let (url, nonce) = manager()?.oauth_start(&session.user_hash, &b.server, &public).await.map_err(AppError::BadRequest)?;
    let base = config.base_path.clone().unwrap_or_default();
    let secure = if secure { " Secure;" } else { "" };
    let cookie = format!(
        "{}={nonce}; HttpOnly;{secure} SameSite=Lax; Path={base}/api/chat/connect; Max-Age={}",
        external::NONCE_COOKIE,
        external::PENDING_TTL.as_secs()
    );
    let mut res = Json(json!({ "url": url })).into_response();
    if let Ok(v) = axum::http::HeaderValue::from_str(&cookie) {
        res.headers_mut().insert(axum::http::header::SET_COOKIE, v);
    }
    Ok(res)
}

#[derive(Deserialize)]
pub struct OAuthCallbackQuery {
    pub state: Option<String>,
    pub error: Option<String>,
}

/// `GET /api/chat/connect/oauth/callback`: the homeserver sends the browser
/// back here (no session: the sign-in is found by its state and must carry
/// the nonce cookie set when it started). Redirects to Settings → Chat with
/// the outcome.
pub async fn connect_oauth_callback(
    Extension(config): Extension<std::sync::Arc<crate::config::AppConfig>>,
    super::SecureCookies(secure): super::SecureCookies,
    axum::extract::RawQuery(raw): axum::extract::RawQuery,
    Query(q): Query<OAuthCallbackQuery>,
    headers: axum::http::HeaderMap,
) -> Response {
    let base = config.base_path.clone().unwrap_or_default();
    let secure = if secure { " Secure;" } else { "" };
    let clear = format!("{}=; HttpOnly;{secure} SameSite=Lax; Path={base}/api/chat/connect; Max-Age=0", external::NONCE_COOKIE);
    let outcome = match (manager(), q.state.as_deref()) {
        (Ok(m), Some(state)) if state.len() <= 512 => {
            let nonce = super::fetch_accounts::cookie_value(&headers, external::NONCE_COOKIE);
            m.oauth_finish(state, nonce.as_deref(), raw.as_deref().unwrap_or_default(), q.error.is_some()).await.1
        }
        _ => OAuthOutcome::Expired,
    };
    (
        StatusCode::SEE_OTHER,
        [
            (axum::http::header::LOCATION, format!("{base}/mail?chat_connect={}#/settings/chat", outcome.as_str())),
            (axum::http::header::SET_COOKIE, clear),
        ],
    )
        .into_response()
}

/// `POST /api/chat/connect/device-code` `{server}`: start a sign-in with a
/// code the user approves on another device; `GET` how it goes, `DELETE`
/// cancels.
pub async fn connect_device_code_start(
    Extension(session): Extension<SessionState>,
    Json(b): Json<ServerBody>,
) -> Result<Response, AppError> {
    connect_try(&session.user_hash, "lookup", MAX_LOOKUPS)?;
    let login = manager()?.device_code_start(&session.user_hash, &b.server).await.map_err(AppError::BadRequest)?;
    Ok(Json(login).into_response())
}

pub async fn connect_device_code_status(Extension(session): Extension<SessionState>) -> Result<Response, AppError> {
    let login: Option<DeviceLogin> = manager()?.ext.device_login(&session.user_hash);
    let login = login.ok_or_else(|| AppError::NotFound("No sign-in in progress".to_string()))?;
    Ok(Json(login).into_response())
}

pub async fn connect_device_code_cancel(Extension(session): Extension<SessionState>) -> Result<Response, AppError> {
    manager()?.ext.cancel_device_login(&session.user_hash);
    Ok(Json(json!({ "status": "ok" })).into_response())
}

/// `DELETE /api/chat/connect/external`: sign the external account's Rave
/// device out and forget it here.
pub async fn disconnect_external(Extension(session): Extension<SessionState>) -> Result<Response, AppError> {
    manager()?.disconnect_external(&session.user_hash).await.map_err(AppError::InternalError)?;
    Ok(Json(json!({ "status": "ok" })).into_response())
}

/// `POST /api/chat/connect/internal`: internal mode, turn chat on. Rave
/// registers (or signs in to) this user's account on its own chat server.
pub async fn connect_internal(Extension(session): Extension<SessionState>) -> Result<Response, AppError> {
    let user_id = manager()?
        .connect_internal(&session.user_hash, &session.email)
        .await
        .map_err(AppError::BadRequest)?;
    Ok(Json(json!({ "user_id": user_id })).into_response())
}

/// Which chat a user is offered: `internal` (this server's homeserver),
/// `external` (their own Matrix account may be connected, or one still is),
/// or none: then the web app shows no chat at all.
pub(crate) fn chat_mode(internal: bool, external_allowed: bool, external_connected: bool) -> Option<&'static str> {
    if internal {
        Some("internal")
    } else if external_allowed || external_connected {
        Some("external")
    } else {
        None
    }
}

/// Whether chat is offered to the user (see [`chat_mode`]); agent tokens
/// with chat scopes are made only then.
pub(crate) async fn chat_available(user: &str) -> bool {
    let Some(m) = matrix::global() else { return false };
    let connected = m.get_account(user, Account::External).await.is_some();
    chat_mode(m.internal().is_some(), m.ext.enabled, connected).is_some()
}

/// `GET /api/chat/state`: which mode this server runs and whether chat is on.
/// `mode: null` when chat is not offered to the user.
pub async fn state(Extension(session): Extension<SessionState>) -> Result<Response, AppError> {
    let Some(m) = matrix::global() else {
        return Ok(Json(json!({ "mode": null, "connected": false })).into_response());
    };
    let c = m.get(&session.user_hash).await;
    let ext = m.get_account(&session.user_hash, Account::External).await;
    // The user had this server's chat on and the administrator turned it off.
    let server_chat_off = m.internal_off_for(&session.user_hash);
    let Some(mode) = chat_mode(m.internal().is_some(), m.ext.enabled, ext.is_some()) else {
        return Ok(Json(json!({ "mode": null, "connected": false, "server_chat_off": server_chat_off })).into_response());
    };
    let external = ext.as_ref().map(|c| {
        let s = c.client.session();
        json!({
            "user_id": c.client.user_id().map(|u| u.to_string()),
            "device_id": c.client.device_id().map(|d| d.to_string()),
            "homeserver": c.client.homeserver().to_string(),
            "server_name": c.client.user_id().map(|u| u.server_name().to_string()),
            "auth": s.as_ref().map(external::auth_kind),
            "token_rejected": c.token_rejected.load(std::sync::atomic::Ordering::Relaxed),
        })
    });
    Ok(Json(json!({
        "mode": mode,
        "server_name": m.internal().map(|i| i.server_name.as_str()),
        "connected": c.is_some(),
        "user_id": c.as_ref().and_then(|c| c.client.user_id().map(|u| u.to_string())),
        "bridges_available": m.bridges().is_some_and(|b| b.configs().next().is_some()),
        "external_available": m.ext.enabled,
        "external": external,
        "server_chat_off": server_chat_off,
    }))
    .into_response())
}

/// `DELETE /api/chat/connect`: log the device out and forget it.
pub async fn disconnect(Extension(session): Extension<SessionState>) -> Result<Response, AppError> {
    manager()?.disconnect(&session.user_hash).await.map_err(AppError::InternalError)?;
    Ok(Json(json!({ "status": "ok" })).into_response())
}

#[derive(Deserialize)]
pub struct RecoverBody {
    pub recovery_key: String,
    #[serde(default)]
    pub account: Account,
}

/// `POST /api/chat/crypto/recover`: open secret storage with the recovery key
/// or passphrase (not kept): the device signs itself and key backup opens.
pub async fn recover(Extension(session): Extension<SessionState>, Json(b): Json<RecoverBody>) -> Result<Response, AppError> {
    let c = account_client(&session.user_hash, b.account).await?;
    let key = b.recovery_key.trim();
    if key.is_empty() || key.len() > 1024 {
        return Err(AppError::BadRequest("Enter your recovery key".to_string()));
    }
    let started = std::time::Instant::now();
    c.client.encryption().recovery().recover(key).await.map_err(|e| {
        tracing::info!(error = %e, "Matrix: recovery failed");
        AppError::Status {
            status: StatusCode::BAD_REQUEST,
            code: CHAT_RECOVERY_FAILED,
            message: "The recovery key did not open your secure backup".to_string(),
        }
    })?;
    let ms = started.elapsed().as_millis() as u64;
    tracing::info!(ms, "Matrix: recovered from secret storage");
    Ok(Json(json!({ "status": "ok", "ms": ms })).into_response())
}

/// `GET /api/chat/crypto/state?account=`: `{recovery (Enabled, Disabled,
/// Incomplete, Unknown), cross_signing, device_verified,
/// device_cross_signed_by_owner, backup_state, backup_on_server,
/// identity (the account has cross-signing at all), device_id}`.
pub async fn crypto_state(Extension(session): Extension<SessionState>, Query(q): Query<AccountQuery>) -> Result<Response, AppError> {
    let c = account_client(&session.user_hash, q.account).await?;
    let enc = c.client.encryption();
    let own = enc.get_own_device().await.ok().flatten();
    let backups = enc.backups();
    let keys = c.client.encryption().backups().fetch_exists_on_server().await.ok();
    let identity = match c.client.user_id() {
        Some(me) => enc.get_user_identity(me).await.ok().flatten().is_some(),
        None => false,
    };
    Ok(Json(json!({
        "recovery": format!("{:?}", enc.recovery().state()),
        "cross_signing": enc.cross_signing_status().await.map(|s| json!({
            "has_master": s.has_master, "has_self_signing": s.has_self_signing, "has_user_signing": s.has_user_signing,
        })),
        "device_verified": own.as_ref().map(|d| d.is_verified()),
        "device_cross_signed_by_owner": own.as_ref().map(|d| d.is_cross_signed_by_owner()),
        "backup_state": format!("{:?}", backups.state()),
        "backup_on_server": keys,
        "identity": identity,
        "device_id": c.client.device_id().map(|d| d.to_string()),
    }))
    .into_response())
}

/// `GET /api/chat/crypto/verify?account=`: the verification flow of this
/// device (see `matrix::verify::Verifier::state`).
pub async fn verify_state(Extension(session): Extension<SessionState>, Query(q): Query<AccountQuery>) -> Result<Response, AppError> {
    let c = account_client(&session.user_hash, q.account).await?;
    Ok(Json(c.verify.state()).into_response())
}

#[derive(Deserialize)]
pub struct VerifyBody {
    pub action: String,
    #[serde(default)]
    pub account: Account,
}

/// `POST /api/chat/crypto/verify` `{action, account}`: `start` (ask the
/// user's other devices), `accept` (their request), `confirm` (the emoji
/// match), `mismatch`, `cancel`. Returns the new state.
pub async fn verify_action(Extension(session): Extension<SessionState>, Json(b): Json<VerifyBody>) -> Result<Response, AppError> {
    let c = account_client(&session.user_hash, b.account).await?;
    let v = &c.verify;
    let r = match b.action.as_str() {
        "start" => v.start(&c.client).await,
        "accept" => v.accept().await,
        "confirm" => v.confirm().await,
        "mismatch" => v.mismatch().await,
        "cancel" => v.cancel().await,
        _ => return Err(AppError::BadRequest("unknown action".to_string())),
    };
    r.map_err(|e| AppError::Status { status: StatusCode::BAD_REQUEST, code: CHAT_VERIFY_FAILED, message: e })?;
    Ok(Json(v.state()).into_response())
}

/// `GET /api/chat/rooms`: joined rooms of all the user's accounts, newest
/// first, and the invites.
pub async fn rooms(Extension(session): Extension<SessionState>) -> Result<Response, AppError> {
    let clients = manager()?.all(&session.user_hash).await;
    if clients.is_empty() {
        return Err(AppError::NotFound("Matrix is not connected".to_string()));
    }
    let (mut rooms, mut invite_list) = (Vec::new(), Vec::new());
    for c in &clients {
        let Some(identity) = c.client.user_id() else { continue };
        // The external account's homeserver is the one a slow list waits on.
        if c.account == Account::External || clients.len() == 1 {
            matrix::timing::note(&c.client, c.account, None);
        }
        // When visibility is unavailable, skip this account rather than
        // showing a removed conversation from its cached summary.
        let histories = match matrix::timing::phase("history", crate::matrix::history::rooms(&session.user_hash, &c.client, None)).await {
            Ok(histories) => histories,
            Err(error) => {
                tracing::warn!(%error, "Chat: could not read account visibility");
                continue;
            }
        };
        // Shared task boards are in Tasks, not here.
        let joined: Vec<Room> = c.client.joined_rooms().into_iter().filter(|r| !crate::matrix::boards::is_board(r)).collect();
        let hidden = matrix::timing::phase("db", crate::matrix::index::removed_or_empty(&session.user_hash, &c.client)).await;
        let summaries = matrix::timing::phase(
            if c.account == Account::External { "summaries_external" } else { "summaries_main" },
            futures::future::join_all(joined.iter().map(|r| c.meta.summary(&session.user_hash, r, histories.get(r.room_id().as_str())))),
        )
        .await;
        let summaries = match matrix::timing::phase("db", super::chat_history::observe(&session.user_hash, identity.to_string(), c.account.as_str(), summaries)).await {
            Ok(summaries) => summaries,
            Err(error) => {
                tracing::warn!(%error, "Chat: could not record account metadata");
                continue;
            }
        };
        for mut summary in summaries {
            if hidden.contains(&(summary["id"].as_str().unwrap_or_default().into(), summary["last"]["event_id"].as_str().unwrap_or_default().into())) {
                summary["last"] = serde_json::Value::Null;
            }
            rooms.push(summary);
        }
        for r in c.client.invited_rooms().into_iter().filter(|r| !crate::matrix::boards::is_board(r)) {
            invite_list.push(matrix::timing::phase("invites", invite_json(c, &r)).await);
        }
    }
    rooms.sort_by_key(|r| std::cmp::Reverse(r["ts"].as_u64().unwrap_or(0)));
    // The bridges' management rooms (their bots' notices) are not chats.
    let (bridge_rooms, rooms): (Vec<_>, Vec<_>) = rooms.into_iter().partition(|r| r["bridge_room"].is_string());
    Ok(Json(json!({ "rooms": rooms, "invites": invite_list.len(), "invite_list": invite_list, "bridge_rooms": bridge_rooms })).into_response())
}

/// An invite as `/rooms` lists it.
async fn invite_json(c: &UserClient, room: &Room) -> serde_json::Value {
    let details = room.invite_details().await.ok();
    let inviter = details.as_ref().and_then(|d| d.inviter.as_ref());
    let inviter_id = inviter.map(|m| m.user_id().to_string());
    let homeserver = match c.account {
        Account::External => c.client.user_id().map(|u| u.server_name().to_string()),
        Account::Main => None,
    };
    json!({
        "id": room.room_id().as_str(),
        "name": c.meta.room_name(room).await,
        "inviter": inviter_id,
        "inviter_name": inviter.and_then(|m| m.display_name().map(str::to_string)),
        "direct": room.is_direct().await.unwrap_or(false),
        "account": c.account,
        "homeserver": homeserver,
        "network": c.meta.network(room).await,
    })
}

/// `POST /api/chat/rooms/{id}/join`: accept an invite.
pub async fn join(Extension(session): Extension<SessionState>, Path(id): Path<String>) -> Result<Response, AppError> {
    let (_, room) = any_room(&session.user_hash, &id).await?;
    if room.state() != matrix_sdk::RoomState::Invited {
        return Err(AppError::BadRequest("Not invited to this chat".to_string()));
    }
    room.join().await.map_err(|e| AppError::InternalError(format!("join: {e}")))?;
    Ok(Json(json!({ "status": "ok" })).into_response())
}

/// `POST /api/chat/rooms/{id}/leave`: decline an invite, or leave a chat.
pub async fn leave(Extension(session): Extension<SessionState>, Path(id): Path<String>) -> Result<Response, AppError> {
    let (c, room) = any_room(&session.user_hash, &id).await?;
    if !matches!(room.state(), matrix_sdk::RoomState::Invited | matrix_sdk::RoomState::Joined) {
        return Err(AppError::BadRequest("Not in this chat".to_string()));
    }
    room.leave().await.map_err(|e| AppError::InternalError(format!("leave: {e}")))?;
    c.pages.forget(room.room_id().as_str()).await;
    Ok(Json(json!({ "status": "ok" })).into_response())
}

#[derive(Deserialize)]
pub struct TimelineQuery {
    /// Load older events until at least this many messages are there, or
    /// the room's start (0: what is loaded).
    #[serde(default)]
    pub back: u16,
}

/// Most messages `back` asks for.
const MAX_BACK: usize = 2000;
/// Events per back-pagination request.
const PAGE_EVENTS: u16 = 50;
/// Longest wait for the timeline to show what a pagination brought.
const SETTLE: std::time::Duration = std::time::Duration::from_millis(500);
/// Back-pagination requests per timeline call at most (a room of
/// reactions and state events does not keep it busy).
const MAX_PAGES: usize = 20;

/// Whether a timeline item is listed (the timeline route skips the rest).
fn listed(content: &TimelineItemContent) -> bool {
    matches!(content, TimelineItemContent::MsgLike(_) | TimelineItemContent::CallInvite | TimelineItemContent::RtcNotification { .. })
}

/// `GET /api/chat/rooms/{id}/timeline?back=N`: the loaded timeline, messages
/// only, oldest first, with why a message cannot be read. `back` is a total,
/// not a step: asking for the same number again (a refetch after a new
/// message) loads nothing more. A room that takes long to load answers from
/// its cached page (`stale: true`), see [`super::chat_timeline`].
pub async fn timeline(
    Extension(session): Extension<SessionState>,
    Path(id): Path<String>,
    Query(q): Query<TimelineQuery>,
) -> Result<Response, AppError> {
    let (c, room) = joined(&session.user_hash, &id).await?;
    let want = usize::from(q.back).min(MAX_BACK);
    let page = super::chat_timeline::open(&session.user_hash, c, room, want).await?;
    Ok(Json(page).into_response())
}

/// The room's timeline rendered: at least `want` messages, or the room's
/// start (older ones are paginated from the homeserver), filtered by what
/// the user may see ([`visible_only`]).
pub(crate) async fn render_page(user: &str, c: &UserClient, room: &Room, want: usize) -> Result<matrix::pages::Page, AppError> {
    let id = room.room_id().to_string();
    if let Err(error) = matrix::timing::phase("history", crate::matrix::history::refresh(user, room, c.account.as_str(), None)).await {
        tracing::warn!(%error, "Chat: could not refresh timeline visibility");
    }
    let t = c.timeline(room.room_id()).await.map_err(AppError::InternalError)?;
    let mut hit_start = match t.live_back_pagination_status().await {
        Some((PaginationStatus::Idle { hit_timeline_start }, _)) => hit_timeline_start,
        _ => false,
    };
    // A pagination can come back with nothing new (the SDK first shows what
    // it held back, or the server sent only state): go on until there are
    // enough messages, the start or the page limit.
    let listed_count = |items: &matrix_sdk_ui::eyeball_im::Vector<std::sync::Arc<matrix_sdk_ui::timeline::TimelineItem>>| {
        items.iter().filter(|i| i.as_event().is_some_and(|e| listed(e.content()))).count()
    };
    for _ in 0..MAX_PAGES {
        if hit_start {
            break;
        }
        let before = t.items().await;
        if listed_count(&before) >= want {
            break;
        }
        hit_start = matrix::timing::homeserver("messages", t.paginate_backwards(PAGE_EVENTS)).await.map_err(|e| AppError::InternalError(e.to_string()))?;
        // The timeline takes the new events in a moment after the
        // pagination returns: wait for them (briefly), or the next round
        // would count too few and page further than asked.
        let settle = std::time::Instant::now() + SETTLE;
        matrix::timing::phase("settle", async {
            while t.items().await.len() == before.len() && std::time::Instant::now() < settle {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await;
    }
    if hit_start {
        // The last page, too.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    // Answered messages not loaded yet: fetch a few (briefly) for the quotes.
    let missing = super::chat_compose::missing_replies(&t.items().await);
    if !missing.is_empty() {
        let fetch = missing.iter().take(10).map(|e| t.fetch_details_for_event(e));
        let _ = matrix::timing::homeserver("event", tokio::time::timeout(std::time::Duration::from_secs(2), futures::future::join_all(fetch))).await;
    }
    let (mut messages, mut utd) = (Vec::new(), 0usize);
    let other = |kind: &'static str| Shown { kind, ..Default::default() };
    let mut names: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    let mut avatars: std::collections::HashMap<String, Option<String>> = std::collections::HashMap::new();
    // A room bridged to a network: its notices may say what they are only in their text.
    let bridged = c.meta.network(room).await.is_some_and(|n| n != "matrix");
    let render = std::time::Instant::now();
    for item in t.items().await {
        let Some(ev) = item.as_event() else { continue };
        let original: serde_json::Value = ev.original_json().and_then(|r| r.deserialize_as().ok()).unwrap_or_default();
        let latest: serde_json::Value = ev.latest_json().and_then(|r| r.deserialize_as().ok()).unwrap_or_default();
        // The UTD reason goes into `kind` (`utd:…`).
        let mut utd_kind = None;
        // A file's details (crate::matrix::media::media_info), else null.
        let mut media = serde_json::Value::Null;
        let shown = match ev.content() {
            TimelineItemContent::MsgLike(m) => match &m.kind {
                MsgLikeKind::Message(msg) => {
                    let mut content = serde_json::to_value(msg.msgtype()).unwrap_or_default();
                    // Bridges mark calls, profiles and the like outside the
                    // message type, which the SDK's content does not keep:
                    // from the event (its latest edit's, once edited).
                    special::add_raw_fields(&mut content, &special::marker_content(&original, &latest));
                    c.meta.vet_content(ev.sender().as_str(), &mut content);
                    if let Some(t) = content["msgtype"].as_str().filter(|t| MEDIA_TYPES.contains(t)) {
                        media = media_info(t, &content).unwrap_or_default();
                    }
                    message_shown(&content).unwrap_or_else(|| other("other"))
                }
                MsgLikeKind::Sticker(st) => {
                    media = serde_json::to_value(st.content()).ok().and_then(|c| media_info("m.sticker", &c)).unwrap_or_default();
                    Shown { kind: "sticker", body: Some(cap(&st.content().body, MAX_BODY)), ..Default::default() }
                }
                MsgLikeKind::Poll(p) => {
                    Shown { kind: "poll", body: p.fallback_text().map(|t| cap(&t, MAX_BODY)), poll: special::poll(&original["content"]), ..Default::default() }
                }
                MsgLikeKind::Redacted => other("redacted"),
                MsgLikeKind::UnableToDecrypt(e) => {
                    utd += 1;
                    utd_kind = Some(format!("utd:{e:?}"));
                    other("utd")
                }
                _ => other("other"),
            },
            TimelineItemContent::CallInvite | TimelineItemContent::RtcNotification { .. } => other("call"),
            _ => continue,
        };
        let shown = if bridged { special::bridged_notice(shown) } else { shown };
        let kind = utd_kind.unwrap_or_else(|| shown.kind.to_string());
        let sender = ev.sender().as_str();
        c.meta.learn_own(sender).await;
        let sender_name = match (names.get(sender), ev.sender_profile()) {
            (Some(n), _) => n.clone(),
            // The user: their name on the room's network (RoomMeta::sender_name).
            (None, _) if ev.is_own() => c.meta.sender_name(room, sender).await,
            (None, TimelineDetails::Ready(p)) if p.display_name.is_some() => c.meta.contact_name(p.display_name.clone().unwrap_or_default(), Some(sender)).await,
            (None, _) => c.meta.sender_name(room, sender).await,
        };
        names.insert(sender.to_string(), sender_name.clone());
        let sender_avatar = match (avatars.get(sender), ev.sender_profile()) {
            (Some(a), _) => a.clone(),
            (None, _) if ev.is_own() => c.meta.sender_avatar(room, sender).await,
            (None, TimelineDetails::Ready(p)) if p.avatar_url.is_some() => p.avatar_url.as_ref().and_then(|u| c.meta.avatar_url(u.as_str())),
            (None, _) => c.meta.sender_avatar(room, sender).await,
        };
        avatars.insert(sender.to_string(), sender_avatar.clone());
        // A bot's or webhook's own name and picture for this message (Slack).
        let (sender_name, sender_avatar) = match &shown.profile {
            Some(p) => (p.name.clone().unwrap_or(sender_name), p.avatar.as_deref().and_then(|u| c.meta.avatar_url(u)).or(sender_avatar)),
            None => (sender_name, sender_avatar),
        };
        // A person linked to a contact keeps the contact's name, also over
        // a message's own (contact_name above gave it already otherwise).
        let sender_name = match &shown.profile {
            Some(_) => c.meta.linked_name(sender).await.unwrap_or(sender_name),
            None => sender_name,
        };
        let (in_reply_to, thread_root, thread_replies) = super::chat_compose::relations_json(c, room, ev).await;
        // The bridge's link previews, from the event as sent or its latest
        // edit (Slack adds unfurls by editing); their pictures are asked
        // for by that event's ID.
        let link_previews = crate::matrix::media::link_previews(crate::matrix::media::previews_content(&latest["content"]));
        let previews_event = latest["event_id"].as_str().filter(|_| !link_previews.is_empty()).map(str::to_string);
        let reactions = super::chat_actions::reactions_json(c, room, ev, &mut names).await;
        messages.push(json!({
            "event_id": ev.event_id().map(|e| e.to_string()),
            "sender": sender,
            "sender_name": sender_name,
            "sender_avatar": sender_avatar,
            "own": ev.is_own() || c.meta.is_own(sender),
            "ts": u64::from(ev.timestamp().0),
            "body": shown.body,
            "formatted": shown.formatted,
            "msgtype": shown.msgtype,
            "filename": shown.filename,
            "kind": kind,
            "call_type": shown.call_type,
            "call_missed": shown.call_missed,
            "system": shown.system,
            "profile_id": shown.profile.as_ref().map(|p| p.id.as_str()),
            "forwarded": shown.forwarded,
            "disappearing": shown.disappearing,
            "poll": shown.poll,
            "contact": shown.contact,
            "media": media,
            "in_reply_to": in_reply_to,
            "thread_root": thread_root,
            "thread_replies": thread_replies,
            "link_previews": link_previews,
            "previews_event": previews_event,
            "reactions": reactions,
            "edited": super::chat_actions::edited(ev) && !shown.hide_edited && !special::hide_edited(&latest),
            "editable": ev.is_editable(),
            "redactable": super::chat_actions::redactable(ev),
        }));
    }
    matrix::timing::record("render", render.elapsed());
    let mut page = matrix::pages::Page { messages, utd, prev_available: !hit_start, as_of: 0 };
    visible_only(user, c, &id, &mut page).await?;
    matrix::timing::phase("delivery", c.meta.add_delivery(room, bridged, &mut page.messages)).await;
    matrix::timing::phase("db", show_kept(user, c.account, &mut page.messages)).await;
    Ok(page)
}

/// Keep what the user may see of a page, fresh or cached: not removed
/// messages, nothing from before a removal of the room's history (#82),
/// no answers to or threads of hidden messages.
pub(crate) async fn visible_only(user: &str, c: &UserClient, id: &str, page: &mut matrix::pages::Page) -> Result<(), AppError> {
    let hidden = matrix::timing::phase("db", crate::matrix::index::removed_or_empty(user, &c.client)).await;
    let candidates = page.messages.iter().flat_map(|message| [
        message["event_id"].as_str(),
        message["in_reply_to"]["event_id"].as_str(),
        message["thread_root"].as_str(),
    ]).flatten().map(str::to_owned).collect();
    let histories = matrix::timing::phase("history", crate::matrix::history::for_events(user, &c.client, candidates)).await.map_err(AppError::InternalError)?;
    filter_visible(page, id, histories.get(id), &hidden);
    Ok(())
}

/// [`visible_only`] with what the database said: the room's visibility
/// after a removal of its history (if any) and the removed messages.
pub(crate) fn filter_visible(page: &mut matrix::pages::Page, id: &str, history: Option<&crate::matrix::history::Visibility>, hidden: &crate::matrix::index::Removed) {
    let messages = &mut page.messages;
    if let Some(history) = history {
        let before = messages.len();
        messages.retain(|m| crate::matrix::history::visible(Some(history), m["event_id"].as_str()));
        if messages.len() < before { page.prev_available = false; }
        for m in messages.iter_mut() {
            if m["in_reply_to"]["event_id"].as_str().is_some_and(|event| !history.events.contains(event) || hidden.contains(&(id.to_string(), event.into()))) {
                m["in_reply_to"] = serde_json::Value::Null;
            }
            if m["thread_root"].as_str().is_some_and(|event| !history.events.contains(event) || hidden.contains(&(id.to_string(), event.into()))) {
                m["thread_root"] = serde_json::Value::Null;
            }
        }
        page.utd = messages.iter().filter(|m| m["kind"].as_str().is_some_and(|s| s.starts_with("utd"))).count();
    }
    messages.retain_mut(|m| {
        let removed = |field: &str| m[field].as_str().is_some_and(|event| hidden.contains(&(id.to_string(), event.into())));
        if removed("event_id") {
            return false;
        }
        // Replies remain readable even when the root was removed.
        if removed("thread_root") {
            m["thread_root"] = serde_json::Value::Null;
        }
        true
    });
}

/// Deleted messages the user kept (Settings → Chat → "Keep messages others
/// delete"; `db::chat_kept`) shown as they were, marked `deleted: {kind,
/// at}` (`deleted` or `disappeared`, ms) and no longer editable.
pub(crate) async fn show_kept(user: &str, account: Account, messages: &mut [serde_json::Value]) {
    let ids: Vec<String> =
        messages.iter().filter(|m| m["kind"] == "redacted").filter_map(|m| m["event_id"].as_str().map(str::to_string)).collect();
    if ids.is_empty() {
        return;
    }
    let kept = crate::matrix::index::kept_for(user, account, ids).await;
    for m in messages.iter_mut() {
        let Some(k) = m["event_id"].as_str().and_then(|id| kept.get(id)) else { continue };
        apply_kept(m, k);
    }
}

/// A redacted message from the timeline, shown as its kept copy.
pub fn apply_kept(m: &mut serde_json::Value, k: &crate::db::chat_kept::Kept) {
    let content: serde_json::Value = k.media.as_deref().and_then(|j| serde_json::from_str(j).ok()).unwrap_or_else(|| {
        json!({ "msgtype": if k.msgtype.is_empty() { "m.text" } else { k.msgtype.as_str() }, "body": k.body, "filename": k.filename })
    });
    let shown = message_shown(&content).unwrap_or(Shown { kind: "text", body: Some(cap(&k.body, MAX_BODY)), ..Default::default() });
    let media = content["msgtype"].as_str().filter(|t| MEDIA_TYPES.contains(t)).and_then(|t| media_info(t, &content)).unwrap_or_default();
    // A file's caption is in the index's copy when the file's content has none.
    let body = shown.body.clone().or_else(|| (!k.body.is_empty()).then(|| cap(&k.body, MAX_BODY)));
    if let Some(o) = m.as_object_mut() {
        o.insert("kind".into(), json!(shown.kind));
        o.insert("body".into(), json!(body));
        o.insert("formatted".into(), serde_json::Value::Null);
        o.insert("msgtype".into(), json!(shown.msgtype));
        o.insert("filename".into(), json!(shown.filename));
        o.insert("media".into(), media);
        o.insert("deleted".into(), json!({ "kind": k.kind, "at": k.deleted_at * 1000 }));
        o.insert("editable".into(), json!(false));
        o.insert("redactable".into(), json!(false));
        o.insert("edited".into(), json!(false));
    }
}

/// `POST /api/chat/rooms/{id}/messages`: send text (the composer's HTML,
/// or Markdown), a reply or a thread message through the SDK's send queue
/// (see [`super::chat_compose`]).
pub async fn send(
    Extension(session): Extension<SessionState>,
    Path(id): Path<String>,
    Json(b): Json<super::chat_compose::SendBody>,
) -> Result<Response, AppError> {
    let (c, room) = joined(&session.user_hash, &id).await?;
    super::chat_compose::send_message(&c, &room, b).await?;
    Ok(Json(json!({ "status": "queued" })).into_response())
}

#[derive(Deserialize)]
pub struct ReadBody {
    pub event_id: String,
}

/// `POST /api/chat/rooms/{id}/read` `{event_id}`: the user has read up to
/// this event (public read receipt and read marker), which clears the room's
/// unread count at the next sync.
pub async fn read(
    Extension(session): Extension<SessionState>,
    Path(id): Path<String>,
    Json(b): Json<ReadBody>,
) -> Result<Response, AppError> {
    let (_, room) = joined(&session.user_hash, &id).await?;
    let event_id = OwnedEventId::try_from(b.event_id.as_str()).map_err(|_| AppError::BadRequest("bad event id".to_string()))?;
    let receipts = Receipts::new().fully_read_marker(event_id.clone()).public_read_receipt(event_id);
    match matrix::timing::homeserver("receipts", room.send_multiple_receipts(receipts)).await {
        Ok(()) => Ok(Json(json!({ "status": "ok" })).into_response()),
        // Removed from the room meanwhile (a bridge deleting its portal
        // right after a command): nothing to mark, the room leaves the list.
        Err(e) if matches!(e.client_api_error_kind(), Some(matrix_sdk::ruma::api::error::ErrorKind::Forbidden)) => {
            Ok(Json(json!({ "status": "gone" })).into_response())
        }
        Err(e) => Err(AppError::InternalError(format!("read receipt: {e}"))),
    }
}

/// The newest event of a room that a read receipt can point at: the newest
/// in the room's loaded events, else the SDK's latest event.
async fn newest_event(room: &Room) -> Option<OwnedEventId> {
    if let Some(cache) = room.client().event_cache()
        && let Ok((cache, _handles)) = cache.room(room.room_id()).await
        && let Ok(Some(id)) = cache.rfind_map_event_in_memory_by(|e| e.event_id().map(ToOwned::to_owned)).await
    {
        return Some(id);
    }
    match room.latest_event() {
        matrix_sdk::latest_events::LatestEventValue::Remote(ev) => ev.event_id().map(ToOwned::to_owned),
        _ => None,
    }
}

/// Rooms whose receipts are sent at once by `read_all`.
const READ_ALL_PARALLEL: usize = 4;

/// `POST /api/chat/read-all` → `{rooms, failed}`: "mark all chats as read".
/// Every joined room of all the user's accounts with unread messages gets a
/// read receipt and read marker up to its newest event (as `read`), a few
/// rooms at a time; the counts clear at the next sync. `rooms` is how many
/// were marked, `failed` how many could not be (no event known, or the
/// homeserver refused); all failing is an error.
pub async fn read_all(Extension(session): Extension<SessionState>) -> Result<Response, AppError> {
    use futures::StreamExt;
    let clients = manager()?.all(&session.user_hash).await;
    if clients.is_empty() {
        return Err(AppError::NotFound("Matrix is not connected".to_string()));
    }
    let rooms: Vec<Room> = clients
        .iter()
        .flat_map(|c| c.client.joined_rooms())
        .filter(|r| !crate::matrix::boards::is_board(r))
        .filter(|r| r.num_unread_messages() > 0 || r.num_unread_notifications() > 0)
        .collect();
    let results: Vec<bool> = futures::stream::iter(rooms)
        .map(|room| async move {
            let Some(event_id) = newest_event(&room).await else { return false };
            let receipts = Receipts::new().fully_read_marker(event_id.clone()).public_read_receipt(event_id);
            room.send_multiple_receipts(receipts)
                .await
                .inspect_err(|e| tracing::debug!(error = %e, "Matrix: read receipt for mark all read"))
                .is_ok()
        })
        .buffer_unordered(READ_ALL_PARALLEL)
        .collect()
        .await;
    let marked = results.iter().filter(|ok| **ok).count();
    let failed = results.len() - marked;
    if failed > 0 && marked == 0 {
        return Err(AppError::ServiceUnavailable("Could not mark the chats as read".to_string()));
    }
    Ok(Json(json!({ "rooms": marked, "failed": failed })).into_response())
}

#[derive(Deserialize)]
pub struct ViewingBody {
    pub room: String,
    pub open: bool,
}

/// `POST /api/chat/viewing` `{room, open}`: a window shows the room in front
/// (`open`, repeated at least every minute while it does) or no longer does.
/// No push for that room's messages meanwhile.
pub async fn viewing(Extension(session): Extension<SessionState>, Json(b): Json<ViewingBody>) -> Result<Response, AppError> {
    let room = room_id(&b.room)?;
    let clients = manager()?.all(&session.user_hash).await;
    if clients.is_empty() {
        return Err(AppError::NotFound("Matrix is not connected".to_string()));
    }
    // Room IDs are unique: the account that has the room uses it.
    for c in clients {
        c.viewing.set(room, b.open, std::time::Instant::now());
    }
    Ok(Json(json!({ "status": "ok" })).into_response())
}

/// Internal mode with the user's chat on: the bridges and the user's Matrix id.
pub(super) async fn bridge_ctx(user: &str) -> Result<(&'static std::sync::Arc<BridgeLogins>, String), AppError> {
    let m = manager()?;
    let bridges = m.bridges().ok_or_else(|| AppError::NotFound("This server has no bridges".to_string()))?;
    let c = client(user).await?;
    let mxid = c.client.user_id().map(|u| u.to_string()).ok_or_else(|| AppError::NotFound("Chat is not on".to_string()))?;
    Ok((bridges, mxid))
}

pub(crate) fn login_error(e: LoginError) -> AppError {
    match e {
        LoginError::UnknownBridge => AppError::NotFound("No such bridge".to_string()),
        LoginError::NoLogin => AppError::NotFound("No such login in progress".to_string()),
        LoginError::WrongStep => AppError::BadRequest("This login step takes no input".to_string()),
        LoginError::Bridge(p) if p.is_client_error() => AppError::Status {
            status: StatusCode::BAD_REQUEST,
            code: CHAT_BRIDGE_FAILED,
            message: p.message,
        },
        LoginError::Bridge(p) => {
            tracing::warn!(error = %p, "Bridge call failed");
            AppError::Status { status: StatusCode::BAD_GATEWAY, code: CHAT_BRIDGE_FAILED, message: p.message }
        }
    }
}

/// `GET /api/chat/bridges`: the bridges this server runs, each with the
/// user's network logins (from the bridge's whoami), its login flows and a
/// login in progress.
pub async fn bridges(Extension(session): Extension<SessionState>) -> Result<Response, AppError> {
    let (bridges, mxid) = bridge_ctx(&session.user_hash).await?;
    let user = session.user_hash.as_str();
    // The management rooms Rave recognised (whoami may not name one).
    let mut found_rooms: std::collections::HashMap<String, String> = std::collections::HashMap::new();
    if let Ok(c) = client(user).await {
        for r in c.client.joined_rooms() {
            if let Some(b) = c.meta.bridge_room(&r).await {
                found_rooms.entry(b).or_insert_with(|| r.room_id().to_string());
            }
        }
    }
    let found_rooms = &found_rooms;
    let out = futures::future::join_all(bridges.configs().map(|b| {
        let mxid = mxid.clone();
        async move {
            let prov = bridges.provisioner(&b.id);
            let whoami = match prov {
                Some(p) => p.whoami(&mxid).await,
                None => return json!({ "id": b.id, "name": b.name, "error": "not set up" }),
            };
            let active = bridges.current(user, &b.id).map(|(login_id, step)| json!({ "login_id": login_id, "step": step }));
            match whoami {
                Ok(w) => {
                    // Older bridges leave the flows out of whoami.
                    let flows = match (&w["login_flows"], prov) {
                        (serde_json::Value::Null, Some(p)) => p.flows(&mxid).await.map(|f| f["flows"].clone()).unwrap_or_default(),
                        (f, _) => f.clone(),
                    };
                    json!({
                        "id": b.id,
                        "name": b.name,
                        // The bridge's id (`whatsapp`, `signal`): a string, as in /rooms;
                        // whoami's `network` is an object (name, icon, id), kept as `network_info`.
                        "network": w["network"]["network_id"].as_str().unwrap_or(&b.id),
                        "network_info": w["network"],
                        "login_flows": flows,
                        // Flattened: `state` is the bridge's state_event string
                        // (CONNECTED, BAD_CREDENTIALS, ...), not its state object.
                        "logins": with_mute_keys(login_list(&w["logins"]), w["network"]["network_id"].as_str().unwrap_or(&b.id)),
                        "active_login": active,
                        // The user's room with the bridge's bot (its notices and
                        // commands), for "Open bridge chat"; null without one.
                        "management_room": found_rooms.get(&b.id).cloned().or_else(|| crate::matrix::bridges::management_room(&w)),
                    })
                }
                Err(e) => {
                    tracing::warn!(bridge = %b.id, error = %e, "Bridge whoami failed");
                    json!({ "id": b.id, "name": b.name, "error": e.message, "active_login": active })
                }
            }
        }
    }))
    .await;
    Ok(Json(json!({ "user_id": mxid, "bridges": out })).into_response())
}

#[derive(Deserialize)]
pub struct LoginStartBody {
    pub flow: String,
}

/// `POST /api/chat/bridges/{id}/login` `{flow}`: start a login (cancelling
/// one in progress); returns the first step. Later steps of a QR or code
/// come over the WebSocket as `ChatBridgeLogin`.
pub async fn bridge_login_start(
    Extension(session): Extension<SessionState>,
    Path(id): Path<String>,
    Json(b): Json<LoginStartBody>,
) -> Result<Response, AppError> {
    let (bridges, mxid) = bridge_ctx(&session.user_hash).await?;
    if b.flow.is_empty() || b.flow.len() > 64 {
        return Err(AppError::BadRequest("bad flow".to_string()));
    }
    let step = bridges.start(&session.user_hash, &mxid, &id, &b.flow).await.map_err(login_error)?;
    Ok(Json(step).into_response())
}

/// `GET /api/chat/bridges/{id}/login`: the login in progress and its last
/// step, else how the last one ended (kept 10 minutes), for a client that
/// missed the WebSocket.
pub async fn bridge_login_current(
    Extension(session): Extension<SessionState>,
    Path(id): Path<String>,
) -> Result<Response, AppError> {
    let (bridges, _) = bridge_ctx(&session.user_hash).await?;
    if bridges.provisioner(&id).is_none() {
        return Err(AppError::NotFound("No such bridge".to_string()));
    }
    let status = bridges
        .status(&session.user_hash, &id)
        .ok_or_else(|| AppError::NotFound("No login in progress".to_string()))?;
    Ok(Json(status.to_json()).into_response())
}

/// `POST /api/chat/bridges/{id}/login/{login_id}/input`: the answer to a
/// `user_input` or `cookies` step (field id → value), passed to the bridge.
pub async fn bridge_login_input(
    Extension(session): Extension<SessionState>,
    Path((id, login_id)): Path<(String, String)>,
    Json(body): Json<serde_json::Map<String, serde_json::Value>>,
) -> Result<Response, AppError> {
    let (bridges, _) = bridge_ctx(&session.user_hash).await?;
    if body.values().any(|v| !v.is_string()) {
        return Err(AppError::BadRequest("input values must be strings".to_string()));
    }
    let step = bridges
        .input(&session.user_hash, &id, &login_id, &serde_json::Value::Object(body))
        .await
        .map_err(login_error)?;
    Ok(Json(step).into_response())
}

/// `DELETE /api/chat/bridges/{id}/login/{login_id}`: cancel a login in
/// progress.
pub async fn bridge_login_cancel(
    Extension(session): Extension<SessionState>,
    Path((id, login_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let (bridges, _) = bridge_ctx(&session.user_hash).await?;
    bridges.cancel(&session.user_hash, &id, &login_id).await.map_err(login_error)?;
    Ok(Json(json!({ "status": "ok" })).into_response())
}

/// `DELETE /api/chat/bridges/{id}/logins/{user_login_id}`: log a linked
/// network account out of the bridge.
pub async fn bridge_logout(
    Extension(session): Extension<SessionState>,
    Path((id, user_login_id)): Path<(String, String)>,
) -> Result<Response, AppError> {
    let (bridges, mxid) = bridge_ctx(&session.user_hash).await?;
    let prov = bridges.provisioner(&id).ok_or_else(|| AppError::NotFound("No such bridge".to_string()))?;
    prov.logout(&mxid, &user_login_id).await.map_err(|e| login_error(LoginError::Bridge(e)))?;
    Ok(Json(json!({ "status": "ok" })).into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn connect_tries_are_limited_per_window() {
        let t0 = std::time::Instant::now();
        let mut tries = std::collections::VecDeque::new();
        for _ in 0..3 {
            assert!(within_limit(&mut tries, t0, 3));
        }
        assert!(!within_limit(&mut tries, t0 + std::time::Duration::from_secs(60), 3), "the fourth in the window");
        assert!(within_limit(&mut tries, t0 + CONNECT_WINDOW, 3), "the first ones have left the window");
        // Per user and kind.
        for _ in 0..MAX_PASSWORD_TRIES {
            assert!(connect_try("user-a-test", "password", MAX_PASSWORD_TRIES).is_ok());
        }
        assert!(connect_try("user-a-test", "password", MAX_PASSWORD_TRIES).is_err());
        assert!(connect_try("user-a-test", "lookup", MAX_LOOKUPS).is_ok());
        assert!(connect_try("user-b-test", "password", MAX_PASSWORD_TRIES).is_ok());
    }

    #[tokio::test]
    async fn unknown_rooms_are_not_found() {
        // Never contacted: no room is known.
        let client = Client::builder().homeserver_url("http://127.0.0.1:9").build().await.unwrap();
        assert!(matches!(joined_room(&client, "!nope:chat.example.com"), Err(AppError::NotFound(_))));
        assert!(matches!(joined_room(&client, "not a room"), Err(AppError::BadRequest(_))));
        let resp = joined_room(&client, "!nope:chat.example.com").err().unwrap().into_response();
        assert_eq!(resp.status(), StatusCode::NOT_FOUND);
    }
}

/// Longest bridge state message passed on, in bytes.
const MAX_STATE_MESSAGE: usize = 300;

/// whoami's logins as the web app reads them: `{id, name, state, phone,
/// state_error, state_message, state_ts}`. `state` is the bridge state
/// (CONNECTED, TRANSIENT_DISCONNECT, BAD_CREDENTIALS, UNKNOWN_ERROR, ...),
/// `state_error` its error code and `state_message` what the bridge says of
/// it (null when it says nothing), `state_ts` when it was set (s).
fn login_list(v: &serde_json::Value) -> serde_json::Value {
    let list = v.as_array().map(|a| a.as_slice()).unwrap_or_default();
    serde_json::Value::Array(
        list.iter()
            .map(|l| {
                let state = l["state_event"].as_str().or_else(|| l["state"]["state_event"].as_str()).or_else(|| l["state"].as_str());
                let text = |v: &serde_json::Value| {
                    v.as_str().map(str::trim).filter(|s| !s.is_empty()).map(|s| crate::matrix::rooms::cap(s, MAX_STATE_MESSAGE))
                };
                json!({
                    "id": l["id"],
                    "name": l["name"].as_str().or_else(|| l["profile"]["name"].as_str()),
                    "state": state.unwrap_or("UNKNOWN"),
                    "phone": l["profile"]["phone"],
                    "state_error": text(&l["state"]["error"]).or_else(|| text(&l["state_reason"])),
                    "state_message": text(&l["state"]["message"]),
                    "state_ts": l["state_ts"].as_u64().or_else(|| l["state"]["timestamp"].as_u64()),
                })
            })
            .collect(),
    )
}

/// Each login with its `mute_key` (`whatsapp:46700000000`): what Settings →
/// Chat puts in `chat_muted_logins` to mute that login's chats, as the rooms'
/// `logins` name it.
fn with_mute_keys(mut list: serde_json::Value, network: &str) -> serde_json::Value {
    let network = crate::matrix::rooms::canonical_network(network);
    for l in list.as_array_mut().into_iter().flatten() {
        if let Some(id) = l["id"].as_str().filter(|id| !id.is_empty()) {
            l["mute_key"] = json!(crate::matrix::mute::login_key(network, id));
        }
    }
    list
}

#[cfg(test)]
mod login_list_tests {
    use super::login_list;
    use serde_json::json;

    #[test]
    fn flattens_the_bridge_state_object() {
        let w = json!([{
            "state_event": "CONNECTED", "state_ts": 1,
            "state": {"state_event": "CONNECTED", "timestamp": 1, "ttl": 3600, "source": "bridge"},
            "id": "123", "name": "+1 555 0100", "profile": {"phone": "+15550100", "name": "Alice", "avatar": ""}
        }]);
        assert_eq!(
            login_list(&w),
            json!([{"id": "123", "name": "+1 555 0100", "state": "CONNECTED", "phone": "+15550100", "state_error": null, "state_message": null, "state_ts": 1}])
        );
    }

    #[test]
    fn passes_on_what_the_bridge_says_of_an_error() {
        let w = json!([{
            "state_event": "BAD_CREDENTIALS", "state_ts": 5, "state_reason": "wa-logged-out",
            "state": {"state_event": "BAD_CREDENTIALS", "timestamp": 5, "error": "wa-logged-out", "message": "  You were logged out from another device  "},
            "id": "1", "name": "Test"
        }]);
        let l = &login_list(&w)[0];
        assert_eq!((l["state"].as_str(), l["state_error"].as_str()), (Some("BAD_CREDENTIALS"), Some("wa-logged-out")));
        assert_eq!(l["state_message"], "You were logged out from another device");
        let long = json!([{"id": "1", "state": {"state_event": "UNKNOWN_ERROR", "message": "x".repeat(2000)}}]);
        assert!(login_list(&long)[0]["state_message"].as_str().unwrap().len() <= super::MAX_STATE_MESSAGE);
    }

    #[test]
    fn copes_with_missing_fields() {
        assert_eq!(login_list(&json!(null)), json!([]));
        assert_eq!(login_list(&json!([{"id": "1", "state": {"state_event": "LOGGED_OUT"}}]))[0]["state"], "LOGGED_OUT");
        assert_eq!(login_list(&json!([{"id": "1"}]))[0]["state"], "UNKNOWN");
        let keyed = super::with_mute_keys(login_list(&json!([{"id": "T1-U2"}, {"id": ""}])), "slackgo");
        assert_eq!((keyed[0]["mute_key"].as_str(), keyed[1].get("mute_key")), (Some("slack:t1-u2"), None));
    }
}

